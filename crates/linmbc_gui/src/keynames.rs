//! Keys as people type them ("Ctrl+2", "Shift+A", "F1") <-> evdev codes.
//!
//! Names are the physical US-layout positions evdev uses; the compositor applies
//! the user's layout to what `LinMBC` sends, exactly as for a real keyboard.
//! Raw evdev names ("`KEY_LEFTCTRL`") are accepted too.

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use linmbc_core::keys::{Code, all_names, is_button, keyboard_keys, name_of};

/// Friendly name for codes whose evdev name reads badly; everything else shows
/// its evdev name without the `KEY_` prefix ("F1", "A", "2", "VOLUMEUP").
const FRIENDLY: &[(Code, &str)] = &[
    (29, "Ctrl"),
    (97, "Right Ctrl"),
    (42, "Shift"),
    (54, "Right Shift"),
    (56, "Alt"),
    (100, "Right Alt"),
    (125, "Super"),
    (126, "Right Super"),
    (57, "Space"),
    (28, "Enter"),
    (1, "Esc"),
    (15, "Tab"),
    (14, "Backspace"),
    (58, "Caps Lock"),
    (104, "Page Up"),
    (109, "Page Down"),
    (103, "Up"),
    (108, "Down"),
    (105, "Left"),
    (106, "Right"),
    (12, "-"),
    (13, "="),
    (26, "["),
    (27, "]"),
    (39, ";"),
    (40, "'"),
    (41, "`"),
    (43, "\\"),
    (51, "Comma"), // "," separates the steps of a sequence
    (52, "."),
    (53, "/"),
    (96, "Num Enter"),
    (78, "Num +"),
    (74, "Num -"),
    (55, "Num *"),
    (98, "Num /"),
    (83, "Num ."),
    (82, "Num 0"),
    (79, "Num 1"),
    (80, "Num 2"),
    (81, "Num 3"),
    (75, "Num 4"),
    (76, "Num 5"),
    (77, "Num 6"),
    (71, "Num 7"),
    (72, "Num 8"),
    (73, "Num 9"),
];

/// Extra spellings accepted when parsing.
const ALIASES: &[(&str, Code)] = &[
    ("control", 29),
    ("left ctrl", 29),
    ("left shift", 42),
    ("left alt", 56),
    ("altgr", 100),
    ("win", 125),
    ("meta", 125),
    ("cmd", 125),
    ("return", 28),
    ("escape", 1),
    ("del", 111),
    ("ins", 110),
    ("pgup", 104),
    ("pgdn", 109),
];

/// Why the keys field does not parse (the dialog words each case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeysError {
    /// Nothing before or after a "+" or ",": "Ctrl+", "1,,2".
    Empty,
    /// Neither a key name nor characters that are all keys (lowercased).
    Unknown(String),
    /// `key` twice among keys pressed together; `keys` as typed, in order.
    Repeated { key: Code, keys: Vec<Code> },
}

impl std::fmt::Display for KeysError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeysError::Empty => f.write_str("empty key"),
            KeysError::Unknown(part) => write!(f, "unknown key: {part:?}"),
            KeysError::Repeated { key, .. } => write!(f, "{} twice in one step", key_name(*key)),
        }
    }
}

pub fn key_name(code: Code) -> String {
    if let Some((_, name)) = FRIENDLY.iter().find(|(c, _)| *c == code) {
        return (*name).to_owned();
    }
    let name = name_of(code).unwrap_or("?");
    name.strip_prefix("KEY_").unwrap_or(name).to_owned()
}

fn lookup() -> &'static HashMap<String, Code> {
    static TABLE: OnceLock<HashMap<String, Code>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = HashMap::new();
        for (name, code) in all_names() {
            if is_button(code) || !keyboard_keys().any(|k| k == code) {
                continue;
            }
            let lower = name.to_lowercase();
            table.insert(lower.trim_start_matches("key_").to_owned(), code);
            table.insert(lower, code);
        }
        for (code, name) in FRIENDLY {
            table.insert(name.to_lowercase(), *code);
        }
        for (name, code) in ALIASES {
            table.insert((*name).to_owned(), *code);
        }
        table
    })
}

/// "Ctrl+Shift+A" or "Ctrl+er" -> codes in press order; an error names the bad part.
pub fn parse_keys(text: &str) -> Result<Vec<Code>, KeysError> {
    let parts: Vec<String> = split(text)
        .iter()
        .map(|p| {
            p.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        })
        .collect();
    if parts.is_empty() || parts.iter().any(String::is_empty) {
        return Err(KeysError::Empty);
    }
    let mut codes = Vec::new();
    for part in &parts {
        codes.extend(part_codes(part)?);
    }
    // a key cannot go down twice at once: "t+e+s+t" is a sequence typed with "+"
    let mut seen = BTreeSet::new();
    if let Some(key) = codes.iter().copied().find(|code| !seen.insert(*code)) {
        return Err(KeysError::Repeated { key, keys: codes });
    }
    Ok(codes)
}

/// A key name ("end", "num 5"), or else its characters as keys pressed together
/// ("er" = E+R, like X-Mouse Button Control). A name always wins over its letters.
fn part_codes(part: &str) -> Result<Vec<Code>, KeysError> {
    let table = lookup();
    if let Some(code) = table.get(part) {
        return Ok(vec![*code]);
    }
    let chars: Vec<String> = part
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(String::from)
        .collect();
    let codes: Option<Vec<Code>> = chars.iter().map(|c| table.get(c).copied()).collect();
    match codes {
        Some(codes) if chars.len() > 1 => Ok(codes),
        _ => Err(KeysError::Unknown(part.to_owned())),
    }
}

/// Split on '+' but keep a literal '+' key ("Num +", "Ctrl++").
fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        let ends_with_num = current.trim_end().to_lowercase().ends_with("num");
        if ch == '+' && !current.trim().is_empty() && !ends_with_num {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    parts.push(current);
    parts.into_iter().map(|p| p.trim().to_owned()).collect()
}

/// "erf, Ctrl+2" -> one combo per step (a sequence). Commas separate parts; a
/// part with "+" is one step of keys pressed together (see [`parse_keys`]); a
/// part without is typed keys one after another ("erf" = E, then R, then F).
pub fn parse_steps(text: &str) -> Result<Vec<Vec<Code>>, KeysError> {
    let mut steps = Vec::new();
    for part in text.split(linmbc_core::profile::STEP_SEPARATOR) {
        if split(part).len() > 1 {
            steps.push(parse_keys(part)?);
        } else {
            steps.extend(typed_steps(part)?.into_iter().map(|code| vec![code]));
        }
    }
    Ok(steps)
}

/// A part without "+": a key name ("end", "num 5", "right ctrl"), or else each
/// word is a key name ("space") or its characters, one key after another.
fn typed_steps(part: &str) -> Result<Vec<Code>, KeysError> {
    let words: Vec<String> = part.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Err(KeysError::Empty);
    }
    let table = lookup();
    if let Some(code) = table.get(&words.join(" ")) {
        return Ok(vec![*code]);
    }
    let mut codes = Vec::new();
    for word in &words {
        if let Some(code) = table.get(word) {
            codes.push(*code);
            continue;
        }
        for ch in word.chars() {
            let code = table
                .get(ch.encode_utf8(&mut [0; 4]) as &str)
                .ok_or_else(|| KeysError::Unknown(word.clone()))?;
            codes.push(*code);
        }
    }
    Ok(codes)
}

/// Steps as the keys field shows them: single letters and digits in a row are
/// written together as typed ("erf"), anything else after a comma ("Ctrl+2").
/// Falls back to one comma per step when the short form would read back
/// differently ("end" would be the End key).
pub fn format_steps(steps: &[Vec<Code>]) -> String {
    let plain = || {
        steps
            .iter()
            .map(|step| format_keys(step))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // two or more typed characters in a row are written together; a lone one as its name
    let flush = |run: &mut Vec<&Vec<Code>>, parts: &mut Vec<String>| match run.as_slice() {
        [] => {}
        [single] => parts.push(format_keys(single)),
        several => {
            parts.push(several.iter().filter_map(|step| typed_char(step)).collect());
        }
    };
    let mut parts: Vec<String> = Vec::new();
    let mut run: Vec<&Vec<Code>> = Vec::new();
    for step in steps {
        if typed_char(step).is_some() {
            run.push(step);
            continue;
        }
        flush(&mut run, &mut parts);
        run.clear();
        parts.push(format_keys(step));
    }
    flush(&mut run, &mut parts);
    let short = parts.join(", ");
    if parse_steps(&short).is_ok_and(|parsed| parsed == steps) {
        short
    } else {
        plain()
    }
}

/// The character a step is typed as: a single letter or digit key, lowercase.
fn typed_char(step: &[Code]) -> Option<char> {
    let [code] = step else {
        return None;
    };
    let name = key_name(*code);
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) if ch.is_ascii_alphanumeric() => Some(ch.to_ascii_lowercase()),
        _ => None,
    }
}

pub fn format_keys(codes: &[Code]) -> String {
    codes
        .iter()
        .map(|&c| key_name(c))
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use linmbc_core::keys::code_of;

    use super::*;

    fn codes(names: &[&str]) -> Vec<Code> {
        names.iter().map(|n| code_of(n).unwrap()).collect()
    }

    #[test]
    fn parse_friendly_and_raw_names() {
        let cases: &[(&str, &[&str])] = &[
            ("Ctrl+2", &["KEY_LEFTCTRL", "KEY_2"]),
            (
                "ctrl + shift + a",
                &["KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_A"],
            ),
            ("F1", &["KEY_F1"]),
            ("space", &["KEY_SPACE"]),
            ("Alt+Tab", &["KEY_LEFTALT", "KEY_TAB"]),
            ("Super+E", &["KEY_LEFTMETA", "KEY_E"]),
            ("Right Ctrl+Enter", &["KEY_RIGHTCTRL", "KEY_ENTER"]),
            ("KEY_LEFTCTRL+KEY_2", &["KEY_LEFTCTRL", "KEY_2"]),
            ("Num 5", &["KEY_KP5"]),
            ("Up", &["KEY_UP"]),
            ("Esc", &["KEY_ESC"]),
            (";", &["KEY_SEMICOLON"]),
            ("Q", &["KEY_Q"]),
            // within one "+" step, letters written together are pressed together
            // (parse_steps reads "er" with no "+" as E, then R)
            ("er", &["KEY_E", "KEY_R"]),
            ("ER", &["KEY_E", "KEY_R"]),
            ("Ctrl+er", &["KEY_LEFTCTRL", "KEY_E", "KEY_R"]),
            ("12", &["KEY_1", "KEY_2"]),
            ("e r", &["KEY_E", "KEY_R"]),
            // a key name wins over its letters
            ("end", &["KEY_END"]),
            ("up", &["KEY_UP"]),
            ("U+P", &["KEY_U", "KEY_P"]),
            ("Num +", &["KEY_KPPLUS"]),
            ("Ctrl+Num +", &["KEY_LEFTCTRL", "KEY_KPPLUS"]),
        ];
        for (text, names) in cases {
            assert_eq!(parse_keys(text), Ok(codes(names)), "{text}");
        }
    }

    #[test]
    fn a_comma_separates_steps_and_the_comma_key_is_named() {
        assert_eq!(
            parse_steps("1, ctrl+er,Comma"),
            Ok(vec![
                codes(&["KEY_1"]),
                codes(&["KEY_LEFTCTRL", "KEY_E", "KEY_R"]),
                codes(&["KEY_COMMA"]),
            ])
        );
        assert_eq!(
            format_steps(&[codes(&["KEY_1"]), codes(&["KEY_LEFTCTRL", "KEY_COMMA"])]),
            "1, Ctrl+Comma"
        );
        for bad in ["1,", ",1", "1,,2", "", "e!", "Ctrl+e!"] {
            assert!(parse_steps(bad).is_err(), "{bad:?}");
        }
    }

    fn steps(names: &[&str]) -> Vec<Vec<Code>> {
        names.iter().map(|n| codes(&[n])).collect()
    }

    #[test]
    fn typed_keys_without_plus_are_one_after_another() {
        let cases: &[(&str, &[&str])] = &[
            ("erf", &["KEY_E", "KEY_R", "KEY_F"]),
            ("ERF", &["KEY_E", "KEY_R", "KEY_F"]),
            ("e r f", &["KEY_E", "KEY_R", "KEY_F"]),
            ("123", &["KEY_1", "KEY_2", "KEY_3"]),
            // the same key twice is fine one after another
            ("test", &["KEY_T", "KEY_E", "KEY_S", "KEY_T"]),
            // a key name wins over its letters, as a whole or word by word
            ("end", &["KEY_END"]),
            ("Right Ctrl", &["KEY_RIGHTCTRL"]),
            ("Num 5", &["KEY_KP5"]),
            ("space e", &["KEY_SPACE", "KEY_E"]),
            ("e, n, d", &["KEY_E", "KEY_N", "KEY_D"]),
            ("er, space", &["KEY_E", "KEY_R", "KEY_SPACE"]),
        ];
        for (text, names) in cases {
            assert_eq!(parse_steps(text), Ok(steps(names)), "{text}");
        }
        // "+" still joins keys pressed together, in one step
        assert_eq!(
            parse_steps("E+R+F"),
            Ok(vec![codes(&["KEY_E", "KEY_R", "KEY_F"])])
        );
        assert_eq!(
            parse_steps("erf, Ctrl+2"),
            Ok(vec![
                codes(&["KEY_E"]),
                codes(&["KEY_R"]),
                codes(&["KEY_F"]),
                codes(&["KEY_LEFTCTRL", "KEY_2"]),
            ])
        );
        assert_eq!(parse_steps("e!"), Err(KeysError::Unknown("e!".into())));
    }

    #[test]
    fn steps_are_shown_as_typed_and_read_back_the_same() {
        let cases: &[(Vec<Vec<Code>>, &str)] = &[
            (steps(&["KEY_E", "KEY_R", "KEY_F"]), "erf"),
            (steps(&["KEY_E"]), "E"),
            (vec![codes(&["KEY_E", "KEY_R", "KEY_F"])], "E+R+F"),
            (
                vec![
                    codes(&["KEY_1"]),
                    codes(&["KEY_2"]),
                    codes(&["KEY_LEFTCTRL", "KEY_Q"]),
                    codes(&["KEY_3"]),
                ],
                "12, Ctrl+Q, 3",
            ),
            (steps(&["KEY_SPACE", "KEY_E"]), "Space, E"),
            // "end" would read back as the End key: one step per comma instead
            (steps(&["KEY_E", "KEY_N", "KEY_D"]), "E, N, D"),
        ];
        for (value, text) in cases {
            assert_eq!(format_steps(value), *text);
            assert_eq!(parse_steps(text).as_ref(), Ok(value), "{text}");
        }
    }

    #[test]
    fn parse_rejects_garbage() {
        for bad in [
            "",
            "+",
            "Ctrl+",
            "Ctrl+Ctrl",
            "ee",
            "Ctrl+e!",
            "BTN_LEFT",
            "é",
        ] {
            assert!(parse_keys(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn errors_say_which_part_is_wrong() {
        assert_eq!(parse_keys("Ctrl+"), Err(KeysError::Empty));
        assert_eq!(parse_keys("Ctrl+e!"), Err(KeysError::Unknown("e!".into())));
        let [t, e, s] = ["KEY_T", "KEY_E", "KEY_S"].map(|n| code_of(n).unwrap());
        assert_eq!(
            parse_keys("t+e+s+t"),
            Err(KeysError::Repeated {
                key: t,
                keys: vec![t, e, s, t]
            })
        );
        // the letters of one part are pressed together too
        assert!(matches!(
            parse_keys("test"),
            Err(KeysError::Repeated { key, .. }) if key == t
        ));
    }

    #[test]
    fn format_is_friendly() {
        let cases: &[(&[&str], &str)] = &[
            (&["KEY_LEFTCTRL", "KEY_2"], "Ctrl+2"),
            (&["KEY_RIGHTALT", "KEY_F12"], "Right Alt+F12"),
            (&["KEY_SPACE"], "Space"),
            (&["KEY_KP5"], "Num 5"),
            (&["KEY_SEMICOLON"], ";"),
            (&["KEY_VOLUMEUP"], "VOLUMEUP"),
        ];
        for (names, text) in cases {
            assert_eq!(format_keys(&codes(names)), *text);
        }
    }

    #[test]
    fn every_keyboard_key_round_trips() {
        for code in keyboard_keys() {
            assert_eq!(parse_keys(&format_keys(&[code])), Ok(vec![code]), "{code}");
        }
    }

    #[test]
    fn friendly_codes_match_their_evdev_names() {
        let expected = [
            (29, "KEY_LEFTCTRL"),
            (100, "KEY_RIGHTALT"),
            (125, "KEY_LEFTMETA"),
            (96, "KEY_KPENTER"),
            (78, "KEY_KPPLUS"),
            (82, "KEY_KP0"),
            (76, "KEY_KP5"),
            (73, "KEY_KP9"),
            (111, "KEY_DELETE"),
            (110, "KEY_INSERT"),
            (41, "KEY_GRAVE"),
            (43, "KEY_BACKSLASH"),
        ];
        for (code, name) in expected {
            assert_eq!(code_of(name), Ok(code), "{name}");
        }
        for (code, _) in FRIENDLY {
            assert!(keyboard_keys().any(|k| k == *code), "{code}");
        }
    }
}
