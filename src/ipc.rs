use thiserror::Error;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowW, PostMessageW, WM_APP};

use crate::win;

pub const MAIN_CLASS: PCWSTR = w!("airquake.main");
pub const WM_APP_RELOAD: u32 = WM_APP + 1;
pub const WM_APP_FOREGROUND: u32 = WM_APP + 2;
pub const WM_APP_TRAY: u32 = WM_APP + 3;
pub const WM_APP_TASKBAR_CREATED: u32 = WM_APP + 4;
pub const WM_APP_OPEN_SETTINGS: u32 = WM_APP + 5;
pub const WM_APP_MOVE_SIZE: u32 = WM_APP + 6;
pub const WM_APP_LOCATION: u32 = WM_APP + 7;
pub const WM_APP_DIM_CLICK: u32 = WM_APP + 8;
pub const WM_APP_UPDATE_CHECKED: u32 = WM_APP + 9;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("Airquake is not running")]
    NotRunning,
    #[error(transparent)]
    Win(#[from] windows::core::Error),
}

pub fn post_reload() -> Result<(), IpcError> {
    post_reload_to(MAIN_CLASS)
}

pub fn post_reload_to(class: PCWSTR) -> Result<(), IpcError> {
    post_to(class, WM_APP_RELOAD)
}

/// Asks the running instance to open its settings window, and lets it take the foreground,
/// which only this freshly launched process is allowed to do.
pub fn post_open_settings() -> Result<(), IpcError> {
    post_open_settings_to(MAIN_CLASS)
}

pub fn post_open_settings_to(class: PCWSTR) -> Result<(), IpcError> {
    let hwnd = find(class)?;
    // fails when this process may not take the foreground either; settings then opens behind others
    let _ = unsafe { AllowSetForegroundWindow(win::window_pid(hwnd)) };
    unsafe { PostMessageW(Some(hwnd), WM_APP_OPEN_SETTINGS, WPARAM(0), LPARAM(0))? };
    Ok(())
}

fn find(class: PCWSTR) -> Result<HWND, IpcError> {
    unsafe { FindWindowW(class, PCWSTR::null()) }.map_err(|_| IpcError::NotRunning)
}

fn post_to(class: PCWSTR, message: u32) -> Result<(), IpcError> {
    let hwnd = find(class)?;
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0))? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    #[test]
    fn post_reload_without_main_window_is_not_running() {
        assert!(matches!(post_reload_to(w!("airquake.test.no-such-class")), Err(IpcError::NotRunning)));
    }

    #[test]
    fn open_settings_without_main_window_is_not_running() {
        assert!(matches!(post_open_settings_to(w!("airquake.test.no-such-class")), Err(IpcError::NotRunning)));
    }
}
