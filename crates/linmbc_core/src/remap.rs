//! Hold-style remap: source button events -> output key/button events.
//!
//! No device I/O, so every rule is unit-tested. Output codes are routed to the
//! virtual mouse or keyboard by the translator.

use std::collections::HashMap;

use crate::keys::{Code, Combo};

pub const DOWN: i32 = 1;
pub const UP: i32 = 0;
pub const REPEAT: i32 = 2;

/// `(code, value)` pairs; value 1 = down, 0 = up, 2 = autorepeat.
pub type Output = Vec<(Code, i32)>;

/// The output combo is down exactly while the source button is.
#[derive(Debug, Default)]
pub struct Remapper {
    mapping: HashMap<Code, Combo>,
    /// What each held source emitted on press, so the release matches it even
    /// if the mapping changed in between. Kept in press order.
    held: Vec<(Code, Combo)>,
    /// How many owners (held sources, timed taps) keep each output code down.
    down: HashMap<Code, u32>,
}

impl Remapper {
    pub fn new(mapping: HashMap<Code, Combo>) -> Self {
        Self {
            mapping,
            ..Self::default()
        }
    }

    pub fn set_mapping(&mut self, mapping: HashMap<Code, Combo>) {
        self.mapping = mapping;
    }

    pub fn is_held(&self, code: Code) -> bool {
        self.held.iter().any(|(c, _)| *c == code)
    }

    pub fn key(&mut self, code: Code, value: i32) -> Output {
        match value {
            DOWN => self.press(code),
            UP => self.release_source(code),
            REPEAT if !self.mapping.contains_key(&code) && self.is_held(code) => {
                vec![(code, REPEAT)]
            }
            _ => Vec::new(),
        }
    }

    pub fn release_all(&mut self) -> Output {
        let codes: Vec<Code> = self.held.iter().map(|(c, _)| *c).collect();
        codes
            .into_iter()
            .flat_map(|code| self.release_source(code))
            .collect()
    }

    /// Press `combo` for one more owner; only codes that were up are emitted.
    pub fn acquire(&mut self, combo: &[Code]) -> Output {
        let mut out = Output::new();
        for &code in combo {
            let owners = self.down.entry(code).or_insert(0);
            *owners += 1;
            if *owners == 1 {
                out.push((code, DOWN));
            }
        }
        out
    }

    /// Undo one `acquire(combo)`, in reverse order; codes still owned stay down.
    pub fn release(&mut self, combo: &[Code]) -> Output {
        let mut out = Output::new();
        for &code in combo.iter().rev() {
            let Some(owners) = self.down.get_mut(&code) else {
                continue;
            };
            *owners -= 1;
            if *owners == 0 {
                self.down.remove(&code);
                out.push((code, UP));
            }
        }
        out
    }

    fn press(&mut self, code: Code) -> Output {
        if self.is_held(code) {
            return Vec::new();
        }
        let combo = self
            .mapping
            .get(&code)
            .cloned()
            .unwrap_or_else(|| vec![code]);
        let out = self.acquire(&combo);
        self.held.push((code, combo));
        out
    }

    fn release_source(&mut self, code: Code) -> Output {
        let Some(index) = self.held.iter().position(|(c, _)| *c == code) else {
            return Vec::new();
        };
        let (_, combo) = self.held.remove(index);
        self.release(&combo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::code::*;

    fn remapper(pairs: &[(Code, &[Code])]) -> Remapper {
        Remapper::new(pairs.iter().map(|(s, c)| (*s, c.to_vec())).collect())
    }

    fn sorted(mut out: Output) -> Output {
        out.sort_unstable();
        out
    }

    #[test]
    fn unmapped_button_passes_through() {
        let mut r = remapper(&[]);
        assert_eq!(r.key(BTN_LEFT, 1), vec![(BTN_LEFT, 1)]);
        assert_eq!(r.key(BTN_LEFT, 0), vec![(BTN_LEFT, 0)]);
    }

    #[test]
    fn mapped_button_presses_combo_in_order_and_releases_in_reverse() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_LEFTCTRL, KEY_2])]);
        assert_eq!(r.key(BTN_SIDE, 1), vec![(KEY_LEFTCTRL, 1), (KEY_2, 1)]);
        assert_eq!(r.key(BTN_SIDE, 0), vec![(KEY_2, 0), (KEY_LEFTCTRL, 0)]);
    }

    #[test]
    fn repeat_of_mapped_button_emits_nothing() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_1])]);
        r.key(BTN_SIDE, 1);
        assert_eq!(r.key(BTN_SIDE, 2), vec![]);
    }

    #[test]
    fn repeat_of_unmapped_held_button_passes_through() {
        let mut r = remapper(&[]);
        r.key(BTN_SIDE, 1);
        assert_eq!(r.key(BTN_SIDE, 2), vec![(BTN_SIDE, 2)]);
    }

    #[test]
    fn release_uses_mapping_active_at_press_time() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_1])]);
        r.key(BTN_SIDE, 1);
        r.set_mapping(HashMap::from([(BTN_SIDE, vec![KEY_9])]));
        assert_eq!(r.key(BTN_SIDE, 0), vec![(KEY_1, 0)]);
    }

    #[test]
    fn button_pressed_before_it_was_mapped_releases_itself() {
        let mut r = remapper(&[]);
        r.key(BTN_SIDE, 1);
        r.set_mapping(HashMap::from([(BTN_SIDE, vec![KEY_1])]));
        assert_eq!(r.key(BTN_SIDE, 0), vec![(BTN_SIDE, 0)]);
    }

    #[test]
    fn release_without_press_is_dropped() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_1])]);
        assert_eq!(r.key(BTN_SIDE, 0), vec![]);
    }

    #[test]
    fn shared_output_key_stays_down_until_last_source_releases() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_1]), (BTN_EXTRA, &[KEY_1])]);
        assert_eq!(r.key(BTN_SIDE, 1), vec![(KEY_1, 1)]);
        assert_eq!(r.key(BTN_EXTRA, 1), vec![]);
        assert_eq!(r.key(BTN_SIDE, 0), vec![]);
        assert_eq!(r.key(BTN_EXTRA, 0), vec![(KEY_1, 0)]);
    }

    #[test]
    fn release_all_lets_go_of_everything_held() {
        let mut r = remapper(&[(BTN_SIDE, &[KEY_LEFTCTRL, KEY_2])]);
        r.key(BTN_SIDE, 1);
        r.key(BTN_LEFT, 1);
        assert_eq!(
            sorted(r.release_all()),
            sorted(vec![(KEY_2, 0), (KEY_LEFTCTRL, 0), (BTN_LEFT, 0)])
        );
        assert_eq!(r.release_all(), vec![]);
    }
}
