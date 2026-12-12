use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use thiserror::Error;
use windows::Win32::Foundation::{SetLastError, HWND, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, SetWindowRgn};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, IsIconic, IsWindow, IsZoomed,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WINDOWPLACEMENT,
    WS_CAPTION, WS_EX_TOPMOST, WS_THICKFRAME,
};

use crate::config::{AppConfig, Monitor};
use crate::dim::DimLayer;
use crate::geometry::{self, Edge, Insets, Rect, Screen, Slide};
use crate::shell_worker::ShellWorker;
use crate::win;

#[derive(Debug, Error)]
pub enum QuakeError {
    #[error("{0}")]
    Win(#[from] windows::core::Error),
    #[error("the window runs as administrator and Airquake does not, so it cannot control it")]
    Elevated,
    #[error("Windows refused to bring the window to the front")]
    Focus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseKind {
    Hidden,
    Shown,
    SlidingIn,
    SlidingOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAction {
    Show,
    Hide,
    Focus,
}

pub fn toggle_action(kind: PhaseKind, focused: bool) -> ToggleAction {
    match kind {
        PhaseKind::Hidden | PhaseKind::SlidingOut => ToggleAction::Show,
        PhaseKind::SlidingIn => ToggleAction::Hide,
        PhaseKind::Shown if focused => ToggleAction::Hide,
        PhaseKind::Shown => ToggleAction::Focus,
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Hidden,
    Shown,
    Sliding { slide: Slide, started: Instant, showing: bool },
}

struct Saved {
    hwnd: isize,
    placement: WINDOWPLACEMENT,
    topmost: bool,
    style: isize,
    tab_deleted: bool,
}

static SAVED: Mutex<Vec<Saved>> = Mutex::new(Vec::new());

fn lock_saved() -> MutexGuard<'static, Vec<Saved>> {
    // poisoned only after a panic, which is exactly when restoring matters most
    SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn take_saved(key: isize) -> Option<Saved> {
    let mut list = lock_saved();
    list.iter().position(|s| s.hwnd == key).map(|i| list.remove(i))
}

pub struct QuakeWindow {
    hwnd: HWND,
    pid: u32,
    style: isize,
    insets: Insets,
    phase: Phase,
    edge: Edge,
    monitor: Rect,
    shown: Rect,
    hidden: Rect,
    current: i32,
    clipped: bool,
    dim: Option<DimLayer>,
    dim_pct: u32,
    dim_monitor: Rect,
    on_top: bool,
}

impl QuakeWindow {
    pub fn adopt(hwnd: HWND) -> Result<QuakeWindow, QuakeError> {
        let pid = win::window_pid(hwnd);
        if !win::process_elevated(std::process::id())? && win::process_elevated(pid)? {
            return Err(QuakeError::Elevated);
        }
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(hwnd, &mut placement)? };
        let topmost = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_TOPMOST.0 as isize != 0;
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
        let key = hwnd.0 as isize;
        lock_saved().push(Saved { hwnd: key, placement, topmost, style, tab_deleted: false });
        unsafe {
            if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
        }
        let insets = match win::frame_insets(hwnd).and_then(|insets| win::set_transitions(hwnd, false).map(|()| insets)) {
            Ok(insets) => insets,
            Err(e) => {
                // frame_insets or set_transitions failed after we already un-zoomed the window above; put it back
                // the way it was found before reporting the root-cause error.
                if let Some(saved) = take_saved(key) {
                    let _ = restore(&saved, add_tab);
                }
                return Err(e.into());
            }
        };
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        Ok(QuakeWindow { hwnd, pid, style, insets, phase: Phase::Hidden,
            edge: Edge::Top,
            monitor: Rect::default(),
            shown: Rect::default(),
            hidden: Rect::default(),
            current: 0,
            clipped: false,
            dim: None,
            dim_pct: 0,
            dim_monitor: Rect::default(),
            on_top: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn visible_rect(&self) -> windows::core::Result<Rect> {
        win::visible_rect(self.hwnd)
    }

    /// Takes where the window is now as its shown place on `screen`, so the next slide out
    /// starts there instead of jumping back to where Airquake put it. On a new monitor the window
    /// is first moved flush to the slide edge, since Windows keeps moved windows above the taskbar.
    pub fn rebase(&mut self, screen: Screen) -> windows::core::Result<()> {
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        self.shown = win::window_rect(self.hwnd)?;
        if screen.monitor != self.monitor {
            let area = geometry::slide_area(&screen, self.edge);
            let offset = geometry::offset_to_edge(self.visible_rect()?, area, self.edge);
            if offset != 0 {
                let pos = geometry::axis_pos(self.shown, self.edge) + offset;
                self.shown = geometry::with_axis_pos(self.shown, self.edge, pos);
                let r = self.shown;
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                unsafe { SetWindowPos(self.hwnd, None, r.left, r.top, 0, 0, flags)? };
            }
        }
        self.monitor = screen.monitor;
        self.hidden = geometry::hidden_rect(self.shown, self.monitor, self.edge);
        self.current = geometry::axis_pos(self.shown, self.edge);
        if let Some(layer) = &self.dim {
            layer.cover(self.monitor, self.hwnd, self.on_top)?;
            self.dim_monitor = self.monitor;
        }
        Ok(())
    }

    /// Whether the shown window now sits mostly on another monitor than the one it was placed on.
    pub fn changed_monitor(&self) -> windows::core::Result<bool> {
        if !matches!(self.phase, Phase::Shown) {
            return Ok(false);
        }
        let screen = geometry::screen_for_rect(self.visible_rect()?, &win::screens()?);
        Ok(screen.is_some_and(|s| s.monitor != self.monitor))
    }

    pub fn dim_hwnd(&self) -> Option<HWND> {
        self.dim.as_ref().map(DimLayer::hwnd)
    }

    /// Moves the dim layer to the monitor the shown window is on now.
    pub fn follow_dim(&mut self) -> windows::core::Result<()> {
        let Some(layer) = &self.dim else { return Ok(()) };
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        let Some(screen) = geometry::screen_for_rect(self.visible_rect()?, &win::screens()?) else {
            return Ok(());
        };
        if screen.monitor != self.dim_monitor {
            layer.cover(screen.monitor, self.hwnd, self.on_top)?;
            self.dim_monitor = screen.monitor;
        }
        Ok(())
    }

    pub fn is_alive(&self) -> bool {
        unsafe { IsWindow(Some(self.hwnd)).as_bool() }
    }

    pub fn kind(&self) -> PhaseKind {
        match self.phase {
            Phase::Hidden => PhaseKind::Hidden,
            Phase::Shown => PhaseKind::Shown,
            Phase::Sliding { showing: true, .. } => PhaseKind::SlidingIn,
            Phase::Sliding { showing: false, .. } => PhaseKind::SlidingOut,
        }
    }

    pub fn is_focused(&self) -> bool {
        win::window_pid(unsafe { GetForegroundWindow() }) == self.pid
    }

    pub fn focus(&self) -> Result<(), QuakeError> {
        set_foreground(self.hwnd)
    }

    /// `activate` false shows the window without taking focus, for a peek from the screen edge.
    pub fn show(&mut self, cfg: &AppConfig, shell: &ShellWorker, screen: Screen, activate: bool) -> Result<(), QuakeError> {
        let from = match self.phase {
            Phase::Shown | Phase::Sliding { showing: true, .. } => return Ok(()),
            Phase::Sliding { showing: false, .. } => self.current,
            Phase::Hidden => {
                let current = unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) };
                set_style(self.hwnd, chrome_style(current, self.style, cfg.hide_title_bar))?;
                let insets = if cfg.hide_title_bar {
                    // without the caption the top becomes a resize border too, so the insets change
                    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
                    unsafe { SetWindowPos(self.hwnd, None, 0, 0, 0, 0, flags)? };
                    win::frame_insets(self.hwnd)?
                } else {
                    self.insets
                };
                let visible = geometry::shown_rect(geometry::slide_area(&screen, cfg.slide_from), cfg.width_pct, cfg.height_pct, cfg.slide_from);
                self.edge = cfg.slide_from;
                self.monitor = screen.monitor;
                self.shown = geometry::with_insets(visible, insets);
                self.hidden = geometry::hidden_rect(self.shown, screen.monitor, self.edge);
                self.current = geometry::axis_pos(self.hidden, self.edge);
                // clip before showing, or the first frame could land on a neighbouring monitor
                self.clip(self.current)?;
                let z = if cfg.always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                self.place(self.current, Some(z), SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_FRAMECHANGED)?;
                self.prepare_dim(cfg)?;
                self.current
            }
        };
        if cfg.hide_from_taskbar {
            shell.delete_tab(self.hwnd, &cfg.name);
            let key = self.hwnd.0 as isize;
            if let Some(saved) = lock_saved().iter_mut().find(|s| s.hwnd == key) {
                saved.tab_deleted = true;
            }
        }
        self.start(from, geometry::axis_pos(self.shown, self.edge), true, cfg)?;
        if activate {
            set_foreground(self.hwnd)?;
        }
        Ok(())
    }

    pub fn hide(&mut self, cfg: &AppConfig) -> Result<(), QuakeError> {
        match self.phase {
            Phase::Hidden | Phase::Sliding { showing: false, .. } => Ok(()),
            Phase::Shown | Phase::Sliding { showing: true, .. } => {
                self.start(self.current, geometry::axis_pos(self.hidden, self.edge), false, cfg)
            }
        }
    }

    fn prepare_dim(&mut self, cfg: &AppConfig) -> windows::core::Result<()> {
        self.dim_pct = cfg.dim_pct;
        self.on_top = cfg.always_on_top;
        if cfg.dim_pct == 0 {
            self.dim = None;
            return Ok(());
        }
        let layer = match self.dim.take() {
            Some(layer) => layer,
            None => DimLayer::create()?,
        };
        layer.set_alpha(0)?;
        layer.cover(self.monitor, self.hwnd, cfg.always_on_top)?;
        self.dim_monitor = self.monitor;
        self.dim = Some(layer);
        Ok(())
    }

    fn shade(&self, pos: i32) -> windows::core::Result<()> {
        let Some(layer) = &self.dim else { return Ok(()) };
        let hidden = geometry::axis_pos(self.hidden, self.edge);
        let shown = geometry::axis_pos(self.shown, self.edge);
        layer.set_alpha(geometry::dim_alpha(self.dim_pct, geometry::shown_fraction(pos, hidden, shown)))
    }

    fn start(&mut self, from: i32, to: i32, showing: bool, cfg: &AppConfig) -> Result<(), QuakeError> {
        let full_distance = (geometry::axis_pos(self.shown, self.edge) - geometry::axis_pos(self.hidden, self.edge)).abs();
        let slide = geometry::slide_between(from, to, full_distance, cfg.animation_ms);
        self.phase = Phase::Sliding { slide, started: Instant::now(), showing };
        self.step(Instant::now()).map(|_| ())
    }

    pub fn step(&mut self, now: Instant) -> Result<bool, QuakeError> {
        let Phase::Sliding { slide, started, showing } = self.phase else {
            return Ok(false);
        };
        let elapsed = now.saturating_duration_since(started).as_millis().min(u128::from(u32::MAX)) as u32;
        let pos = slide.at(elapsed);
        if let Err(e) = self.slide_to(pos, showing) {
            self.phase = Phase::Hidden;
            if let Some(layer) = &self.dim {
                layer.hide();
            }
            return Err(e);
        }
        self.current = pos;
        self.shade(pos)?;
        if !slide.finished(elapsed) {
            return Ok(true);
        }
        if showing {
            self.phase = Phase::Shown;
            // re-apply: crossing into a monitor with another DPI can make the app resize itself
            self.place(pos, None, SWP_NOACTIVATE | SWP_NOZORDER)?;
            // at rest only the invisible resize border can stick out, so clipping would only cost the shadow
            self.unclip()?;
        } else {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            if let Some(layer) = &self.dim {
                layer.hide();
            }
            self.phase = Phase::Hidden;
        }
        Ok(false)
    }

    // the clip must never be larger than the new position allows: grow it after moving in,
    // shrink it before moving out
    fn slide_to(&mut self, pos: i32, showing: bool) -> Result<(), QuakeError> {
        if showing {
            self.place(pos, None, SWP_NOACTIVATE | SWP_NOZORDER)?;
            self.clip(pos)
        } else {
            self.clip(pos)?;
            self.place(pos, None, SWP_NOACTIVATE | SWP_NOZORDER)
        }
    }

    fn place(&self, pos: i32, insert_after: Option<HWND>, flags: SET_WINDOW_POS_FLAGS) -> Result<(), QuakeError> {
        let r = geometry::with_axis_pos(self.shown, self.edge, pos);
        unsafe { SetWindowPos(self.hwnd, insert_after, r.left, r.top, r.width, r.height, flags)? };
        Ok(())
    }

    fn unclip(&mut self) -> Result<(), QuakeError> {
        if self.clipped {
            set_region(self.hwnd, None)?;
            self.clipped = false;
        }
        Ok(())
    }

    fn clip(&mut self, pos: i32) -> Result<(), QuakeError> {
        let window = geometry::with_axis_pos(self.shown, self.edge, pos);
        match geometry::clip_to(window, self.monitor) {
            Some(r) => {
                set_region(self.hwnd, Some(r))?;
                self.clipped = true;
            }
            None => self.unclip()?,
        }
        Ok(())
    }

    pub fn release(self, shell: &ShellWorker, name: &str) -> Result<(), QuakeError> {
        let readd_tab = |hwnd| {
            shell.add_tab(hwnd, name);
            Ok(())
        };
        match take_saved(self.hwnd.0 as isize) {
            Some(saved) => Ok(restore(&saved, readd_tab)?),
            None => Ok(()),
        }
    }
}

/// The config after the user moved the window to `screen`, and, when `resized`, dragged its free
/// edge to make it `visible`. Apps that follow the mouse keep doing so. Only the slide axis size is
/// taken, the other one is not resizable from the free edge.
pub fn followed_config(cfg: &AppConfig, screen: &Screen, visible: Rect, resized: bool) -> AppConfig {
    let mut next = cfg.clone();
    if let Monitor::Number(_) = cfg.monitor {
        next.monitor = Monitor::Number(screen.number);
    }
    if resized {
        let area = geometry::slide_area(screen, cfg.slide_from);
        match cfg.slide_from {
            Edge::Top | Edge::Bottom => next.height_pct = geometry::size_pct(visible.height, area.height),
            Edge::Left | Edge::Right => next.width_pct = geometry::size_pct(visible.width, area.width),
        }
    }
    next
}

pub fn focus_target(foreground: HWND, own: Option<HWND>) -> Option<HWND> {
    (!foreground.is_invalid() && Some(foreground) != own).then_some(foreground)
}

pub fn return_focus(target: HWND) -> Result<(), QuakeError> {
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Ok(());
    }
    set_foreground(target)
}

fn set_region(hwnd: HWND, clip: Option<Rect>) -> windows::core::Result<()> {
    unsafe {
        let region = match clip {
            Some(r) => {
                let region = CreateRectRgn(r.left, r.top, r.left + r.width, r.top + r.height);
                if region.is_invalid() {
                    return Err(windows::core::Error::from_thread());
                }
                Some(region)
            }
            None => None,
        };
        // on success the window owns the region; on failure it is still ours to delete
        if SetWindowRgn(hwnd, region, true) == 0 {
            let e = windows::core::Error::from_thread();
            if let Some(region) = region {
                let _ = DeleteObject(region.into());
            }
            return Err(e);
        }
    }
    Ok(())
}

fn set_foreground(hwnd: HWND) -> Result<(), QuakeError> {
    if unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        Ok(())
    } else {
        Err(QuakeError::Focus)
    }
}

fn restore(saved: &Saved, readd_tab: impl FnOnce(HWND) -> windows::core::Result<()>) -> windows::core::Result<()> {
    let hwnd = HWND(saved.hwnd as *mut c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Ok(());
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
        let transitions_result = win::set_transitions(hwnd, true);
        let region_result = set_region(hwnd, None);
        let current = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let style_result = set_style(hwnd, chrome_style(current, saved.style, false));
        let placement_result = SetWindowPlacement(hwnd, &saved.placement);
        let z = if saved.topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        let zorder_result = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, flags);
        // Windows remembers DeleteTab even when the window is hidden and shown again, which
        // keeps it out of the taskbar and Alt+Tab, so the tab has to be added back explicitly
        let tab_result = if saved.tab_deleted { readd_tab(hwnd) } else { Ok(()) };
        transitions_result?;
        region_result?;
        style_result?;
        placement_result?;
        zorder_result?;
        tab_result?;
    }
    Ok(())
}

// a fresh COM object, so restoring from the panic hook needs no state; COM is initialized on
// the main thread, where every restore runs
fn add_tab(hwnd: HWND) -> windows::core::Result<()> {
    unsafe {
        let taskbar: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        taskbar.AddTab(hwnd)
    }
}

// only the chrome bits move; the rest (WS_VISIBLE, WS_MAXIMIZE, ...) must stay as the window has them now.
// Hiding the title bar keeps the resize border, so the window can still be resized.
fn chrome_style(current: isize, original: isize, hide_title_bar: bool) -> isize {
    let chrome = (WS_CAPTION | WS_THICKFRAME).0 as isize;
    let kept = if hide_title_bar { WS_THICKFRAME.0 as isize } else { chrome };
    (current & !chrome) | (original & kept)
}

fn set_style(hwnd: HWND, style: isize) -> windows::core::Result<()> {
    // SetWindowLongPtrW returns 0 both on failure and when the previous style was 0
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if SetWindowLongPtrW(hwnd, GWL_STYLE, style) == 0 {
            let e = windows::core::Error::from_thread();
            if e.code().is_err() {
                return Err(e);
            }
        }
    }
    Ok(())
}

pub fn restore_all() -> Vec<windows::core::Error> {
    let saved: Vec<Saved> = lock_saved().drain(..).collect();
    saved.iter().filter_map(|s| restore(s, add_tab).err()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_CLIPCHILDREN, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};

    #[test]
    fn toggle_action_hidden_shows() {
        assert_eq!(toggle_action(PhaseKind::Hidden, false), ToggleAction::Show);
        assert_eq!(toggle_action(PhaseKind::Hidden, true), ToggleAction::Show);
    }

    #[test]
    fn toggle_action_shown_and_focused_hides() {
        assert_eq!(toggle_action(PhaseKind::Shown, true), ToggleAction::Hide);
    }

    #[test]
    fn toggle_action_shown_unfocused_focuses() {
        assert_eq!(toggle_action(PhaseKind::Shown, false), ToggleAction::Focus);
    }

    #[test]
    fn toggle_action_mid_slide_reverses() {
        assert_eq!(toggle_action(PhaseKind::SlidingIn, false), ToggleAction::Hide);
        assert_eq!(toggle_action(PhaseKind::SlidingIn, true), ToggleAction::Hide);
        assert_eq!(toggle_action(PhaseKind::SlidingOut, false), ToggleAction::Show);
        assert_eq!(toggle_action(PhaseKind::SlidingOut, true), ToggleAction::Show);
    }

    #[test]
    fn chrome_style_strips_only_the_title_bar() {
        let current = (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN).0 as isize;
        let stripped = chrome_style(current, current, true);
        assert_eq!(stripped & WS_CAPTION.0 as isize, 0);
        assert_eq!(stripped & WS_THICKFRAME.0 as isize, WS_THICKFRAME.0 as isize);
        assert_eq!(stripped & WS_CLIPCHILDREN.0 as isize, WS_CLIPCHILDREN.0 as isize);
    }

    #[test]
    fn chrome_style_does_not_add_a_resize_border_the_app_never_had() {
        let original = (WS_OVERLAPPEDWINDOW.0 & !WS_THICKFRAME.0) as isize;
        assert_eq!(chrome_style(original, original, true) & WS_THICKFRAME.0 as isize, 0);
    }

    #[test]
    fn chrome_style_restores_original_chrome_bits() {
        let original = WS_OVERLAPPEDWINDOW.0 as isize;
        let stripped = original & !((WS_CAPTION | WS_THICKFRAME).0 as isize);
        assert_eq!(chrome_style(stripped, original, false), original);
    }

    #[test]
    fn chrome_style_leaves_visibility_and_size_state_alone() {
        let original = (WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MAXIMIZE).0 as isize;
        let hidden_now = WS_OVERLAPPEDWINDOW.0 as isize;
        assert_eq!(chrome_style(hidden_now, original, false), hidden_now);
        assert_eq!(chrome_style(hidden_now, original, true) & (WS_VISIBLE | WS_MAXIMIZE).0 as isize, 0);
    }

    fn screen(number: u32) -> Screen {
        let monitor = Rect { left: 1920 * (number as i32 - 1), top: 0, width: 1920, height: 1080 };
        Screen { number, monitor, work: Rect { height: 1040, ..monitor }, primary: number == 1 }
    }

    const VISIBLE: Rect = Rect { left: 0, top: 0, width: 960, height: 832 };

    #[test]
    fn followed_config_moves_a_pinned_app_to_the_new_monitor() {
        let cfg = AppConfig { monitor: Monitor::Number(1), ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(2), VISIBLE, false), AppConfig { monitor: Monitor::Number(2), ..cfg.clone() });
        assert_eq!(followed_config(&cfg, &screen(1), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_keeps_following_the_mouse() {
        let cfg = AppConfig { monitor: Monitor::Mouse, ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(2), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_ignores_the_size_unless_the_user_resized() {
        let cfg = AppConfig { width_pct: 100, height_pct: 40, ..AppConfig::template() };
        assert_eq!(followed_config(&cfg, &screen(1), VISIBLE, false), cfg);
    }

    #[test]
    fn followed_config_takes_the_slide_axis_size_of_a_resize() {
        let base = AppConfig { width_pct: 100, height_pct: 40, ..AppConfig::template() };
        let top = AppConfig { slide_from: Edge::Top, ..base.clone() };
        let bottom = AppConfig { slide_from: Edge::Bottom, ..base.clone() };
        let left = AppConfig { slide_from: Edge::Left, ..base.clone() };
        let right = AppConfig { slide_from: Edge::Right, ..base };
        assert_eq!(followed_config(&top, &screen(1), VISIBLE, true), AppConfig { height_pct: 80, ..top.clone() });
        // the taskbar is at the bottom, so a bottom slide measures against the whole monitor height
        assert_eq!(followed_config(&bottom, &screen(1), VISIBLE, true), AppConfig { height_pct: 77, ..bottom.clone() });
        assert_eq!(followed_config(&left, &screen(1), VISIBLE, true), AppConfig { width_pct: 50, ..left.clone() });
        assert_eq!(followed_config(&right, &screen(1), VISIBLE, true), AppConfig { width_pct: 50, ..right.clone() });
    }

    #[test]
    fn focus_target_remembers_other_windows_only() {
        let own = HWND(1 as *mut c_void);
        let other = HWND(2 as *mut c_void);
        assert_eq!(focus_target(other, Some(own)), Some(other));
        assert_eq!(focus_target(other, None), Some(other));
        assert_eq!(focus_target(own, Some(own)), None);
        assert_eq!(focus_target(HWND::default(), Some(own)), None);
    }
}
