use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, E_UNEXPECTED, HANDLE, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_TRANSITIONS_FORCEDISABLED,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MONITORINFOF_PRIMARY,
    EnumWindows, GetClassNameW, GetCursorPos, GetShellWindow, GetWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, MessageBoxW, GW_OWNER, MB_ICONERROR, MB_OK,
};

use crate::geometry::{Insets, Rect, Screen};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn copy_wide(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    let mut len = 0;
    for (slot, unit) in dst.iter_mut().zip(s.encode_utf16().take(max)) {
        *slot = unit;
        len += 1;
    }
    dst[len] = 0;
}

pub fn error_box(title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

/// For errors while Airquake keeps running: a message box blocks its thread until it is closed,
/// and it can open behind other windows where nobody sees it.
pub fn error_box_detached(title: String, text: String) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || error_box(&title, &text))
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn process_image_path(pid: u32) -> windows::core::Result<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        CloseHandle(process)?;
        result?;
        Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

pub fn process_elevated(pid: u32) -> windows::core::Result<bool> {
    let result = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).and_then(|process| {
            let elevated = token_elevated(process);
            CloseHandle(process)?;
            elevated
        })
    };
    // a non-elevated caller is denied access to an elevated process's token
    match result {
        Err(e) if e.code() == E_ACCESSDENIED => Ok(true),
        other => other,
    }
}

unsafe fn token_elevated(process: HANDLE) -> windows::core::Result<bool> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    let result = GetTokenInformation(
        token,
        TokenElevation,
        Some(&mut elevation as *mut _ as *mut c_void),
        std::mem::size_of::<TOKEN_ELEVATION>() as u32,
        &mut len,
    );
    CloseHandle(token)?;
    result?;
    Ok(elevation.TokenIsElevated != 0)
}

pub fn top_level_windows() -> windows::core::Result<Vec<HWND>> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<HWND>);
        list.push(hwnd);
        TRUE
    }
    let mut list: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize))? };
    Ok(list)
}

pub fn window_title(hwnd: HWND) -> String {
    let mut text = vec![0u16; unsafe { GetWindowTextLengthW(hwnd) } as usize + 1];
    let len = unsafe { GetWindowTextW(hwnd, &mut text) } as usize;
    String::from_utf16_lossy(&text[..len])
}

pub fn is_candidate(hwnd: HWND) -> bool {
    unsafe {
        let unowned = GetWindow(hwnd, GW_OWNER).map_or(true, |owner| owner.is_invalid());
        IsWindowVisible(hwnd).as_bool() && unowned && GetWindowTextLengthW(hwnd) > 0 && !is_cloaked(hwnd)
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    result.is_ok() && cloaked != 0
}

pub fn window_rect(hwnd: HWND) -> windows::core::Result<Rect> {
    let mut outer = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut outer)? };
    Ok(to_rect(outer))
}

/// The window as the user sees it, without the invisible resize borders.
pub fn visible_rect(hwnd: HWND) -> windows::core::Result<Rect> {
    let mut frame = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )?;
    }
    Ok(to_rect(frame))
}

pub fn frame_insets(hwnd: HWND) -> windows::core::Result<Insets> {
    let mut outer = RECT::default();
    let mut frame = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut outer)?;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )?;
    }
    Ok(Insets {
        left: frame.left - outer.left,
        top: frame.top - outer.top,
        right: outer.right - frame.right,
        bottom: outer.bottom - frame.bottom,
    })
}

// the hide fade of a captioned window plays after the slide and flickers at the top edge
pub fn set_transitions(hwnd: HWND, enabled: bool) -> windows::core::Result<()> {
    let disabled = BOOL::from(!enabled);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        )
    }
}

fn display_number(device: &str) -> Option<u32> {
    device.strip_prefix(r"\\.\DISPLAY")?.parse().ok()
}

fn to_rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, width: r.right - r.left, height: r.bottom - r.top }
}

fn screen_of(monitor: HMONITOR) -> windows::core::Result<Screen> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).ok()? };
    let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
    let device = String::from_utf16_lossy(&info.szDevice[..len]);
    let number = display_number(&device)
        .ok_or_else(|| windows::core::Error::new(E_UNEXPECTED, format!("unexpected monitor name {device}")))?;
    Ok(Screen {
        number,
        monitor: to_rect(info.monitorInfo.rcMonitor),
        work: to_rect(info.monitorInfo.rcWork),
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

pub fn screens() -> windows::core::Result<Vec<Screen>> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        unsafe { (*(found.0 as *mut Vec<HMONITOR>)).push(monitor) };
        TRUE
    }
    let mut found: Vec<HMONITOR> = Vec::new();
    unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut found as *mut _ as isize)).ok()? };
    let mut screens = found.into_iter().map(screen_of).collect::<windows::core::Result<Vec<_>>>()?;
    screens.sort_by_key(|s| s.number);
    Ok(screens)
}

pub fn cursor_pos() -> windows::core::Result<(i32, i32)> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point)? };
    Ok((point.x, point.y))
}

/// None while input is on the secure desktop (a UAC prompt, the lock screen): Windows denies
/// every process on the normal desktop the cursor then, and gives it back once the prompt closes.
pub fn cursor_pos_if_readable() -> windows::core::Result<Option<(i32, i32)>> {
    unless_denied(cursor_pos())
}

fn unless_denied<T>(result: windows::core::Result<T>) -> windows::core::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == E_ACCESSDENIED => Ok(None),
        Err(e) => Err(e),
    }
}

/// A game, video or presentation filling its whole monitor. The desktop also fills it, but is not one.
pub fn is_fullscreen(hwnd: HWND) -> windows::core::Result<bool> {
    if hwnd.is_invalid() || hwnd == unsafe { GetShellWindow() } {
        return Ok(false);
    }
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    if class == "Progman" || class == "WorkerW" {
        return Ok(false);
    }
    Ok(window_rect(hwnd)? == screen_of_window(hwnd)?.monitor)
}

pub fn screen_of_window(hwnd: HWND) -> windows::core::Result<Screen> {
    screen_of(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
}

pub fn screen_at_cursor() -> windows::core::Result<Screen> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point)? };
    screen_of(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_number_from_device_name() {
        assert_eq!(display_number(r"\\.\DISPLAY1"), Some(1));
        assert_eq!(display_number(r"\\.\DISPLAY12"), Some(12));
        assert_eq!(display_number(r"\\.\DISPLAY"), None);
        assert_eq!(display_number("WinDisc"), None);
    }

    #[test]
    fn screens_include_the_one_under_the_cursor() {
        let all = screens().unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().any(|s| s.primary));
        assert!(all.contains(&screen_at_cursor().unwrap()));
    }

    #[test]
    fn denied_reads_as_unreadable() {
        assert_eq!(unless_denied::<i32>(Err(E_ACCESSDENIED.into())), Ok(None));
    }

    #[test]
    fn other_errors_stay_errors() {
        assert_eq!(unless_denied::<i32>(Err(E_UNEXPECTED.into())), Err(E_UNEXPECTED.into()));
    }

    #[test]
    fn values_pass_through() {
        assert_eq!(unless_denied(Ok(3)), Ok(Some(3)));
    }

    #[test]
    fn wide_adds_nul() {
        assert_eq!(wide("ab"), vec![97, 98, 0]);
    }

    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "abcdef");
        assert_eq!(buf, [97, 98, 99, 0]);
    }

    #[test]
    fn copy_wide_short_string() {
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "a");
        assert_eq!(&buf[..2], &[97, 0]);
    }

    #[test]
    fn own_image_path_matches_current_exe() {
        let image = process_image_path(std::process::id()).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(image.file_name(), exe.file_name());
    }

    #[test]
    fn elevation_check_works_on_own_process() {
        assert!(process_elevated(std::process::id()).is_ok());
    }

    #[test]
    fn desktop_has_top_level_windows() {
        assert!(!top_level_windows().unwrap().is_empty());
    }

    #[test]
    fn work_area_is_positive() {
        let work = screen_at_cursor().unwrap().work;
        assert!(work.width > 0 && work.height > 0);
    }
}
