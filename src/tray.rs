use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFY_ICON_INFOTIP_FLAGS, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics, LoadImageW,
    PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON, HMENU, IMAGE_ICON, LR_DEFAULTCOLOR,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::ipc;
use crate::update::Version;
use crate::win::{copy_wide, wide};

const ICON_ID: u32 = 1;
// matches the id in assets/airquake.rc
const APP_ICON_RESOURCE: u16 = 1;

fn load_app_icon() -> windows::core::Result<HICON> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let image = LoadImageW(
            Some(module.into()),
            PCWSTR(APP_ICON_RESOURCE as usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )?;
        Ok(HICON(image.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    Settings,
    ShowAll,
    Reload,
    Update,
    Exit,
}

impl MenuCommand {
    fn id(self) -> usize {
        match self {
            MenuCommand::Settings => 1,
            MenuCommand::ShowAll => 2,
            MenuCommand::Reload => 3,
            MenuCommand::Exit => 4,
            MenuCommand::Update => 5,
        }
    }

    fn from_id(id: usize) -> Option<MenuCommand> {
        match id {
            1 => Some(MenuCommand::Settings),
            2 => Some(MenuCommand::ShowAll),
            3 => Some(MenuCommand::Reload),
            4 => Some(MenuCommand::Exit),
            5 => Some(MenuCommand::Update),
            _ => None,
        }
    }
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn add(hwnd: HWND) -> windows::core::Result<Tray> {
        let tray = Tray { hwnd, icon: load_app_icon()? };
        tray.readd()?;
        Ok(tray)
    }

    pub fn readd(&self) -> windows::core::Result<()> {
        self.toaster().readd()
    }

    fn data(&self) -> NOTIFYICONDATAW {
        self.toaster().data()
    }

    /// The icon stays valid until the Tray is dropped, so the Toaster must not outlive it.
    pub fn toaster(&self) -> Toaster {
        Toaster { hwnd: self.hwnd.0 as isize, icon: self.icon.0 as isize }
    }

    /// `update` is the downloaded version a restart would start, if there is one.
    pub fn show_menu(&self, update: Option<Version>) -> windows::core::Result<Option<MenuCommand>> {
        unsafe {
            let menu = CreatePopupMenu()?;
            let result = self.track_menu(menu, update);
            let destroy_result = DestroyMenu(menu);
            result.and_then(|picked| destroy_result.map(|()| picked))
        }
    }

    unsafe fn track_menu(&self, menu: HMENU, update: Option<Version>) -> windows::core::Result<Option<MenuCommand>> {
        unsafe {
            fill_menu(menu, update)?;
            let mut point = POINT::default();
            GetCursorPos(&mut point)?;
            // required so the menu closes when the user clicks elsewhere
            let _ = SetForegroundWindow(self.hwnd);
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                point.x,
                point.y,
                None,
                self.hwnd,
                None,
            );
            PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0))?;
            Ok(MenuCommand::from_id(picked.0 as usize))
        }
    }
}

fn fill_menu(menu: HMENU, update: Option<Version>) -> windows::core::Result<()> {
    unsafe {
        let title = wide(&format!("Airquake {}", Version::current()));
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(title.as_ptr()))?;
        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
        AppendMenuW(menu, MF_STRING, MenuCommand::Settings.id(), w!("Settings"))?;
        AppendMenuW(menu, MF_STRING, MenuCommand::ShowAll.id(), w!("Show all"))?;
        AppendMenuW(menu, MF_STRING, MenuCommand::Reload.id(), w!("Reload config"))?;
        AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
        if let Some(version) = update {
            let label = wide(&format!("Restart to update to {version}"));
            AppendMenuW(menu, MF_STRING, MenuCommand::Update.id(), PCWSTR(label.as_ptr()))?;
        }
        AppendMenuW(menu, MF_STRING, MenuCommand::Exit.id(), w!("Exit"))
    }
}

/// Shows tray notifications from another thread: window and icon handles are plain numbers,
/// usable from any thread, but HWND and HICON are not Send.
#[derive(Debug, Clone, Copy)]
pub struct Toaster {
    hwnd: isize,
    icon: isize,
}

impl Toaster {
    pub fn readd(self) -> windows::core::Result<()> {
        notify(NIM_ADD, &self.data())
    }

    pub fn error(self, title: &str, text: &str) -> windows::core::Result<()> {
        self.balloon(NIIF_ERROR, title, text)
    }

    pub fn info(self, title: &str, text: &str) -> windows::core::Result<()> {
        self.balloon(NIIF_INFO, title, text)
    }

    fn balloon(self, icon: NOTIFY_ICON_INFOTIP_FLAGS, title: &str, text: &str) -> windows::core::Result<()> {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = icon;
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, text);
        notify(NIM_MODIFY, &data)
    }

    fn data(self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(self.hwnd as _),
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ipc::WM_APP_TRAY,
            hIcon: HICON(self.icon as _),
            ..Default::default()
        };
        copy_wide(&mut data.szTip, "Airquake");
        data
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = notify(NIM_DELETE, &self.data());
        unsafe {
            let _ = DestroyIcon(self.icon);
        }
    }
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> windows::core::Result<()> {
    if unsafe { Shell_NotifyIconW(message, data) }.as_bool() {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuState, GetMenuStringW, MF_BYPOSITION};

    fn menu_labels(update: Option<Version>) -> Vec<String> {
        unsafe {
            let menu = CreatePopupMenu().unwrap();
            fill_menu(menu, update).unwrap();
            assert_ne!(GetMenuState(menu, 0, MF_BYPOSITION) & MF_GRAYED.0, 0);
            let labels = (0..GetMenuItemCount(Some(menu)))
                .map(|i| {
                    let mut text = [0u16; 64];
                    let len = GetMenuStringW(menu, i as u32, Some(&mut text), MF_BYPOSITION);
                    String::from_utf16_lossy(&text[..len as usize])
                })
                .collect();
            DestroyMenu(menu).unwrap();
            labels
        }
    }

    #[test]
    fn the_menu_starts_with_the_running_version() {
        let title = concat!("Airquake ", env!("CARGO_PKG_VERSION"));
        assert_eq!(menu_labels(None), [title, "", "Settings", "Show all", "Reload config", "", "Exit"]);
        let update = Some("9.9.9".parse().unwrap());
        assert_eq!(menu_labels(update), [title, "", "Settings", "Show all", "Reload config", "", "Restart to update to 9.9.9", "Exit"]);
    }

    #[test]
    fn app_icon_is_embedded_in_the_exe() {
        let icon = load_app_icon().unwrap();
        unsafe { DestroyIcon(icon).unwrap() };
    }

    #[test]
    fn menu_ids_round_trip() {
        for cmd in [MenuCommand::Settings, MenuCommand::ShowAll, MenuCommand::Reload, MenuCommand::Update, MenuCommand::Exit] {
            assert_eq!(MenuCommand::from_id(cmd.id()), Some(cmd));
        }
        assert_eq!(MenuCommand::from_id(0), None);
    }
}
