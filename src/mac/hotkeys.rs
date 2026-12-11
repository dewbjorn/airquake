use std::ffi::c_void;
use std::sync::OnceLock;

use thiserror::Error;

use crate::hotkey::{key_name, Hotkey};
use crate::mac::ffi::*;
use crate::mac::keys;

const SIGNATURE: u32 = u32::from_be_bytes(*b"AirQ");

#[derive(Debug, Error)]
pub enum HotkeyError {
    #[error("{0} has no key on a Mac keyboard")]
    NoMacKey(String),
    #[error("another program already uses it")]
    Taken,
    #[error("macOS error {0}")]
    Status(OSStatus),
}

static ON_PRESS: OnceLock<fn(u32)> = OnceLock::new();

unsafe extern "C" fn on_hotkey(_call: EventHandlerCallRef, event: EventRef, _user: *mut c_void) -> OSStatus {
    let mut id = EventHotKeyID::default();
    let status = unsafe {
        GetEventParameter(
            event,
            kEventParamDirectObject,
            typeEventHotKeyID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyID>(),
            std::ptr::null_mut(),
            &mut id as *mut EventHotKeyID as *mut c_void,
        )
    };
    if status != 0 || id.signature != SIGNATURE {
        return status;
    }
    if let Some(callback) = ON_PRESS.get() {
        callback(id.id);
    }
    0
}

/// Routes every hotkey press to `callback` with the id it was registered with. Presses arrive
/// on the main thread while the application runs.
pub fn install_handler(callback: fn(u32)) -> Result<(), HotkeyError> {
    if ON_PRESS.set(callback).is_err() {
        panic!("the hotkey handler is installed once");
    }
    let spec = EventTypeSpec { event_class: kEventClassKeyboard, event_kind: kEventHotKeyPressed };
    let status = unsafe {
        InstallEventHandler(GetApplicationEventTarget(), on_hotkey, 1, &spec, std::ptr::null_mut(), std::ptr::null_mut())
    };
    if status != 0 {
        return Err(HotkeyError::Status(status));
    }
    Ok(())
}

pub fn carbon_modifiers(hotkey: Hotkey) -> u32 {
    let mut m = 0;
    if hotkey.mods.ctrl {
        m |= controlKey;
    }
    if hotkey.mods.alt {
        m |= optionKey;
    }
    if hotkey.mods.shift {
        m |= shiftKey;
    }
    if hotkey.mods.win {
        m |= cmdKey;
    }
    m
}

pub struct Registration(EventHotKeyRef);

pub fn register(id: u32, hotkey: Hotkey) -> Result<Registration, HotkeyError> {
    let name = || key_name(hotkey.vk).unwrap_or_else(|| format!("VK_{:02X}", hotkey.vk));
    let code = keys::mac_code(hotkey.vk).ok_or_else(|| HotkeyError::NoMacKey(name()))?;
    let mut out: EventHotKeyRef = std::ptr::null();
    let status = unsafe {
        RegisterEventHotKey(
            u32::from(code),
            carbon_modifiers(hotkey),
            EventHotKeyID { signature: SIGNATURE, id },
            GetApplicationEventTarget(),
            kEventHotKeyExclusive,
            &mut out,
        )
    };
    match status {
        0 => Ok(Registration(out)),
        eventHotKeyExistsErr => Err(HotkeyError::Taken),
        other => Err(HotkeyError::Status(other)),
    }
}

pub fn unregister(registration: Registration) -> Result<(), HotkeyError> {
    match unsafe { UnregisterEventHotKey(registration.0) } {
        0 => Ok(()),
        other => Err(HotkeyError::Status(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_map_to_carbon_flags() {
        let hk = Hotkey::parse("Ctrl+Alt+Shift+Cmd+A").unwrap();
        assert_eq!(carbon_modifiers(hk), controlKey | optionKey | shiftKey | cmdKey);
        assert_eq!(carbon_modifiers(Hotkey::parse("Cmd+A").unwrap()), cmdKey);
    }

    #[test]
    fn registering_a_taken_hotkey_fails() {
        let hk = Hotkey::parse("Ctrl+Alt+Shift+F19").unwrap();
        let first = register(0xBFF0, hk).unwrap();
        let second = register(0xBFF1, hk);
        unregister(first).unwrap();
        assert!(matches!(second, Err(HotkeyError::Taken)), "{:?}", second.err());
    }

    #[test]
    fn keys_without_a_mac_key_are_refused() {
        let hk = Hotkey::parse("Ctrl+PrintScreen").unwrap();
        assert!(matches!(register(0xBFF2, hk), Err(HotkeyError::NoMacKey(_))));
    }
}
