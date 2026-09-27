use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use thiserror::Error;
use windows::Win32::Foundation::{SetLastError, HWND, WIN32_ERROR};
use windows::Win32::UI::Shell::ITaskbarList;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, IsIconic, IsWindow, IsZoomed,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WINDOWPLACEMENT,
    WS_CAPTION, WS_EX_TOPMOST, WS_THICKFRAME,
};

use crate::config::AppConfig;
use crate::geometry::{self, Insets, Rect, Slide};
use crate::win;

#[derive(Debug, Error)]
pub enum QuakeError {
    #[error("{0}")]
    Win(#[from] windows::core::Error),
    #[error("the window runs as administrator and airquake does not, so it cannot control it")]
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
    shown: Rect,
    hidden_top: i32,
    current_top: i32,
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
        lock_saved().push(Saved { hwnd: key, placement, topmost, style });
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
                    let _ = restore(&saved);
                }
                return Err(e.into());
            }
        };
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        Ok(QuakeWindow { hwnd, pid, style, insets, phase: Phase::Hidden, shown: Rect::default(), hidden_top: 0, current_top: 0 })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn pid(&self) -> u32 {
        self.pid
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

    pub fn show(&mut self, cfg: &AppConfig, taskbar: &ITaskbarList) -> Result<(), QuakeError> {
        let from = match self.phase {
            Phase::Shown | Phase::Sliding { showing: true, .. } => return Ok(()),
            Phase::Sliding { showing: false, .. } => self.current_top,
            Phase::Hidden => {
                let work = win::work_area_at_cursor()?;
                let current = unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) };
                set_style(self.hwnd, chrome_style(current, self.style, cfg.hide_title_bar))?;
                let insets = shown_insets(self.insets, cfg.hide_title_bar);
                self.shown = geometry::with_insets(geometry::shown_rect(work, cfg.width_pct, cfg.height_pct), insets);
                self.hidden_top = work.top - self.shown.height;
                self.current_top = self.hidden_top;
                let z = if cfg.always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                self.place(self.hidden_top, Some(z), SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_FRAMECHANGED)?;
                self.hidden_top
            }
        };
        if cfg.hide_from_taskbar {
            unsafe { taskbar.DeleteTab(self.hwnd)? };
        }
        self.start(from, self.shown.top, true, cfg)?;
        set_foreground(self.hwnd)
    }

    pub fn hide(&mut self, cfg: &AppConfig) -> Result<(), QuakeError> {
        match self.phase {
            Phase::Hidden | Phase::Sliding { showing: false, .. } => Ok(()),
            Phase::Shown | Phase::Sliding { showing: true, .. } => {
                self.start(self.current_top, self.hidden_top, false, cfg)
            }
        }
    }

    fn start(&mut self, from: i32, to: i32, showing: bool, cfg: &AppConfig) -> Result<(), QuakeError> {
        let full_distance = self.shown.top - self.hidden_top;
        let slide = geometry::slide_between(from, to, full_distance, cfg.animation_ms);
        self.phase = Phase::Sliding { slide, started: Instant::now(), showing };
        self.step(Instant::now()).map(|_| ())
    }

    pub fn step(&mut self, now: Instant) -> Result<bool, QuakeError> {
        let Phase::Sliding { slide, started, showing } = self.phase else {
            return Ok(false);
        };
        let elapsed = now.saturating_duration_since(started).as_millis().min(u128::from(u32::MAX)) as u32;
        let top = slide.top_at(elapsed);
        if let Err(e) = self.place(top, None, SWP_NOACTIVATE | SWP_NOZORDER) {
            self.phase = Phase::Hidden;
            return Err(e);
        }
        self.current_top = top;
        if !slide.finished(elapsed) {
            return Ok(true);
        }
        if showing {
            self.phase = Phase::Shown;
            // re-apply: crossing into a monitor with another DPI can make the app resize itself
            self.place(self.shown.top, None, SWP_NOACTIVATE | SWP_NOZORDER)?;
        } else {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.phase = Phase::Hidden;
        }
        Ok(false)
    }

    fn place(&self, top: i32, insert_after: Option<HWND>, flags: SET_WINDOW_POS_FLAGS) -> Result<(), QuakeError> {
        let r = self.shown;
        unsafe { SetWindowPos(self.hwnd, insert_after, r.left, top, r.width, r.height, flags)? };
        Ok(())
    }

    pub fn release(self) -> Result<(), QuakeError> {
        match take_saved(self.hwnd.0 as isize) {
            Some(saved) => Ok(restore(&saved)?),
            None => Ok(()),
        }
    }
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

fn set_foreground(hwnd: HWND) -> Result<(), QuakeError> {
    if unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        Ok(())
    } else {
        Err(QuakeError::Focus)
    }
}

fn restore(saved: &Saved) -> windows::core::Result<()> {
    let hwnd = HWND(saved.hwnd as *mut c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Ok(());
        }
        // hide first so the re-show adds back the taskbar button removed by DeleteTab
        let _ = ShowWindow(hwnd, SW_HIDE);
        let transitions_result = win::set_transitions(hwnd, true);
        let current = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let style_result = set_style(hwnd, chrome_style(current, saved.style, false));
        let placement_result = SetWindowPlacement(hwnd, &saved.placement);
        let z = if saved.topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        let zorder_result = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, flags);
        transitions_result?;
        style_result?;
        placement_result?;
        zorder_result?;
    }
    Ok(())
}

// only the chrome bits move; the rest (WS_VISIBLE, WS_MAXIMIZE, ...) must stay as the window has them now
fn chrome_style(current: isize, original: isize, hide_title_bar: bool) -> isize {
    let chrome = (WS_CAPTION | WS_THICKFRAME).0 as isize;
    let wanted = if hide_title_bar { 0 } else { original & chrome };
    (current & !chrome) | wanted
}

// the measured insets are invisible resize borders, which go away with WS_THICKFRAME
fn shown_insets(measured: Insets, hide_title_bar: bool) -> Insets {
    if hide_title_bar {
        Insets::default()
    } else {
        measured
    }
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
    saved.iter().filter_map(|s| restore(s).err()).collect()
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
    fn chrome_style_strips_title_bar_and_resize_border_only() {
        let current = (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN).0 as isize;
        let stripped = chrome_style(current, current, true);
        assert_eq!(stripped & (WS_CAPTION | WS_THICKFRAME).0 as isize, 0);
        assert_eq!(stripped & WS_CLIPCHILDREN.0 as isize, WS_CLIPCHILDREN.0 as isize);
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

    #[test]
    fn frameless_window_has_no_insets() {
        let measured = Insets { left: 7, top: 0, right: 7, bottom: 7 };
        assert_eq!(shown_insets(measured, true), Insets::default());
        assert_eq!(shown_insets(measured, false), measured);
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
