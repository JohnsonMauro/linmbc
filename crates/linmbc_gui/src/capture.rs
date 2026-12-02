//! Turn key presses seen by the window into evdev combos ("Record").
//!
//! egui reports a key by its physical position as an `egui::Key` (US layout, so
//! independent of the user's layout), and Ctrl/Shift/Alt only as modifier state.
//! Keys egui has no name for (numpad, Caps Lock, right-hand modifiers, Super)
//! cannot be recorded; the keys field still takes them typed ("Num 5").
//! Keys taken by global shortcuts never reach the window at all.

use eframe::egui::{Key, Modifiers};
use linmbc_core::keys::{Code, code_of};

const KEY_LEFTCTRL: Code = 29;
const KEY_LEFTSHIFT: Code = 42;
const KEY_LEFTALT: Code = 56;

/// Collects keys in press order; the combo is done when every key is released.
#[derive(Debug, Clone)]
pub struct ComboRecorder {
    max_keys: usize,
    order: Vec<Code>,
    down: Vec<Code>,
}

impl Default for ComboRecorder {
    fn default() -> Self {
        Self::new(4)
    }
}

impl ComboRecorder {
    pub fn new(max_keys: usize) -> Self {
        Self {
            max_keys,
            order: Vec::new(),
            down: Vec::new(),
        }
    }

    pub fn press(&mut self, code: Code) {
        if self.down.contains(&code) {
            return; // auto-repeat
        }
        self.down.push(code);
        if !self.order.contains(&code) && self.order.len() < self.max_keys {
            self.order.push(code);
        }
    }

    pub fn release(&mut self, code: Code) -> Option<Vec<Code>> {
        let index = self.down.iter().position(|&c| c == code)?; // pressed before capture
        self.down.remove(index);
        if !self.down.is_empty() || self.order.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.order))
    }
}

/// Recording as egui reports it: modifier state each frame plus key events.
#[derive(Debug, Clone, Default)]
pub struct KeyCapture {
    recorder: ComboRecorder,
    modifiers: Modifiers,
}

impl KeyCapture {
    /// One frame of input; `keys` are `(key, pressed, repeat)`. Returns the combo
    /// once every key is up again.
    pub fn frame(&mut self, modifiers: Modifiers, keys: &[(Key, bool, bool)]) -> Option<Vec<Code>> {
        let changes = [
            (self.modifiers.ctrl, modifiers.ctrl, KEY_LEFTCTRL),
            (self.modifiers.shift, modifiers.shift, KEY_LEFTSHIFT),
            (self.modifiers.alt, modifiers.alt, KEY_LEFTALT),
        ];
        self.modifiers = modifiers;
        let mut done = None;
        // modifiers go down before the key they modify, and up after it
        for (was, is, code) in changes {
            if is && !was {
                self.recorder.press(code);
            }
        }
        for &(key, pressed, repeat) in keys {
            let Some(code) = evdev_code(key) else {
                continue;
            };
            if pressed && !repeat {
                self.recorder.press(code);
            } else if !pressed {
                done = done.or(self.recorder.release(code));
            }
        }
        for (was, is, code) in changes {
            if was && !is {
                done = done.or(self.recorder.release(code));
            }
        }
        done
    }
}

/// The evdev code at the physical position egui calls `key`.
pub fn evdev_code(key: Key) -> Option<Code> {
    let code = |name: &str| code_of(name).ok();
    let name = key.name();
    match key {
        Key::ArrowDown => Some(108),
        Key::ArrowLeft => Some(105),
        Key::ArrowRight => Some(106),
        Key::ArrowUp => Some(103),
        Key::Escape => Some(1),
        Key::Tab => Some(15),
        Key::Backspace => Some(14),
        Key::Enter => Some(28),
        Key::Space => Some(57),
        Key::Insert => Some(110),
        Key::Delete => Some(111),
        Key::Home => Some(102),
        Key::End => Some(107),
        Key::PageUp => Some(104),
        Key::PageDown => Some(109),
        Key::Comma => Some(51),
        Key::Backslash | Key::Pipe => Some(43),
        Key::Slash | Key::Questionmark => Some(53),
        Key::OpenBracket | Key::OpenCurlyBracket => Some(26),
        Key::CloseBracket | Key::CloseCurlyBracket => Some(27),
        Key::Backtick => Some(41),
        Key::Minus => Some(12),
        Key::Period => Some(52),
        Key::Plus | Key::Equals => Some(13),
        Key::Semicolon | Key::Colon => Some(39),
        Key::Quote => Some(40),
        Key::Num0 => Some(11),
        Key::Num1 => Some(2),
        Key::Num2 => Some(3),
        Key::Num3 => Some(4),
        Key::Num4 => Some(5),
        Key::Num5 => Some(6),
        Key::Num6 => Some(7),
        Key::Num7 => Some(8),
        Key::Num8 => Some(9),
        Key::Num9 => Some(10),
        _ if name.len() == 1 => code(&format!("KEY_{name}")),
        _ if name.starts_with('F') && name[1..].parse::<u8>().is_ok() => {
            code(&format!("KEY_{name}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str) -> Code {
        code_of(name).unwrap()
    }

    #[test]
    fn single_key_finishes_on_release() {
        let mut r = ComboRecorder::default();
        r.press(c("KEY_1"));
        assert_eq!(r.release(c("KEY_1")), Some(vec![c("KEY_1")]));
    }

    #[test]
    fn combo_keeps_press_order_and_finishes_when_all_released() {
        let mut r = ComboRecorder::default();
        r.press(c("KEY_LEFTCTRL"));
        r.press(c("KEY_2"));
        assert_eq!(r.release(c("KEY_2")), None);
        assert_eq!(
            r.release(c("KEY_LEFTCTRL")),
            Some(vec![c("KEY_LEFTCTRL"), c("KEY_2")])
        );
    }

    #[test]
    fn repeated_press_is_ignored_and_recorder_resets() {
        let mut r = ComboRecorder::default();
        r.press(c("KEY_A"));
        r.press(c("KEY_A"));
        assert_eq!(r.release(c("KEY_A")), Some(vec![c("KEY_A")]));
        r.press(c("KEY_B"));
        assert_eq!(r.release(c("KEY_B")), Some(vec![c("KEY_B")]));
    }

    #[test]
    fn release_of_key_pressed_before_capture_is_ignored() {
        let mut r = ComboRecorder::default();
        assert_eq!(r.release(c("KEY_ENTER")), None);
        r.press(c("KEY_1"));
        assert_eq!(r.release(c("KEY_1")), Some(vec![c("KEY_1")]));
    }

    #[test]
    fn combo_is_capped() {
        let mut r = ComboRecorder::new(2);
        for key in ["KEY_LEFTCTRL", "KEY_LEFTSHIFT", "KEY_A"] {
            r.press(c(key));
        }
        for key in ["KEY_A", "KEY_LEFTSHIFT"] {
            r.release(c(key));
        }
        assert_eq!(
            r.release(c("KEY_LEFTCTRL")),
            Some(vec![c("KEY_LEFTCTRL"), c("KEY_LEFTSHIFT")])
        );
    }

    #[test]
    fn ctrl_2_from_egui_frames() {
        let mut capture = KeyCapture::default();
        assert_eq!(capture.frame(Modifiers::CTRL, &[]), None);
        assert_eq!(
            capture.frame(Modifiers::CTRL, &[(Key::Num2, true, false)]),
            None
        );
        assert_eq!(
            capture.frame(Modifiers::CTRL, &[(Key::Num2, true, true)]),
            None
        );
        assert_eq!(
            capture.frame(Modifiers::CTRL, &[(Key::Num2, false, false)]),
            None
        );
        assert_eq!(
            capture.frame(Modifiers::NONE, &[]),
            Some(vec![c("KEY_LEFTCTRL"), c("KEY_2")])
        );
    }

    #[test]
    fn letters_digits_and_function_keys_map_by_position() {
        assert_eq!(evdev_code(Key::Q), Some(c("KEY_Q")));
        assert_eq!(evdev_code(Key::Num0), Some(c("KEY_0")));
        assert_eq!(evdev_code(Key::F1), Some(c("KEY_F1")));
        assert_eq!(evdev_code(Key::F24), Some(c("KEY_F24")));
        assert_eq!(evdev_code(Key::Semicolon), Some(c("KEY_SEMICOLON")));
        assert_eq!(evdev_code(Key::Copy), None);
    }

    #[test]
    fn fixed_codes_match_their_names() {
        for (key, name) in [
            (Key::ArrowDown, "KEY_DOWN"),
            (Key::ArrowLeft, "KEY_LEFT"),
            (Key::ArrowRight, "KEY_RIGHT"),
            (Key::ArrowUp, "KEY_UP"),
            (Key::Escape, "KEY_ESC"),
            (Key::Home, "KEY_HOME"),
            (Key::End, "KEY_END"),
            (Key::Comma, "KEY_COMMA"),
            (Key::Backslash, "KEY_BACKSLASH"),
            (Key::Slash, "KEY_SLASH"),
            (Key::OpenBracket, "KEY_LEFTBRACE"),
            (Key::CloseBracket, "KEY_RIGHTBRACE"),
            (Key::Backtick, "KEY_GRAVE"),
            (Key::Minus, "KEY_MINUS"),
            (Key::Period, "KEY_DOT"),
            (Key::Equals, "KEY_EQUAL"),
            (Key::Quote, "KEY_APOSTROPHE"),
            (Key::Num9, "KEY_9"),
            (Key::Insert, "KEY_INSERT"),
            (Key::Delete, "KEY_DELETE"),
        ] {
            assert_eq!(evdev_code(key), Some(c(name)), "{name}");
        }
    }
}
