//! One adopted window and its slide in and out.
//!
//! macOS keeps another app's window below the menu bar and partly on screen, so the real window
//! cannot slide off the screen. With smooth slide on and Screen Recording permission, Airquake
//! slides a picture of it instead (see proxy.rs) and swaps the real window in or out while the
//! picture covers it. Otherwise the real window slides as far as macOS lets it, and from the top
//! it rolls down: its top stays below the menu bar while its height grows.
//!
//! There is no public way to hide one window of another app either: the whole app is hidden
//! when this is its only window, otherwise the window is minimized so the others stay.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;

use super::ax::Element;
use super::dim::DimLayer;
use super::proxy::{self, Proxy};
use super::MacError;
use crate::config::AppConfig;
use crate::geometry::{self, Edge, Rect, Screen, Slide};
pub use crate::placement::{followed_config, toggle_action, PhaseKind, ToggleAction};

#[derive(Clone, Copy)]
enum Phase {
    Hidden,
    Shown,
    Sliding { slide: Slide, started: Instant, showing: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Away {
    AppHidden,
    Minimized,
}

/// What to put back when Airquake lets a window go. Kept in a static so the panic hook can
/// restore windows without the app state.
struct Saved {
    id: u32,
    pid: i32,
    frame: Rect,
    // Airquake turned AXEnhancedUserInterface off and has to turn it back on
    enhanced_ui_off: bool,
}

static SAVED: Mutex<Vec<Saved>> = Mutex::new(Vec::new());

fn lock_saved() -> MutexGuard<'static, Vec<Saved>> {
    // poisoned only after a panic, which is exactly when restoring matters most
    SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The top edge of a Mac screen is the menu bar, which windows cannot go under.
pub fn slide_area(screen: &Screen, edge: Edge) -> Rect {
    let area = geometry::slide_area(screen, edge);
    match edge {
        Edge::Top => Rect { top: screen.work.top, height: area.top + area.height - screen.work.top, ..area },
        _ => area,
    }
}

// macOS stops a window about 32 px short of leaving the screen; a slide that aims further
// stalls at that point until its time runs out
const KEEP_ON_SCREEN: i32 = 40;

/// Where the slide ends. A picture can leave the screen; a real window stops while still
/// partly on it. From the top it rolls up instead, see `roll`.
fn hidden_rect(shown: Rect, monitor: Rect, edge: Edge, proxied: bool) -> Rect {
    let off = geometry::hidden_rect(shown, monitor, edge);
    if proxied {
        return off;
    }
    match edge {
        Edge::Top => off,
        Edge::Bottom => Rect { top: off.top - KEEP_ON_SCREEN, ..off },
        Edge::Left => Rect { left: off.left + KEEP_ON_SCREEN, ..off },
        Edge::Right => Rect { left: off.left - KEEP_ON_SCREEN, ..off },
    }
}

/// Where the picture is visible: the screen below the menu bar, so a window from the top
/// comes out from under it.
fn proxy_clip(screen_monitor: Rect, work_top: i32) -> Rect {
    Rect { top: work_top, height: screen_monitor.top + screen_monitor.height - work_top, ..screen_monitor }
}

// long enough for an unhidden app to draw its window before the picture over it goes
const HANDOFF: Duration = Duration::from_millis(120);
// the picture reaches the screen a frame or two after it is ordered in; the window goes after
const COVERED: Duration = Duration::from_millis(40);

pub struct QuakeWindow {
    window: Element,
    app: Element,
    pid: i32,
    id: u32,
    phase: Phase,
    away: Option<Away>,
    edge: Edge,
    monitor: Rect,
    shown: Rect,
    hidden: Rect,
    current: i32,
    dim: Option<DimLayer>,
    dim_pct: u32,
    // an app that was just unhidden can ignore the first focus request, so it is made again
    // when the slide ends
    refocus: bool,
    // the frame the app took after the last slide in; apps such as terminals round the size
    // Airquake asks for, so only a change from this frame is the user's
    settled: Option<Rect>,
    clip: Rect,
    proxy: Option<Proxy>,
    // how the window looked the last time it was on screen; a hidden window cannot be captured
    snapshot: Option<CFRetained<CGImage>>,
    // the running slide moves the picture, not the window
    proxied: bool,
    // the window is back under the picture, which goes at this time
    handoff: Option<Instant>,
    // the picture covers the window from this time, so it can be sent away
    away_at: Option<Instant>,
}

impl QuakeWindow {
    pub fn adopt(window: Element, cfg: &AppConfig) -> Result<QuakeWindow, MacError> {
        let pid = window.pid()?;
        let id = window.window_id()?;
        let app = Element::application(pid);
        let frame = window.frame()?;
        let enhanced_ui_off = app.enhanced_ui()? == Some(true);
        lock_saved().push(Saved { id, pid, frame, enhanced_ui_off });
        let mut adopted = QuakeWindow {
            window,
            app,
            pid,
            id,
            phase: Phase::Hidden,
            away: None,
            edge: Edge::Top,
            monitor: Rect::default(),
            shown: Rect::default(),
            hidden: Rect::default(),
            current: 0,
            dim: None,
            dim_pct: 0,
            refocus: false,
            settled: None,
            clip: Rect::default(),
            proxy: None,
            snapshot: None,
            proxied: false,
            handoff: None,
            away_at: None,
        };
        if cfg.smooth_slide && proxy::can_capture(false) {
            adopted.snapshot = proxy::capture(id);
        }
        let prepared = (|| {
            if enhanced_ui_off {
                adopted.app.set_enhanced_ui(false)?;
            }
            adopted.send_away()
        })();
        if let Err(e) = prepared {
            let _ = restore(&take_saved(id).expect("pushed above"));
            return Err(e);
        }
        Ok(adopted)
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// False once the window has closed or its app has quit. A quit app's elements answer
    /// "cannot complete" rather than "invalid", so the process is checked too.
    pub fn is_alive(&self) -> bool {
        process_running(self.pid) && self.window.is_alive()
    }

    pub fn visible_rect(&self) -> Result<Rect, MacError> {
        self.window.frame()
    }

    /// Whether `step` has more to do: a slide, or the picture still covering the window.
    pub fn animating(&self) -> bool {
        matches!(self.phase, Phase::Sliding { .. }) || self.handoff.is_some()
    }

    pub fn kind(&self) -> PhaseKind {
        match self.phase {
            Phase::Hidden => PhaseKind::Hidden,
            Phase::Shown => PhaseKind::Shown,
            Phase::Sliding { showing: true, .. } => PhaseKind::SlidingIn,
            Phase::Sliding { showing: false, .. } => PhaseKind::SlidingOut,
        }
    }

    /// Whether the user changed the window's size along the slide axis since it slid in.
    pub fn resized_by_user(&self, visible: Rect) -> bool {
        self.settled.is_some_and(|s| geometry::axis_len(s, self.edge) != geometry::axis_len(visible, self.edge))
    }

    pub fn dim_window_number(&self) -> Option<isize> {
        self.dim.as_ref().map(DimLayer::window_number)
    }

    /// Takes where the window is now as its shown place, so the next slide starts there.
    pub fn rebase(&mut self, screen: Screen) -> Result<(), MacError> {
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        self.shown = self.window.frame()?;
        self.settled = Some(self.shown);
        self.monitor = screen.monitor;
        self.hidden = hidden_rect(self.shown, self.monitor, self.edge, self.proxied);
        self.current = geometry::axis_pos(self.shown, self.edge);
        if let Some(layer) = &self.dim {
            layer.cover(self.monitor, self.id)?;
        }
        Ok(())
    }

    /// Puts the dim layer just below the window again after it came to the front, so it dims
    /// other shown windows, which may have their own dim layer lower down.
    pub fn lift_dim(&self) -> Result<(), MacError> {
        // a window still sliding in may be away, and nothing can be ordered below it then
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        match &self.dim {
            Some(layer) => layer.cover(self.monitor, self.id),
            None => Ok(()),
        }
    }

    /// Moves the dim layer to the monitor a shown window was dragged to.
    pub fn follow_with_dim(&mut self, screens: &[Screen]) -> Result<(), MacError> {
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        let Some(layer) = &self.dim else { return Ok(()) };
        let Some(screen) = geometry::screen_for_rect(self.window.frame()?, screens) else {
            return Ok(());
        };
        if screen.monitor != self.monitor {
            self.monitor = screen.monitor;
            layer.cover(self.monitor, self.id)?;
        }
        Ok(())
    }

    /// Notices a hidden window that came back another way, such as a window switcher unhiding its
    /// app, and takes where it is now as its shown place, so the next toggle hides it.
    pub fn notice_brought_back(&mut self) -> Result<(), MacError> {
        if !matches!(self.phase, Phase::Hidden) || self.away.is_none() {
            return Ok(());
        }
        if self.app.is_hidden()? || self.window.is_minimized()? {
            return Ok(());
        }
        self.away = None;
        self.phase = Phase::Shown;
        self.shown = self.window.frame()?;
        self.settled = Some(self.shown);
        self.hidden = hidden_rect(self.shown, self.monitor, self.edge, false);
        self.current = geometry::axis_pos(self.shown, self.edge);
        Ok(())
    }

    /// Leaves the screen the way that keeps the app's other windows where they are.
    fn send_away(&mut self) -> Result<(), MacError> {
        let others = Element::application(self.pid)
            .windows()?
            .into_iter()
            .filter(|w| w.window_id().ok() != Some(self.id))
            .filter(|w| w.is_standard_window().unwrap_or(false) && !w.is_minimized().unwrap_or(true))
            .count();
        if others == 0 {
            self.app.set_hidden(true)?;
            self.away = Some(Away::AppHidden);
        } else {
            self.window.set_minimized(true)?;
            self.away = Some(Away::Minimized);
        }
        // a window rolled up under the menu bar would stay that small in window switchers such as
        // AltTab; a hidden app takes the size unseen, and `show` rolls it up again
        if self.edge == Edge::Top && self.shown.width > 0 {
            self.window.set_size(self.shown.width, self.shown.height)?;
        }
        Ok(())
    }

    fn come_back(&mut self) -> Result<(), MacError> {
        if self.app.is_hidden()? {
            self.app.set_hidden(false)?;
        }
        if self.window.is_minimized()? {
            self.window.set_minimized(false)?;
        }
        self.away = None;
        Ok(())
    }

    pub fn focus(&self) -> Result<(), MacError> {
        if let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(self.pid) {
            running.activateWithOptions(NSApplicationActivationOptions::empty());
        }
        self.app.set_frontmost()?;
        self.window.set_main()?;
        self.window.raise()
    }

    /// `activate` false shows the window without taking focus, for a peek from the screen edge.
    pub fn show(&mut self, cfg: &AppConfig, screen: Screen, activate: bool) -> Result<(), MacError> {
        let from = match self.phase {
            Phase::Shown | Phase::Sliding { showing: true, .. } => return Ok(()),
            // the window is still away while the picture slides, so the slide just turns around
            Phase::Sliding { showing: false, .. } => {
                // turned around before the window left: it is still there under the picture
                self.away_at = None;
                self.current
            }
            Phase::Hidden => {
                self.edge = cfg.slide_from;
                self.monitor = screen.monitor;
                self.clip = proxy_clip(screen.monitor, screen.work.top);
                self.shown = geometry::shown_rect(slide_area(&screen, cfg.slide_from), cfg.width_pct, cfg.height_pct, cfg.slide_from);
                self.proxied = cfg.smooth_slide && self.snapshot.is_some() && proxy::can_capture(false);
                self.hidden = hidden_rect(self.shown, screen.monitor, self.edge, self.proxied);
                self.current = geometry::axis_pos(self.hidden, self.edge);
                if self.proxied {
                    // placed while away, so it comes back where the picture ends
                    self.window.set_size(self.shown.width, self.shown.height)?;
                    self.place(geometry::axis_pos(self.shown, self.edge))?;
                    let image = self.snapshot.clone().expect("checked above");
                    let at = geometry::with_axis_pos(self.shown, self.edge, self.current);
                    let clip = self.clip;
                    self.proxy()?.show(&image, clip, at)?;
                } else {
                    // a hidden app keeps the size it is given but not the position
                    if self.edge == Edge::Top {
                        self.roll(self.current)?;
                    }
                    self.come_back()?;
                    if self.edge != Edge::Top {
                        self.window.set_size(self.shown.width, self.shown.height)?;
                    }
                    self.place(self.current)?;
                }
                self.prepare_dim(cfg)?;
                self.current
            }
        };
        self.refocus = activate;
        self.start(from, geometry::axis_pos(self.shown, self.edge), true, cfg)?;
        if !self.proxied {
            if activate {
                self.focus()?;
            } else {
                self.window.raise()?;
            }
        }
        Ok(())
    }

    fn proxy(&mut self) -> Result<&mut Proxy, MacError> {
        if self.proxy.is_none() {
            self.proxy = Some(Proxy::create()?);
        }
        Ok(self.proxy.as_mut().expect("created above"))
    }

    pub fn hide(&mut self, cfg: &AppConfig) -> Result<(), MacError> {
        match self.phase {
            Phase::Hidden | Phase::Sliding { showing: false, .. } => return Ok(()),
            // the picture is sliding and the window still away, so the slide just turns around
            Phase::Sliding { showing: true, .. } => {}
            Phase::Shown => {
                self.handoff = None;
                let image = if cfg.smooth_slide && proxy::can_capture(false) { proxy::capture(self.id) } else { None };
                self.proxied = image.is_some();
                self.hidden = hidden_rect(self.shown, self.monitor, self.edge, self.proxied);
                if let Some(image) = image {
                    let at = geometry::with_axis_pos(self.shown, self.edge, self.current);
                    let clip = self.clip;
                    self.proxy()?.show(&image, clip, at)?;
                    self.snapshot = Some(image);
                    self.away_at = Some(Instant::now() + COVERED);
                }
            }
        }
        self.start(self.current, geometry::axis_pos(self.hidden, self.edge), false, cfg)
    }

    fn prepare_dim(&mut self, cfg: &AppConfig) -> Result<(), MacError> {
        self.dim_pct = cfg.dim_pct;
        if cfg.dim_pct == 0 {
            self.dim = None;
            return Ok(());
        }
        let layer = match self.dim.take() {
            Some(layer) => layer,
            None => DimLayer::create()?,
        };
        layer.set_alpha(0);
        // a window that is away cannot have anything ordered below it
        if self.proxied {
            layer.cover_all(self.monitor)?;
        } else {
            layer.cover(self.monitor, self.id)?;
        }
        self.dim = Some(layer);
        Ok(())
    }

    fn shade(&self, pos: i32) {
        let Some(layer) = &self.dim else { return };
        let hidden = geometry::axis_pos(self.hidden, self.edge);
        let shown = geometry::axis_pos(self.shown, self.edge);
        layer.set_alpha(geometry::dim_alpha(self.dim_pct, geometry::shown_fraction(pos, hidden, shown)));
    }

    fn start(&mut self, from: i32, to: i32, showing: bool, cfg: &AppConfig) -> Result<(), MacError> {
        let full_distance = (geometry::axis_pos(self.shown, self.edge) - geometry::axis_pos(self.hidden, self.edge)).abs();
        let slide = geometry::slide_between(from, to, full_distance, cfg.animation_ms);
        self.phase = Phase::Sliding { slide, started: Instant::now(), showing };
        self.step(Instant::now()).map(|_| ())
    }

    /// Moves the slide on to `now`. True while there is more to do.
    pub fn step(&mut self, now: Instant) -> Result<bool, MacError> {
        if let Some(until) = self.handoff {
            if now < until {
                return Ok(true);
            }
            self.handoff = None;
            if let Some(proxy) = &self.proxy {
                proxy.hide();
            }
            return Ok(false);
        }
        let Phase::Sliding { slide, started, showing } = self.phase else {
            return Ok(false);
        };
        if self.away_at.is_some_and(|at| now >= at) {
            self.away_at = None;
            self.send_away()?;
        }
        let elapsed = now.saturating_duration_since(started).as_millis().min(u128::from(u32::MAX)) as u32;
        let pos = if showing { slide.at(elapsed) } else { slide.at_accelerating(elapsed) };
        let moved = match (&self.proxy, self.proxied) {
            (Some(proxy), true) => {
                proxy.move_to(geometry::with_axis_pos(self.shown, self.edge, pos));
                Ok(())
            }
            _ => self.place(pos).and_then(|()| self.roll(pos)),
        };
        if let Err(e) = moved {
            self.phase = Phase::Hidden;
            if let Some(layer) = &self.dim {
                layer.hide();
            }
            return Err(e);
        }
        self.current = pos;
        self.shade(pos);
        if !slide.finished(elapsed) {
            return Ok(true);
        }
        if showing {
            self.phase = Phase::Shown;
            if self.proxied {
                self.come_back()?;
                self.handoff = Some(now + HANDOFF);
            }
            // an app may round its size to whole rows or refuse a size while it moves
            self.window.set_size(self.shown.width, self.shown.height)?;
            self.place(pos)?;
            self.settled = Some(self.window.frame()?);
            if std::mem::take(&mut self.refocus) {
                self.focus()?;
            } else {
                self.window.raise()?;
            }
            if let Some(layer) = &self.dim {
                layer.cover(self.monitor, self.id)?;
            }
        } else {
            self.refocus = false;
            self.phase = Phase::Hidden;
            if let Some(layer) = &self.dim {
                layer.hide();
            }
            self.away_at = None;
            if self.away.is_none() {
                self.send_away()?;
            }
            if let (Some(proxy), true) = (&self.proxy, self.proxied) {
                proxy.hide();
            }
        }
        Ok(self.handoff.is_some())
    }

    /// From the top the real window cannot move under the menu bar, so it shows as much of
    /// its height as the slide has brought below the menu bar. Apps keep a minimum height.
    fn roll(&self, pos: i32) -> Result<(), MacError> {
        if self.edge != Edge::Top {
            return Ok(());
        }
        let below_menu_bar = pos + self.shown.height - self.shown.top;
        self.window.set_size(self.shown.width, below_menu_bar.clamp(1, self.shown.height))
    }

    fn place(&self, pos: i32) -> Result<(), MacError> {
        let r = geometry::with_axis_pos(self.shown, self.edge, pos);
        self.window.set_position(r.left, r.top)
    }

    /// Puts the window back where and how Airquake found it.
    pub fn release(self) -> Result<(), MacError> {
        match take_saved(self.id) {
            Some(saved) => restore(&saved),
            None => Ok(()),
        }
    }
}

fn take_saved(id: u32) -> Option<Saved> {
    let mut list = lock_saved();
    list.iter().position(|s| s.id == id).map(|i| list.remove(i))
}

fn find_window(pid: i32, id: u32) -> Result<Option<Element>, MacError> {
    Ok(Element::application(pid).windows()?.into_iter().find(|w| w.window_id().ok() == Some(id)))
}

fn process_running(pid: i32) -> bool {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some_and(|a| !a.isTerminated())
}

fn restore(saved: &Saved) -> Result<(), MacError> {
    // an app that quit took its windows along; there is nothing to put back
    if !process_running(saved.pid) {
        return Ok(());
    }
    let app = Element::application(saved.pid);
    let Some(window) = find_window(saved.pid, saved.id)? else {
        // the window closed; the app may still be hidden on its behalf
        return if app.is_alive() && app.is_hidden()? { app.set_hidden(false) } else { Ok(()) };
    };
    let mut first = None;
    let mut note = |r: Result<(), MacError>| {
        if let Err(e) = r {
            first.get_or_insert(e);
        }
    };
    note(app.set_hidden(false));
    note(window.set_minimized(false));
    note(window.set_size(saved.frame.width, saved.frame.height));
    note(window.set_position(saved.frame.left, saved.frame.top));
    if saved.enhanced_ui_off {
        note(app.set_enhanced_ui(true));
    }
    first.map_or(Ok(()), Err)
}

pub fn restore_all() -> Vec<MacError> {
    let saved: Vec<Saved> = lock_saved().drain(..).collect();
    saved.iter().filter_map(|s| restore(s).err()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_windows_stop_where_macos_keeps_them_on_screen() {
        let monitor = Rect { left: 0, top: 0, width: 1440, height: 900 };
        let shown = Rect { left: 100, top: 200, width: 800, height: 600 };
        assert_eq!(hidden_rect(shown, monitor, Edge::Bottom, false), Rect { top: 860, ..shown });
        assert_eq!(hidden_rect(shown, monitor, Edge::Left, false), Rect { left: -760, ..shown });
        assert_eq!(hidden_rect(shown, monitor, Edge::Right, false), Rect { left: 1400, ..shown });
        assert_eq!(hidden_rect(shown, monitor, Edge::Top, false), geometry::hidden_rect(shown, monitor, Edge::Top));
    }

    #[test]
    fn pictures_leave_the_screen() {
        let monitor = Rect { left: 0, top: 0, width: 1440, height: 900 };
        let shown = Rect { left: 100, top: 200, width: 800, height: 600 };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            assert_eq!(hidden_rect(shown, monitor, edge, true), geometry::hidden_rect(shown, monitor, edge));
        }
    }

    #[test]
    fn top_slides_start_below_the_menu_bar() {
        let monitor = Rect { left: 0, top: 0, width: 1440, height: 900 };
        let screen = Screen { number: 1, monitor, work: Rect { top: 25, height: 800, ..monitor }, primary: true };
        assert_eq!(slide_area(&screen, Edge::Top), Rect { left: 0, top: 25, width: 1440, height: 800 });
        assert_eq!(slide_area(&screen, Edge::Left), geometry::slide_area(&screen, Edge::Left));
    }
}
