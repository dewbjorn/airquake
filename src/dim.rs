use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PostMessageW, RegisterClassW, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_RBUTTONDOWN, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::geometry::Rect;
use crate::ipc;

// the main window, which hides the quake window when its dim layer is clicked
static TARGET: AtomicIsize = AtomicIsize::new(0);

const CLASS: PCWSTR = w!("airquake.dim");

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // a click on the backdrop must not pull focus away from the window the user came from
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let target = HWND(TARGET.load(Ordering::Relaxed) as *mut c_void);
            unsafe { PostMessageW(Some(target), ipc::WM_APP_DIM_CLICK, WPARAM(0), LPARAM(hwnd.0 as isize)) }
                .expect("post dim click to main window");
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn register(target: HWND) -> windows::core::Result<()> {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None)?.into(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }
    Ok(())
}

/// A black layer over a monitor, just under a quake window. It catches clicks, so clicking the
/// backdrop hides the window without clicking whatever is under it.
pub struct DimLayer {
    hwnd: HWND,
}

impl DimLayer {
    pub fn create() -> windows::core::Result<DimLayer> {
        unsafe {
            let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let instance = GetModuleHandleW(None)?;
            let hwnd = CreateWindowExW(ex, CLASS, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None)?;
            let layer = DimLayer { hwnd };
            layer.set_alpha(0)?;
            Ok(layer)
        }
    }

    pub fn cover(&self, monitor: Rect, above: HWND, topmost: bool) -> windows::core::Result<()> {
        let band = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            SetWindowPos(self.hwnd, Some(band), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)?;
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(self.hwnd, Some(above), monitor.left, monitor.top, monitor.width, monitor.height, flags)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_alpha(&self, alpha: u8) -> windows::core::Result<()> {
        unsafe { SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA) }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for DimLayer {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd) }.expect("destroy the dim layer");
    }
}
