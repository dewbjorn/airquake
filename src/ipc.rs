use thiserror::Error;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};

pub const MAIN_CLASS: PCWSTR = w!("airquake.main");
pub const WM_APP_RELOAD: u32 = WM_APP + 1;
pub const WM_APP_FOREGROUND: u32 = WM_APP + 2;
pub const WM_APP_TRAY: u32 = WM_APP + 3;
pub const WM_APP_TASKBAR_CREATED: u32 = WM_APP + 4;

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
    let hwnd = unsafe { FindWindowW(class, PCWSTR::null()) }.map_err(|_| IpcError::NotRunning)?;
    unsafe { PostMessageW(Some(hwnd), WM_APP_RELOAD, WPARAM(0), LPARAM(0))? };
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
}
