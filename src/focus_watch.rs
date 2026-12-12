use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use thiserror::Error;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use crate::ipc;

static TARGET: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Error)]
pub enum FocusError {
    #[error("could not watch focus changes (SetWinEventHook failed)")]
    HookFailed,
    #[error("could not watch windows being moved or resized (SetWinEventHook failed)")]
    MoveSizeHookFailed,
    #[error("could not watch windows changing place (SetWinEventHook failed)")]
    LocationHookFailed,
}

pub fn should_hide(app_pid: u32, foreground_pid: u32, hide_on_focus_loss: bool) -> bool {
    hide_on_focus_loss && foreground_pid != 0 && foreground_pid != app_pid
}

pub struct FocusHook(HWINEVENTHOOK);

impl FocusHook {
    pub fn install(target: HWND) -> Result<FocusHook, FocusError> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            return Err(FocusError::HookFailed);
        }
        Ok(FocusHook(hook))
    }
}

/// Reports the start and end of a user's drag to move or resize a window, so a resize can be told
/// apart from an app adjusting its own size.
pub struct MoveSizeHook(HWINEVENTHOOK);

impl MoveSizeHook {
    pub fn install(target: HWND) -> Result<MoveSizeHook, FocusError> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_MOVESIZESTART,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(on_move_size),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            return Err(FocusError::MoveSizeHookFailed);
        }
        Ok(MoveSizeHook(hook))
    }
}

/// Reports windows that changed place by any means: a drag, Win+Shift+Arrow, or the app itself.
pub struct LocationHook(HWINEVENTHOOK);

impl LocationHook {
    pub fn install(target: HWND) -> Result<LocationHook, FocusError> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(on_location),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            return Err(FocusError::LocationHookFailed);
        }
        Ok(LocationHook(hook))
    }
}

impl Drop for LocationHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

unsafe extern "system" fn on_location(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // carets, cursors and controls move all the time; only whole windows matter here
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut c_void);
    PostMessageW(Some(target), ipc::WM_APP_LOCATION, WPARAM(0), LPARAM(hwnd.0 as isize))
        .expect("post window location change to main window");
}

impl Drop for MoveSizeHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

unsafe extern "system" fn on_move_size(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut c_void);
    PostMessageW(Some(target), ipc::WM_APP_MOVE_SIZE, WPARAM(event as usize), LPARAM(hwnd.0 as isize))
        .expect("post move or resize to main window");
}

impl Drop for FocusHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

// Posts instead of handling inline so all app state is touched only from the message loop.
unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut c_void);
    PostMessageW(Some(target), ipc::WM_APP_FOREGROUND, WPARAM(0), LPARAM(hwnd.0 as isize))
        .expect("post foreground change to main window");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_when_another_process_takes_focus() {
        assert!(should_hide(10, 20, true));
    }

    #[test]
    fn own_dialogs_do_not_hide() {
        assert!(!should_hide(10, 10, true));
    }

    #[test]
    fn disabled_never_hides() {
        assert!(!should_hide(10, 20, false));
    }

    #[test]
    fn no_foreground_window_does_not_hide() {
        assert!(!should_hide(10, 0, true));
    }
}
