use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, HMENU, IDI_APPLICATION, MF_SEPARATOR, MF_STRING,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::ipc;
use crate::win::copy_wide;

const ICON_ID: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    Settings,
    ShowAll,
    Reload,
    Exit,
}

impl MenuCommand {
    fn id(self) -> usize {
        match self {
            MenuCommand::Settings => 1,
            MenuCommand::ShowAll => 2,
            MenuCommand::Reload => 3,
            MenuCommand::Exit => 4,
        }
    }

    fn from_id(id: usize) -> Option<MenuCommand> {
        match id {
            1 => Some(MenuCommand::Settings),
            2 => Some(MenuCommand::ShowAll),
            3 => Some(MenuCommand::Reload),
            4 => Some(MenuCommand::Exit),
            _ => None,
        }
    }
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    pub fn add(hwnd: HWND) -> windows::core::Result<Tray> {
        let tray = Tray { hwnd };
        tray.readd()?;
        Ok(tray)
    }

    pub fn readd(&self) -> windows::core::Result<()> {
        notify(NIM_ADD, &self.data()?)
    }

    fn data(&self) -> windows::core::Result<NOTIFYICONDATAW> {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ipc::WM_APP_TRAY,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION)? },
            ..Default::default()
        };
        copy_wide(&mut data.szTip, "airquake");
        Ok(data)
    }

    pub fn error(&self, title: &str, text: &str) -> windows::core::Result<()> {
        let mut data = self.data()?;
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_ERROR;
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, text);
        notify(NIM_MODIFY, &data)
    }

    pub fn show_menu(&self) -> windows::core::Result<Option<MenuCommand>> {
        unsafe {
            let menu = CreatePopupMenu()?;
            let result = self.track_menu(menu);
            let destroy_result = DestroyMenu(menu);
            result.and_then(|picked| destroy_result.map(|()| picked))
        }
    }

    unsafe fn track_menu(&self, menu: HMENU) -> windows::core::Result<Option<MenuCommand>> {
        unsafe {
            AppendMenuW(menu, MF_STRING, MenuCommand::Settings.id(), w!("Settings"))?;
            AppendMenuW(menu, MF_STRING, MenuCommand::ShowAll.id(), w!("Show all"))?;
            AppendMenuW(menu, MF_STRING, MenuCommand::Reload.id(), w!("Reload config"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu, MF_STRING, MenuCommand::Exit.id(), w!("Exit"))?;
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

impl Drop for Tray {
    fn drop(&mut self) {
        if let Ok(data) = self.data() {
            let _ = notify(NIM_DELETE, &data);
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

    #[test]
    fn menu_ids_round_trip() {
        for cmd in [MenuCommand::Settings, MenuCommand::ShowAll, MenuCommand::Reload, MenuCommand::Exit] {
            assert_eq!(MenuCommand::from_id(cmd.id()), Some(cmd));
        }
        assert_eq!(MenuCommand::from_id(0), None);
    }
}
