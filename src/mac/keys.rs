// Hotkeys are stored with Windows virtual-key codes, so a config reads the same on both systems.
// This maps them to macOS key codes (kVK_*), which name physical keys on an ANSI layout.
const KEYS: &[(u16, u16)] = &[
    (0x41, 0x00), // A
    (0x53, 0x01), // S
    (0x44, 0x02), // D
    (0x46, 0x03), // F
    (0x48, 0x04), // H
    (0x47, 0x05), // G
    (0x5A, 0x06), // Z
    (0x58, 0x07), // X
    (0x43, 0x08), // C
    (0x56, 0x09), // V
    (0xE2, 0x0A), // IntlBackslash (ISO section key)
    (0x42, 0x0B), // B
    (0x51, 0x0C), // Q
    (0x57, 0x0D), // W
    (0x45, 0x0E), // E
    (0x52, 0x0F), // R
    (0x59, 0x10), // Y
    (0x54, 0x11), // T
    (0x31, 0x12), // 1
    (0x32, 0x13), // 2
    (0x33, 0x14), // 3
    (0x34, 0x15), // 4
    (0x36, 0x16), // 6
    (0x35, 0x17), // 5
    (0xBB, 0x18), // Equals
    (0x39, 0x19), // 9
    (0x37, 0x1A), // 7
    (0xBD, 0x1B), // Minus
    (0x38, 0x1C), // 8
    (0x30, 0x1D), // 0
    (0xDD, 0x1E), // RightBracket
    (0x4F, 0x1F), // O
    (0x55, 0x20), // U
    (0xDB, 0x21), // LeftBracket
    (0x49, 0x22), // I
    (0x50, 0x23), // P
    (0x0D, 0x24), // Enter
    (0x4C, 0x25), // L
    (0x4A, 0x26), // J
    (0xDE, 0x27), // Quote
    (0x4B, 0x28), // K
    (0xBA, 0x29), // Semicolon
    (0xDC, 0x2A), // Backslash
    (0xBC, 0x2B), // Comma
    (0xBF, 0x2C), // Slash
    (0x4E, 0x2D), // N
    (0x4D, 0x2E), // M
    (0xBE, 0x2F), // Period
    (0x09, 0x30), // Tab
    (0x20, 0x31), // Space
    (0xC0, 0x32), // Backquote
    (0x08, 0x33), // Backspace
    (0x1B, 0x35), // Escape
    (0x5C, 0x36), // right Command
    (0x5B, 0x37), // left Command
    (0xA0, 0x38), // left Shift
    (0x14, 0x39), // CapsLock
    (0xA4, 0x3A), // left Option
    (0xA2, 0x3B), // left Control
    (0xA1, 0x3C), // right Shift
    (0xA5, 0x3D), // right Option
    (0xA3, 0x3E), // right Control
    (0x80, 0x40), // F17
    (0x6E, 0x41), // NumpadDecimal
    (0x6A, 0x43), // NumpadMultiply
    (0x6B, 0x45), // NumpadAdd
    (0x0C, 0x47), // Clear
    (0xAF, 0x48), // VolumeUp
    (0xAE, 0x49), // VolumeDown
    (0xAD, 0x4A), // VolumeMute
    (0x6F, 0x4B), // NumpadDivide
    (0x6D, 0x4E), // NumpadSubtract
    (0x81, 0x4F), // F18
    (0x82, 0x50), // F19
    (0x60, 0x52), // Numpad0
    (0x61, 0x53), // Numpad1
    (0x62, 0x54), // Numpad2
    (0x63, 0x55), // Numpad3
    (0x64, 0x56), // Numpad4
    (0x65, 0x57), // Numpad5
    (0x66, 0x58), // Numpad6
    (0x67, 0x59), // Numpad7
    (0x83, 0x5A), // F20
    (0x68, 0x5B), // Numpad8
    (0x69, 0x5C), // Numpad9
    (0x74, 0x60), // F5
    (0x75, 0x61), // F6
    (0x76, 0x62), // F7
    (0x72, 0x63), // F3
    (0x77, 0x64), // F8
    (0x78, 0x65), // F9
    (0x7A, 0x67), // F11
    (0x7C, 0x69), // F13
    (0x7F, 0x6A), // F16
    (0x7D, 0x6B), // F14
    (0x79, 0x6D), // F10
    (0x7B, 0x6F), // F12
    (0x7E, 0x71), // F15
    (0x2D, 0x72), // Insert, labelled Help on Mac keyboards
    (0x24, 0x73), // Home
    (0x21, 0x74), // PageUp
    (0x2E, 0x75), // Delete (forward delete)
    (0x73, 0x76), // F4
    (0x23, 0x77), // End
    (0x71, 0x78), // F2
    (0x22, 0x79), // PageDown
    (0x70, 0x7A), // F1
    (0x25, 0x7B), // Left
    (0x27, 0x7C), // Right
    (0x28, 0x7D), // Down
    (0x26, 0x7E), // Up
];

/// The keypad Enter key, which reads as the main Enter key.
const KEYPAD_ENTER: u16 = 0x4C;

pub fn mac_code(vk: u16) -> Option<u16> {
    KEYS.iter().find(|(v, _)| *v == vk).map(|(_, code)| *code)
}

pub fn vk_of(code: u16) -> Option<u16> {
    if code == KEYPAD_ENTER {
        return Some(0x0D);
    }
    KEYS.iter().find(|(_, c)| *c == code).map(|(vk, _)| *vk)
}

pub fn all_codes() -> impl Iterator<Item = u16> {
    KEYS.iter().map(|(_, code)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::key_from_name;

    #[test]
    fn codes_and_vks_are_unique() {
        for (i, (vk, code)) in KEYS.iter().enumerate() {
            assert!(KEYS[i + 1..].iter().all(|(v, c)| v != vk && c != code), "{vk:#x} {code:#x}");
        }
    }

    #[test]
    fn common_hotkey_keys_map() {
        assert_eq!(key_from_name("Backquote").and_then(mac_code), Some(0x32));
        assert_eq!(key_from_name("A").and_then(mac_code), Some(0x00));
        assert_eq!(key_from_name("F12").and_then(mac_code), Some(0x6F));
        assert_eq!(key_from_name("Space").and_then(mac_code), Some(0x31));
    }

    #[test]
    fn round_trip() {
        for (vk, code) in KEYS {
            assert_eq!(vk_of(*code), Some(*vk));
            assert_eq!(mac_code(*vk), Some(*code));
        }
        assert_eq!(vk_of(KEYPAD_ENTER), Some(0x0D));
    }
}
