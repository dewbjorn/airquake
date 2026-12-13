//! One adopted window and its slide in and out.
//!
//! macOS has no public way to hide a single window of another app, so a window slides as far
//! toward its edge as macOS lets it go and then leaves: the whole app is hidden when this is
//! its only window, otherwise the window is minimized so the app's other windows stay.

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

use super::ax::Element;
use super::dim::DimLayer;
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
}

impl QuakeWindow {
    pub fn adopt(window: Element) -> Result<QuakeWindow, MacError> {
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
        };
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
        self.hidden = geometry::hidden_rect(self.shown, self.monitor, self.edge);
        self.current = geometry::axis_pos(self.shown, self.edge);
        if let Some(layer) = &self.dim {
            layer.cover(self.monitor, self.id)?;
        }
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
            Phase::Sliding { showing: false, .. } => self.current,
            Phase::Hidden => {
                self.come_back()?;
                self.edge = cfg.slide_from;
                self.monitor = screen.monitor;
                self.shown = geometry::shown_rect(slide_area(&screen, cfg.slide_from), cfg.width_pct, cfg.height_pct, cfg.slide_from);
                self.hidden = geometry::hidden_rect(self.shown, screen.monitor, self.edge);
                self.current = geometry::axis_pos(self.hidden, self.edge);
                self.window.set_size(self.shown.width, self.shown.height)?;
                self.place(self.current)?;
                self.prepare_dim(cfg)?;
                self.current
            }
        };
        self.start(from, geometry::axis_pos(self.shown, self.edge), true, cfg)?;
        if activate {
            self.focus()?;
        } else {
            self.window.raise()?;
        }
        self.refocus = activate;
        Ok(())
    }

    pub fn hide(&mut self, cfg: &AppConfig) -> Result<(), MacError> {
        match self.phase {
            Phase::Hidden | Phase::Sliding { showing: false, .. } => Ok(()),
            Phase::Shown | Phase::Sliding { showing: true, .. } => self.start(self.current, geometry::axis_pos(self.hidden, self.edge), false, cfg),
        }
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
        layer.cover(self.monitor, self.id)?;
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
        let Phase::Sliding { slide, started, showing } = self.phase else {
            return Ok(false);
        };
        let elapsed = now.saturating_duration_since(started).as_millis().min(u128::from(u32::MAX)) as u32;
        let pos = slide.at(elapsed);
        if let Err(e) = self.place(pos) {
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
            // an app may round its size to whole rows or refuse a size while it moves
            self.window.set_size(self.shown.width, self.shown.height)?;
            self.place(pos)?;
            self.settled = Some(self.window.frame()?);
            if std::mem::take(&mut self.refocus) {
                self.focus()?;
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
            self.send_away()?;
        }
        Ok(false)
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
    fn top_slides_start_below_the_menu_bar() {
        let monitor = Rect { left: 0, top: 0, width: 1440, height: 900 };
        let screen = Screen { number: 1, monitor, work: Rect { top: 25, height: 800, ..monitor }, primary: true };
        assert_eq!(slide_area(&screen, Edge::Top), Rect { left: 0, top: 25, width: 1440, height: 800 });
        assert_eq!(slide_area(&screen, Edge::Left), geometry::slide_area(&screen, Edge::Left));
    }
}
