use std::fmt;

use thiserror::Error;
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

const NAMED_KEYS: &[(&str, u16)] = &[
    ("Backquote", 0xC0),
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Escape", 0x1B),
    ("Minus", 0xBD),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Semicolon", 0xBA),
    ("Quote", 0xDE),
    ("LeftBracket", 0xDB),
    ("RightBracket", 0xDD),
    ("Backslash", 0xDC),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("Backspace", 0x08),
    ("Clear", 0x0C),
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("PrintScreen", 0x2C),
    ("Menu", 0x5D),
    ("NumpadMultiply", 0x6A),
    ("NumpadAdd", 0x6B),
    ("NumpadSeparator", 0x6C),
    ("NumpadSubtract", 0x6D),
    ("NumpadDecimal", 0x6E),
    ("NumpadDivide", 0x6F),
    ("NumLock", 0x90),
    ("ScrollLock", 0x91),
    ("VolumeMute", 0xAD),
    ("VolumeDown", 0xAE),
    ("VolumeUp", 0xAF),
    ("MediaNext", 0xB0),
    ("MediaPrevious", 0xB1),
    ("MediaStop", 0xB2),
    ("MediaPlayPause", 0xB3),
    ("IntlBackslash", 0xE2),
];

const SYMBOL_KEYS: &[(char, u16)] = &[
    ('`', 0xC0),
    ('-', 0xBD),
    ('=', 0xBB),
    (',', 0xBC),
    ('.', 0xBE),
    ('/', 0xBF),
    (';', 0xBA),
    ('\'', 0xDE),
    ('[', 0xDB),
    (']', 0xDD),
    ('\\', 0xDC),
];

// the names hotkeys are written with; on macOS Alt is Option and Win is Command
#[cfg(windows)]
const MOD_NAMES: [&str; 4] = ["Ctrl+", "Alt+", "Shift+", "Win+"];
#[cfg(target_os = "macos")]
const MOD_NAMES: [&str; 4] = ["Ctrl+", "Opt+", "Shift+", "Cmd+"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Modifiers {
    pub fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    /// The held modifiers as they start a hotkey, e.g. `Ctrl+Alt+`.
    pub fn prefix(self) -> String {
        [self.ctrl, self.alt, self.shift, self.win]
            .iter()
            .zip(MOD_NAMES)
            .filter(|(on, _)| **on)
            .map(|(_, name)| name)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub mods: Modifiers,
    pub vk: u16,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum HotkeyParseError {
    #[error("hotkey is empty")]
    Empty,
    #[error("unknown key '{0}'")]
    UnknownKey(String),
    #[error("'{0}' appears twice")]
    Repeated(String),
    #[error("hotkey needs a key after the modifiers")]
    MissingKey,
    #[error("hotkey has more than one key ('{0}' and '{1}')")]
    TwoKeys(String, String),
    #[cfg_attr(windows, error("hotkey needs at least one of Ctrl, Alt, Shift, Win"))]
    #[cfg_attr(target_os = "macos", error("hotkey needs at least one of Ctrl, Opt, Shift, Cmd"))]
    NoModifier,
}

impl Hotkey {
    pub fn parse(text: &str) -> Result<Hotkey, HotkeyParseError> {
        if text.trim().is_empty() {
            return Err(HotkeyParseError::Empty);
        }
        let mut mods = Modifiers::default();
        let mut key: Option<(String, u16)> = None;
        for part in text.split('+').map(str::trim) {
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Some(&mut mods.ctrl),
                "alt" | "opt" | "option" => Some(&mut mods.alt),
                "shift" => Some(&mut mods.shift),
                "win" | "cmd" | "command" => Some(&mut mods.win),
                _ => None,
            };
            if let Some(flag) = flag {
                if *flag {
                    return Err(HotkeyParseError::Repeated(part.to_string()));
                }
                *flag = true;
                continue;
            }
            let vk = key_from_name(part).ok_or_else(|| HotkeyParseError::UnknownKey(part.to_string()))?;
            if let Some((first, _)) = &key {
                return Err(HotkeyParseError::TwoKeys(first.clone(), part.to_string()));
            }
            key = Some((part.to_string(), vk));
        }
        let (_, vk) = key.ok_or(HotkeyParseError::MissingKey)?;
        if !mods.any() {
            return Err(HotkeyParseError::NoModifier);
        }
        Ok(Hotkey { mods, vk })
    }

    #[cfg(windows)]
    pub fn win32_modifiers(self) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        if self.mods.ctrl {
            m = m | MOD_CONTROL;
        }
        if self.mods.alt {
            m = m | MOD_ALT;
        }
        if self.mods.shift {
            m = m | MOD_SHIFT;
        }
        if self.mods.win {
            m = m | MOD_WIN;
        }
        m
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.mods.prefix(), key_name(self.vk).ok_or(fmt::Error)?)
    }
}

// mouse buttons and modifier keys have VK codes but cannot be the key of a hotkey
pub fn is_key_vk(vk: u16) -> bool {
    !matches!(vk, 0x00..=0x02 | 0x04..=0x06 | 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0xFF..)
}

pub fn key_from_name(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Some(u16::from(c.to_ascii_uppercase() as u8));
        }
        return SYMBOL_KEYS.iter().find(|(s, _)| *s == c).map(|(_, vk)| *vk);
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|d| d.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    if let Some(n) = upper.strip_prefix("NUMPAD").and_then(|d| d.parse::<u16>().ok()) {
        if n <= 9 {
            return Some(0x60 + n);
        }
    }
    if let Some(hex) = upper.strip_prefix("VK_") {
        return u16::from_str_radix(hex, 16).ok().filter(|vk| is_key_vk(*vk));
    }
    NAMED_KEYS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, vk)| *vk)
}

pub fn key_name(vk: u16) -> Option<String> {
    if !is_key_vk(vk) {
        return None;
    }
    let name = match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x60..=0x69 => format!("Numpad{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => match NAMED_KEYS.iter().find(|(_, v)| *v == vk) {
            Some((n, _)) => n.to_string(),
            None => format!("VK_{vk:02X}"),
        },
    };
    Some(name)
}

#[cfg(windows)]
pub fn register(hwnd: Option<HWND>, id: i32, hotkey: Hotkey) -> windows::core::Result<()> {
    unsafe { RegisterHotKey(hwnd, id, hotkey.win32_modifiers(), u32::from(hotkey.vk)) }
}

#[cfg(windows)]
pub fn unregister(hwnd: Option<HWND>, id: i32) -> windows::core::Result<()> {
    unsafe { UnregisterHotKey(hwnd, id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_key_names() -> Vec<String> {
        let mut names: Vec<String> = ('A'..='Z').chain('0'..='9').map(String::from).collect();
        names.extend((1..=24).map(|n| format!("F{n}")));
        names.extend(NAMED_KEYS.iter().map(|(name, _)| name.to_string()));
        names
    }

    #[test]
    fn symbol_characters_are_key_names() {
        let pairs = [
            ("`", 0xC0), ("-", 0xBD), ("=", 0xBB), (",", 0xBC), (".", 0xBE), ("/", 0xBF),
            (";", 0xBA), ("'", 0xDE), ("[", 0xDB), ("]", 0xDD), ("\\", 0xDC),
        ];
        for (text, vk) in pairs {
            assert_eq!(key_from_name(text), Some(vk), "{text}");
        }
        assert_eq!(Hotkey::parse("Ctrl+`").unwrap().to_string(), "Ctrl+Backquote");
    }

    #[test]
    fn extra_named_keys() {
        assert_eq!(key_from_name("Backspace"), Some(0x08));
        assert_eq!(key_from_name("Pause"), Some(0x13));
        assert_eq!(key_from_name("PrintScreen"), Some(0x2C));
        assert_eq!(key_from_name("Numpad0"), Some(0x60));
        assert_eq!(key_from_name("Numpad9"), Some(0x69));
        assert_eq!(key_from_name("NumpadAdd"), Some(0x6B));
        assert_eq!(key_from_name("MediaPlayPause"), Some(0xB3));
        assert_eq!(key_name(0x65).as_deref(), Some("Numpad5"));
    }

    #[test]
    fn unnamed_keys_use_vk_hex_fallback() {
        assert_eq!(key_name(0xE7).as_deref(), Some("VK_E7"));
        assert_eq!(key_from_name("VK_E7"), Some(0xE7));
        assert_eq!(key_from_name("vk_c0"), Some(0xC0));
        assert_eq!(key_from_name("VK_ZZ"), None);
    }

    #[test]
    fn modifiers_and_mouse_buttons_are_not_keys() {
        for vk in [0x01, 0x02, 0x04, 0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA5] {
            assert_eq!(key_name(vk), None, "{vk:#x}");
            assert_eq!(key_from_name(&format!("VK_{vk:02X}")), None, "{vk:#x}");
        }
    }

    #[test]
    fn every_keyboard_vk_has_a_name_that_round_trips() {
        for vk in 0x01..=0xFEu16 {
            if let Some(name) = key_name(vk) {
                assert_eq!(key_from_name(&name), Some(vk), "{name}");
            } else {
                assert!(!is_key_vk(vk), "{vk:#x} has no name");
            }
        }
    }

    #[test]
    fn parses_canonical() {
        let hk = Hotkey::parse("Ctrl+Alt+Backquote").unwrap();
        assert_eq!(hk.mods, Modifiers { ctrl: true, alt: true, shift: false, win: false });
        assert_eq!(hk.vk, 0xC0);
    }

    #[test]
    fn parse_ignores_case_spaces_and_order() {
        assert_eq!(Hotkey::parse(" alt + ctrl + a ").unwrap(), Hotkey::parse("Ctrl+Alt+A").unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn formats_in_canonical_order() {
        assert_eq!(Hotkey::parse("shift+win+ctrl+alt+f12").unwrap().to_string(), "Ctrl+Alt+Shift+Win+F12");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn formats_in_canonical_order_with_mac_names() {
        assert_eq!(Hotkey::parse("shift+cmd+ctrl+opt+f12").unwrap().to_string(), "Ctrl+Opt+Shift+Cmd+F12");
    }

    #[test]
    fn windows_and_mac_modifier_names_are_the_same_keys() {
        assert_eq!(Hotkey::parse("Ctrl+Alt+Win+A").unwrap(), Hotkey::parse("Control+Option+Command+A").unwrap());
    }

    #[test]
    fn every_key_round_trips() {
        for name in all_key_names() {
            let text = format!("Ctrl+{name}");
            assert_eq!(Hotkey::parse(&text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(Hotkey::parse("  "), Err(HotkeyParseError::Empty));
        assert_eq!(Hotkey::parse("A"), Err(HotkeyParseError::NoModifier));
        assert_eq!(Hotkey::parse("Ctrl+Alt"), Err(HotkeyParseError::MissingKey));
        assert_eq!(Hotkey::parse("Ctrl+Foo"), Err(HotkeyParseError::UnknownKey("Foo".into())));
        assert_eq!(Hotkey::parse("Ctrl+A+B"), Err(HotkeyParseError::TwoKeys("A".into(), "B".into())));
        assert_eq!(Hotkey::parse("Ctrl+ctrl+A"), Err(HotkeyParseError::Repeated("ctrl".into())));
    }

    #[cfg(windows)]
    #[test]
    fn win32_modifiers_include_norepeat() {
        let hk = Hotkey::parse("Ctrl+Win+A").unwrap();
        assert_eq!(hk.win32_modifiers(), MOD_CONTROL | MOD_WIN | MOD_NOREPEAT);
    }

    #[cfg(windows)]
    #[test]
    fn registering_a_taken_hotkey_fails() {
        let hk = Hotkey::parse("Ctrl+Alt+Shift+F24").unwrap();
        register(None, 0xBFF0, hk).unwrap();
        let second = register(None, 0xBFF1, hk);
        unregister(None, 0xBFF0).unwrap();
        assert!(second.is_err());
    }
}
