//! Key identities.
//!
//! Internally every key is identified by its Linux evdev key code
//! (see linux/input-event-codes.h). On Windows we translate to/from
//! PC/AT "set 1" scan codes, which is what the Interception driver uses.

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Key(pub u16);

/// (config name, linux code, windows scan code, windows E0 flag). Scan code 0 = none.
type Row = (&'static str, u16, u16, bool);

const fn plain(name: &'static str, code: u16) -> Row {
    // For the classic PC keys, linux code == set-1 scan code.
    (name, code, code, false)
}
const fn ext(name: &'static str, code: u16, sc: u16) -> Row {
    (name, code, sc, true)
}
const fn sc(name: &'static str, code: u16, sc: u16) -> Row {
    (name, code, sc, false)
}
const fn nowin(name: &'static str, code: u16) -> Row {
    (name, code, 0, false)
}

pub const MOUSE_LEFT: u16 = 0x110;
pub const MOUSE_RIGHT: u16 = 0x111;
pub const MOUSE_MIDDLE: u16 = 0x112;
pub const MOUSE_BACK: u16 = 0x113;
pub const MOUSE_FORWARD: u16 = 0x114;

pub static KEYS: &[Row] = &[
    plain("Esc", 1),
    plain("1", 2), plain("2", 3), plain("3", 4), plain("4", 5), plain("5", 6),
    plain("6", 7), plain("7", 8), plain("8", 9), plain("9", 10), plain("0", 11),
    plain("Minus", 12), plain("Equal", 13), plain("Backspace", 14), plain("Tab", 15),
    plain("Q", 16), plain("W", 17), plain("E", 18), plain("R", 19), plain("T", 20),
    plain("Y", 21), plain("U", 22), plain("I", 23), plain("O", 24), plain("P", 25),
    plain("LeftBracket", 26), plain("RightBracket", 27), plain("Enter", 28),
    plain("LeftCtrl", 29),
    plain("A", 30), plain("S", 31), plain("D", 32), plain("F", 33), plain("G", 34),
    plain("H", 35), plain("J", 36), plain("K", 37), plain("L", 38),
    plain("Semicolon", 39), plain("Apostrophe", 40), plain("Grave", 41),
    plain("LeftShift", 42), plain("Backslash", 43),
    plain("Z", 44), plain("X", 45), plain("C", 46), plain("V", 47), plain("B", 48),
    plain("N", 49), plain("M", 50),
    plain("Comma", 51), plain("Period", 52), plain("Slash", 53), plain("RightShift", 54),
    plain("KPMultiply", 55), plain("LeftAlt", 56), plain("Space", 57), plain("CapsLock", 58),
    plain("F1", 59), plain("F2", 60), plain("F3", 61), plain("F4", 62), plain("F5", 63),
    plain("F6", 64), plain("F7", 65), plain("F8", 66), plain("F9", 67), plain("F10", 68),
    plain("NumLock", 69), plain("ScrollLock", 70),
    plain("KP7", 71), plain("KP8", 72), plain("KP9", 73), plain("KPMinus", 74),
    plain("KP4", 75), plain("KP5", 76), plain("KP6", 77), plain("KPPlus", 78),
    plain("KP1", 79), plain("KP2", 80), plain("KP3", 81), plain("KP0", 82), plain("KPPeriod", 83),
    plain("IntlBackslash", 86), plain("F11", 87), plain("F12", 88),
    ext("KPEnter", 96, 0x1C),
    ext("RightCtrl", 97, 0x1D),
    ext("KPDivide", 98, 0x35),
    ext("PrintScreen", 99, 0x37),
    ext("RightAlt", 100, 0x38),
    ext("Home", 102, 0x47),
    ext("Up", 103, 0x48),
    ext("PageUp", 104, 0x49),
    ext("Left", 105, 0x4B),
    ext("Right", 106, 0x4D),
    ext("End", 107, 0x4F),
    ext("Down", 108, 0x50),
    ext("PageDown", 109, 0x51),
    ext("Insert", 110, 0x52),
    ext("Delete", 111, 0x53),
    ext("Mute", 113, 0x20),
    ext("VolumeDown", 114, 0x2E),
    ext("VolumeUp", 115, 0x30),
    nowin("Pause", 119),
    ext("LeftMeta", 125, 0x5B),
    ext("RightMeta", 126, 0x5C),
    ext("Menu", 127, 0x5D),
    ext("NextTrack", 163, 0x19),
    ext("PlayPause", 164, 0x22),
    ext("PrevTrack", 165, 0x10),
    ext("StopMedia", 166, 0x24),
    sc("F13", 183, 0x64), sc("F14", 184, 0x65), sc("F15", 185, 0x66), sc("F16", 186, 0x67),
    sc("F17", 187, 0x68), sc("F18", 188, 0x69), sc("F19", 189, 0x6A), sc("F20", 190, 0x6B),
    sc("F21", 191, 0x6C), sc("F22", 192, 0x6D), sc("F23", 193, 0x6E), sc("F24", 194, 0x76),
    nowin("MouseLeft", MOUSE_LEFT),
    nowin("MouseRight", MOUSE_RIGHT),
    nowin("MouseMiddle", MOUSE_MIDDLE),
    nowin("MouseBack", MOUSE_BACK),
    nowin("MouseForward", MOUSE_FORWARD),
];

impl Key {
    pub fn from_name(s: &str) -> Option<Key> {
        let s = s.trim();
        if let Some(n) = s.strip_prefix("code:") {
            return n.parse().ok().map(Key);
        }
        let s = s.strip_prefix("KEY_").unwrap_or(s);
        KEYS.iter()
            .find(|r| r.0.eq_ignore_ascii_case(s))
            .map(|r| Key(r.1))
    }

    pub fn name(self) -> String {
        match KEYS.iter().find(|r| r.1 == self.0) {
            Some(r) => r.0.to_string(),
            None => format!("code:{}", self.0),
        }
    }

    pub fn is_mouse_button(self) -> bool {
        (MOUSE_LEFT..=MOUSE_FORWARD).contains(&self.0)
    }

    /// Windows set-1 scan code and E0 flag.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn to_win(self) -> Option<(u16, bool)> {
        KEYS.iter()
            .find(|r| r.1 == self.0 && r.2 != 0)
            .map(|r| (r.2, r.3))
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn from_win(scancode: u16, e0: bool) -> Option<Key> {
        KEYS.iter()
            .find(|r| r.2 == scancode && r.3 == e0 && r.2 != 0)
            .map(|r| Key(r.1))
    }

    /// All named keys, for pickers.
    pub fn all() -> impl Iterator<Item = Key> {
        KEYS.iter().map(|r| Key(r.1))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> de::Visitor<'de> for V {
            type Value = Key;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a key name such as \"A\", \"LeftCtrl\", \"F13\" or \"code:123\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Key, E> {
                Key::from_name(v).ok_or_else(|| E::custom(format!("unknown key name {v:?}")))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Key, E> {
                // Bare numeric TOML keys like `1 = ...` may arrive as integers in some paths.
                Key::from_name(&v.to_string()).ok_or_else(|| E::custom("unknown key"))
            }
        }
        d.deserialize_str(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_roundtrip() {
        for k in Key::all() {
            assert_eq!(Key::from_name(&k.name()), Some(k), "{}", k.name());
        }
    }

    #[test]
    fn win_roundtrip() {
        for k in Key::all() {
            if let Some((sc, e0)) = k.to_win() {
                assert_eq!(Key::from_win(sc, e0), Some(k), "{}", k.name());
            }
        }
    }
}
