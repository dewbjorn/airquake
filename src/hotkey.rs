use std::fmt;

use thiserror::Error;
use windows::Win32::Foundation::HWND;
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
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Modifiers {
    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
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
    #[error("hotkey needs at least one of Ctrl, Alt, Shift, Win")]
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
                "ctrl" => Some(&mut mods.ctrl),
                "alt" => Some(&mut mods.alt),
                "shift" => Some(&mut mods.shift),
                "win" => Some(&mut mods.win),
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
        let mods = [
            (self.mods.ctrl, "Ctrl"),
            (self.mods.alt, "Alt"),
            (self.mods.shift, "Shift"),
            (self.mods.win, "Win"),
        ];
        for (on, name) in mods {
            if on {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", key_name(self.vk).ok_or(fmt::Error)?)
    }
}

pub fn key_from_name(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    if let [c] = upper.as_bytes() {
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(u16::from(*c));
        }
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|d| d.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    NAMED_KEYS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, vk)| *vk)
}

fn key_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(vk as u8).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED_KEYS.iter().find(|(_, v)| *v == vk).map(|(n, _)| n.to_string()),
    }
}

pub fn register(hwnd: Option<HWND>, id: i32, hotkey: Hotkey) -> windows::core::Result<()> {
    unsafe { RegisterHotKey(hwnd, id, hotkey.win32_modifiers(), u32::from(hotkey.vk)) }
}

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
    fn parses_canonical() {
        let hk = Hotkey::parse("Ctrl+Alt+Backquote").unwrap();
        assert_eq!(hk.mods, Modifiers { ctrl: true, alt: true, shift: false, win: false });
        assert_eq!(hk.vk, 0xC0);
    }

    #[test]
    fn parse_ignores_case_spaces_and_order() {
        assert_eq!(Hotkey::parse(" alt + ctrl + a ").unwrap(), Hotkey::parse("Ctrl+Alt+A").unwrap());
    }

    #[test]
    fn formats_in_canonical_order() {
        assert_eq!(Hotkey::parse("shift+win+ctrl+alt+f12").unwrap().to_string(), "Ctrl+Alt+Shift+Win+F12");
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

    #[test]
    fn win32_modifiers_include_norepeat() {
        let hk = Hotkey::parse("Ctrl+Win+A").unwrap();
        assert_eq!(hk.win32_modifiers(), MOD_CONTROL | MOD_WIN | MOD_NOREPEAT);
    }

    #[test]
    fn registering_a_taken_hotkey_fails() {
        let hk = Hotkey::parse("Ctrl+Alt+Shift+F24").unwrap();
        register(None, 0xBFF0, hk).unwrap();
        let second = register(None, 0xBFF1, hk);
        unregister(None, 0xBFF0).unwrap();
        assert!(second.is_err());
    }
}
