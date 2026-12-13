//! Hotkeys keep their Windows virtual-key codes in the config, so one config file means the
//! same keys on both systems. These tables turn them into what macOS uses.

use eframe::egui::Key;
use global_hotkey::hotkey::{Code, HotKey, Modifiers as HkMods};

use crate::hotkey::Hotkey;

const LETTERS: [Code; 26] = [
    Code::KeyA, Code::KeyB, Code::KeyC, Code::KeyD, Code::KeyE, Code::KeyF, Code::KeyG, Code::KeyH, Code::KeyI,
    Code::KeyJ, Code::KeyK, Code::KeyL, Code::KeyM, Code::KeyN, Code::KeyO, Code::KeyP, Code::KeyQ, Code::KeyR,
    Code::KeyS, Code::KeyT, Code::KeyU, Code::KeyV, Code::KeyW, Code::KeyX, Code::KeyY, Code::KeyZ,
];
const DIGITS: [Code; 10] = [
    Code::Digit0, Code::Digit1, Code::Digit2, Code::Digit3, Code::Digit4,
    Code::Digit5, Code::Digit6, Code::Digit7, Code::Digit8, Code::Digit9,
];
const NUMPAD: [Code; 10] = [
    Code::Numpad0, Code::Numpad1, Code::Numpad2, Code::Numpad3, Code::Numpad4,
    Code::Numpad5, Code::Numpad6, Code::Numpad7, Code::Numpad8, Code::Numpad9,
];
// macOS has hotkey codes for F1 to F20 only
const FUNCTION: [Code; 20] = [
    Code::F1, Code::F2, Code::F3, Code::F4, Code::F5, Code::F6, Code::F7, Code::F8, Code::F9, Code::F10,
    Code::F11, Code::F12, Code::F13, Code::F14, Code::F15, Code::F16, Code::F17, Code::F18, Code::F19, Code::F20,
];

const OTHER: &[(u16, Code)] = &[
    (0xC0, Code::Backquote),
    (0x20, Code::Space),
    (0x09, Code::Tab),
    (0x0D, Code::Enter),
    (0x1B, Code::Escape),
    (0xBD, Code::Minus),
    (0xBB, Code::Equal),
    (0xBC, Code::Comma),
    (0xBE, Code::Period),
    (0xBF, Code::Slash),
    (0xBA, Code::Semicolon),
    (0xDE, Code::Quote),
    (0xDB, Code::BracketLeft),
    (0xDD, Code::BracketRight),
    (0xDC, Code::Backslash),
    (0x2D, Code::Insert),
    (0x2E, Code::Delete),
    (0x24, Code::Home),
    (0x23, Code::End),
    (0x21, Code::PageUp),
    (0x22, Code::PageDown),
    (0x26, Code::ArrowUp),
    (0x28, Code::ArrowDown),
    (0x25, Code::ArrowLeft),
    (0x27, Code::ArrowRight),
    (0x08, Code::Backspace),
    (0x14, Code::CapsLock),
    (0x2C, Code::PrintScreen),
    (0x6A, Code::NumpadMultiply),
    (0x6B, Code::NumpadAdd),
    (0x6D, Code::NumpadSubtract),
    (0x6E, Code::NumpadDecimal),
    (0x6F, Code::NumpadDivide),
    (0x90, Code::NumLock),
    (0xAD, Code::AudioVolumeMute),
    (0xAE, Code::AudioVolumeDown),
    (0xAF, Code::AudioVolumeUp),
    (0xE2, Code::IntlBackslash),
];

pub fn code(vk: u16) -> Option<Code> {
    match vk {
        0x41..=0x5A => Some(LETTERS[usize::from(vk - 0x41)]),
        0x30..=0x39 => Some(DIGITS[usize::from(vk - 0x30)]),
        0x60..=0x69 => Some(NUMPAD[usize::from(vk - 0x60)]),
        0x70..=0x83 => Some(FUNCTION[usize::from(vk - 0x70)]),
        _ => OTHER.iter().find(|(v, _)| *v == vk).map(|(_, c)| *c),
    }
}

/// The hotkey as macOS registers it, or None when its key has no macOS hotkey code.
pub fn hotkey(hotkey: Hotkey) -> Option<HotKey> {
    let mut mods = HkMods::empty();
    mods.set(HkMods::CONTROL, hotkey.mods.ctrl);
    mods.set(HkMods::ALT, hotkey.mods.alt);
    mods.set(HkMods::SHIFT, hotkey.mods.shift);
    mods.set(HkMods::META, hotkey.mods.win);
    code(hotkey.vk).map(|c| HotKey::new(Some(mods), c))
}

const EGUI_OTHER: &[(Key, u16)] = &[
    (Key::Backtick, 0xC0),
    (Key::Space, 0x20),
    (Key::Tab, 0x09),
    (Key::Enter, 0x0D),
    (Key::Escape, 0x1B),
    (Key::Minus, 0xBD),
    (Key::Equals, 0xBB),
    (Key::Comma, 0xBC),
    (Key::Period, 0xBE),
    (Key::Slash, 0xBF),
    (Key::Semicolon, 0xBA),
    (Key::Quote, 0xDE),
    (Key::OpenBracket, 0xDB),
    (Key::CloseBracket, 0xDD),
    (Key::Backslash, 0xDC),
    (Key::Insert, 0x2D),
    (Key::Delete, 0x2E),
    (Key::Home, 0x24),
    (Key::End, 0x23),
    (Key::PageUp, 0x21),
    (Key::PageDown, 0x22),
    (Key::ArrowUp, 0x26),
    (Key::ArrowDown, 0x28),
    (Key::ArrowLeft, 0x25),
    (Key::ArrowRight, 0x27),
    (Key::Backspace, 0x08),
    (Key::IntlBackslash, 0xE2),
];

/// The virtual-key code of a key the settings window saw, by its place on the keyboard.
pub fn vk_of_egui(key: Key) -> Option<u16> {
    let letters = [
        Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M,
        Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
    ];
    let digits = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    let function = [
        Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10,
        Key::F11, Key::F12, Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20,
    ];
    if let Some(i) = letters.iter().position(|k| *k == key) {
        return Some(0x41 + i as u16);
    }
    if let Some(i) = digits.iter().position(|k| *k == key) {
        return Some(0x30 + i as u16);
    }
    if let Some(i) = function.iter().position(|k| *k == key) {
        return Some(0x70 + i as u16);
    }
    EGUI_OTHER.iter().find(|(k, _)| *k == key).map(|(_, vk)| *vk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::key_name;

    #[test]
    fn every_key_the_recorder_sees_can_be_registered() {
        for key in Key::ALL {
            if let Some(vk) = vk_of_egui(*key) {
                assert!(code(vk).is_some(), "{key:?} -> {vk:#x}");
            }
        }
    }

    #[test]
    fn letters_digits_and_function_keys_map_in_order() {
        assert_eq!(code(0x41), Some(Code::KeyA));
        assert_eq!(code(0x5A), Some(Code::KeyZ));
        assert_eq!(code(0x39), Some(Code::Digit9));
        assert_eq!(code(0x83), Some(Code::F20));
        assert_eq!(code(0x84), None);
        assert_eq!(vk_of_egui(Key::F12), Some(0x7B));
        assert_eq!(vk_of_egui(Key::Backtick).and_then(key_name).as_deref(), Some("Backquote"));
    }

    #[test]
    fn hotkey_carries_command_as_super() {
        let hk = Hotkey::parse("Cmd+Shift+Backquote").unwrap();
        assert_eq!(hotkey(hk), Some(HotKey::new(Some(HkMods::META | HkMods::SHIFT), Code::Backquote)));
    }
}
