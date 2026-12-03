//! Key and button names <-> evdev codes, and `"KEY_A+KEY_B"` combos.
//!
//! The names are the kernel header's, picked by python-evdev's rules (see
//! `crates/xtask`), so the daemon reads exactly what the Python GUI wrote
//! (0.1.0a1–a3 profiles), aliases included.

use std::fmt;

use crate::keys_table::{BUTTONS, CANONICAL, KEY_MAX, NAMES};

pub const COMBO_SEPARATOR: char = '+';

/// An evdev key or button code (`EV_KEY`).
pub type Code = u16;

/// Keys pressed together, in press order.
pub type Combo = Vec<Code>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

/// The code of a `KEY_*` or `BTN_*` name; an error for anything else.
pub fn code_of(name: &str) -> Result<Code, KeyError> {
    NAMES
        .binary_search_by(|(n, _)| (*n).cmp(name))
        .map(|i| NAMES[i].1)
        .map_err(|_| KeyError(format!("unknown key or button name: {name:?}")))
}

/// The canonical name of a key/button code (first `BTN_*` alias, else first `KEY_*`).
pub fn name_of(code: Code) -> Result<&'static str, KeyError> {
    CANONICAL
        .binary_search_by_key(&code, |(c, _)| *c)
        .map(|i| CANONICAL[i].1)
        .map_err(|_| KeyError(format!("unknown key or button code: {code}")))
}

/// The name, or `"<code>"` for a code without one (logs only).
pub fn display_name(code: Code) -> String {
    name_of(code).map_or_else(|_| code.to_string(), str::to_owned)
}

/// Every `KEY_*`/`BTN_*` name with its code, aliases included, sorted by name.
pub fn all_names() -> impl Iterator<Item = (&'static str, Code)> {
    NAMES.iter().copied()
}

/// True for mouse/gamepad buttons (`BTN_*`), false for keyboard keys.
pub fn is_button(code: Code) -> bool {
    BUTTONS.binary_search(&code).is_ok()
}

/// Every keyboard key code in the table, excluding buttons.
pub fn keyboard_keys() -> impl Iterator<Item = Code> {
    CANONICAL
        .iter()
        .map(|(code, _)| *code)
        .filter(|&code| 0 < code && code < KEY_MAX && !is_button(code))
}

/// Parse `"KEY_LEFTCTRL+KEY_2"` into codes, keeping the press order.
pub fn parse_combo(text: &str) -> Result<Combo, KeyError> {
    let parts: Vec<&str> = text.split(COMBO_SEPARATOR).map(str::trim).collect();
    if text.trim().is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err(KeyError(format!("malformed combo: {text:?}")));
    }
    let codes = parts
        .into_iter()
        .map(code_of)
        .collect::<Result<Combo, _>>()?;
    let mut unique = codes.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() != codes.len() {
        return Err(KeyError(format!("repeated key in combo: {text:?}")));
    }
    Ok(codes)
}

pub fn format_combo(codes: &[Code]) -> Result<String, KeyError> {
    let names = codes
        .iter()
        .map(|&c| name_of(c))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.join(&COMBO_SEPARATOR.to_string()))
}

/// Codes used across the crate and its tests.
pub mod code {
    use super::Code;

    pub const KEY_1: Code = 2;
    pub const KEY_2: Code = 3;
    pub const KEY_9: Code = 10;
    pub const KEY_Q: Code = 16;
    pub const KEY_E: Code = 18;
    pub const KEY_R: Code = 19;
    pub const KEY_A: Code = 30;
    pub const KEY_LEFTCTRL: Code = 29;
    pub const KEY_LEFTSHIFT: Code = 42;
    pub const KEY_SPACE: Code = 57;
    pub const KEY_UNKNOWN: Code = 240;
    pub const BTN_MISC: Code = 0x100;
    pub const BTN_LEFT: Code = 0x110;
    pub const BTN_RIGHT: Code = 0x111;
    pub const BTN_MIDDLE: Code = 0x112;
    pub const BTN_SIDE: Code = 0x113;
    pub const BTN_EXTRA: Code = 0x114;
    pub const BTN_TASK: Code = 0x117;
}

#[cfg(test)]
mod tests {
    use super::code::*;
    use super::*;

    #[test]
    fn code_of_resolves_key_and_button_names() {
        assert_eq!(code_of("KEY_1"), Ok(KEY_1));
        assert_eq!(code_of("BTN_SIDE"), Ok(BTN_SIDE));
    }

    #[test]
    fn code_of_rejects_unknown_or_non_key_names() {
        for bad in ["", "KEY_NOPE", "REL_X", "SYN_REPORT", "key_1"] {
            assert!(code_of(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn name_of_picks_first_alias() {
        assert_eq!(code_of("BTN_MOUSE"), Ok(BTN_LEFT)); // alias still read
        assert_eq!(name_of(BTN_LEFT), Ok("BTN_LEFT"));
    }

    #[test]
    fn parse_combo_keeps_order_and_trims_spaces() {
        assert_eq!(
            parse_combo(" KEY_LEFTCTRL + KEY_2 "),
            Ok(vec![KEY_LEFTCTRL, KEY_2])
        );
    }

    #[test]
    fn parse_combo_rejects_malformed() {
        for bad in ["", "+", "KEY_1+", "KEY_1+KEY_1", "KEY_1+KEY_NOPE"] {
            assert!(parse_combo(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn format_combo_round_trips() {
        let combo = vec![KEY_LEFTSHIFT, KEY_A];
        assert_eq!(parse_combo(&format_combo(&combo).unwrap()), Ok(combo));
    }

    #[test]
    fn is_button_separates_mouse_buttons_from_keys() {
        assert!(is_button(BTN_EXTRA));
        assert!(!is_button(KEY_A));
    }

    #[test]
    fn keyboard_keys_skip_buttons_and_reserved() {
        let keys: Vec<Code> = keyboard_keys().collect();
        assert!(keys.contains(&KEY_A) && keys.contains(&KEY_UNKNOWN));
        assert!(!keys.contains(&BTN_LEFT) && !keys.contains(&0));
    }

    #[test]
    fn named_constants_match_the_table() {
        for (name, code) in [
            ("KEY_1", KEY_1),
            ("KEY_2", KEY_2),
            ("KEY_9", KEY_9),
            ("KEY_Q", KEY_Q),
            ("KEY_E", KEY_E),
            ("KEY_R", KEY_R),
            ("KEY_A", KEY_A),
            ("KEY_LEFTCTRL", KEY_LEFTCTRL),
            ("KEY_LEFTSHIFT", KEY_LEFTSHIFT),
            ("KEY_SPACE", KEY_SPACE),
            ("KEY_UNKNOWN", KEY_UNKNOWN),
            ("BTN_MISC", BTN_MISC),
            ("BTN_LEFT", BTN_LEFT),
            ("BTN_RIGHT", BTN_RIGHT),
            ("BTN_MIDDLE", BTN_MIDDLE),
            ("BTN_SIDE", BTN_SIDE),
            ("BTN_EXTRA", BTN_EXTRA),
            ("BTN_TASK", BTN_TASK),
        ] {
            assert_eq!(code_of(name), Ok(code), "{name}");
        }
    }
}
