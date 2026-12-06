//! Dialog for one button's action: which keys, how it runs, the delay.

use eframe::egui::{self, RichText};
use linmbc_core::keys::{Code, name_of};
use linmbc_core::profile::{
    Action, DEFAULT_DELAY_MS, Delay, MAX_COUNT, MAX_DELAY_MS, MIN_TIMED_DELAY_MS, Mode, Play, Steps,
};

use crate::capture::KeyCapture;
use crate::i18n::{tr, tr_with};
use crate::keynames::{KeysError, format_keys, format_steps, key_name, parse_steps};

pub const MODES: [Mode; 4] = [Mode::Hold, Mode::Once, Mode::Toggle, Mode::Repeat];

pub fn button_label(code: Code) -> String {
    tr(&format!("button.{}", name_of(code).unwrap_or("?")))
}

/// Catalog texts may carry a little HTML (written for Qt): plain text for egui.
pub fn plain(html: &str) -> String {
    let text = html.replace("<br>", "\n").replace("<br/>", "\n");
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// What the dialog's inputs hold; drawing reads and writes it.
#[derive(Debug, Clone)]
pub struct MappingForm {
    pub source: Code,
    pub keys: String,
    pub mode: Mode,
    pub count: u32,
    pub random: bool,
    pub fixed_ms: u32,
    pub low_ms: u32,
    pub high_ms: u32,
    pub recording: Option<KeyCapture>,
}

fn ms(value: &mut u32) -> egui::DragValue<'_> {
    egui::DragValue::new(value)
        .range(MIN_TIMED_DELAY_MS..=MAX_DELAY_MS)
        .speed(10.0)
        .suffix(" ms")
}

#[derive(Debug)]
pub enum Outcome {
    Open,
    Cancel,
    Save(Action),
}

impl MappingForm {
    pub fn new(source: Code, action: Option<&Action>) -> Self {
        let delay = action.map_or_else(Delay::default, |a| a.delay);
        let low = delay.low_ms.max(MIN_TIMED_DELAY_MS);
        let count = match action.map(|a| a.play) {
            Some(Play::Repeat(count)) => count.get().max(2),
            _ => 2,
        };
        Self {
            source,
            keys: action.map_or_else(String::new, |a| format_steps(a.steps.as_slice())),
            mode: action.map_or(Mode::Hold, Action::mode),
            count,
            random: delay.is_random(),
            fixed_ms: if delay.is_random() {
                DEFAULT_DELAY_MS
            } else {
                low
            },
            low_ms: low,
            high_ms: delay.high_ms.max(low),
            recording: None,
        }
    }

    /// The action as entered, or `None` when it is not valid yet.
    pub fn result(&self) -> Option<Action> {
        let steps = Steps::new(parse_steps(&self.keys).ok()?)?;
        // a sequence in hold mode would play once anyway: say so in the file
        let mode = if self.mode == Mode::Hold && steps.is_sequence() {
            Mode::Once
        } else {
            self.mode
        };
        let delay = match mode {
            Mode::Hold => Delay::default(),
            _ if self.random && self.low_ms > self.high_ms => return None,
            _ if self.random => Delay::range(self.low_ms, self.high_ms),
            _ => Delay::fixed(self.fixed_ms),
        };
        Some(Action::sequence(steps, Play::new(mode, self.count), delay))
    }

    /// Steps typed so far (several = a sequence), 1 while the field does not parse.
    fn step_count(&self) -> usize {
        parse_steps(&self.keys).map_or(1, |steps| steps.len())
    }

    /// The delay matters for timed modes and for any sequence (gap between steps).
    pub fn delay_enabled(&self) -> bool {
        self.mode != Mode::Hold || self.step_count() > 1
    }

    /// Record replaces the keys, or adds a step when the field ends with ",".
    pub fn start_recording(&mut self) {
        if !self.keys.trim_end().ends_with(',') {
            self.keys.clear();
        }
        self.recording = Some(KeyCapture::default());
    }

    pub fn recorded(&mut self, combo: &[Code]) {
        let typed = format_keys(combo);
        let before = self.keys.trim_end();
        self.keys = if before.is_empty() {
            typed
        } else {
            format!("{before} {typed}")
        };
        self.recording = None;
    }

    pub fn keys_error(&self) -> Option<String> {
        let text = self.keys.trim();
        if text.is_empty() || self.recording.is_some() {
            return None;
        }
        parse_steps(text).err().map(|error| match error {
            KeysError::Empty => tr("dialog.keys_empty"),
            KeysError::Unknown(part) => tr_with("dialog.keys_unknown", &[("part", &part)]),
            KeysError::Repeated { key, keys } => {
                let steps: Vec<String> = keys.into_iter().map(key_name).collect();
                tr_with(
                    "dialog.keys_repeated",
                    &[("key", &key_name(key)), ("steps", &steps.join(", "))],
                )
            }
        })
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        let mut outcome = Outcome::Open;
        let title = tr_with("dialog.title", &[("button", &button_label(self.source))]);
        let modal = egui::Modal::new(egui::Id::unique(("mapping", self.source))).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(title);
            ui.add_space(6.0);
            self.keys_row(ui);
            ui.add_space(6.0);
            self.modes(ui);
            ui.add_space(6.0);
            self.delay(ui);
            if self.result().is_some_and(|a| a.sends_several_inputs()) {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("⚠ {}", tr("dialog.tos_warning"))).strong());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let result = self.result();
                if ui
                    .add_enabled(result.is_some(), egui::Button::new(tr("dialog.ok")))
                    .clicked()
                    && let Some(action) = result
                {
                    outcome = Outcome::Save(action);
                }
                if ui.button(tr("dialog.cancel")).clicked() {
                    outcome = Outcome::Cancel;
                }
            });
        });
        if modal.should_close() && self.recording.is_none() && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Cancel;
        }
        outcome
    }

    fn keys_row(&mut self, ui: &mut egui::Ui) {
        if let Some(capture) = self.recording.as_mut() {
            let (modifiers, keys) = ui.input(|i| {
                let keys: Vec<_> = i
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key,
                            physical_key,
                            pressed,
                            repeat,
                            ..
                        } => Some((physical_key.unwrap_or(*key), *pressed, *repeat)),
                        _ => None,
                    })
                    .collect();
                (i.modifiers, keys)
            });
            if let Some(combo) = capture.frame(modifiers, &keys) {
                self.recorded(&combo);
            }
            // keep Tab/Esc from moving the focus or closing the dialog while recording
            ui.input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Key { .. }));
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr("dialog.keys"));
            let hint = if self.recording.is_some() {
                tr("dialog.recording")
            } else {
                tr("dialog.keys_placeholder")
            };
            let edit = egui::TextEdit::singleline(&mut self.keys)
                .hint_text(hint)
                .desired_width(260.0);
            ui.add_enabled(self.recording.is_none(), edit);
            if ui.button(tr("dialog.record")).clicked() {
                self.start_recording();
            }
            ui.label(RichText::new("?").strong())
                .on_hover_text(plain(&tr("dialog.keys_help")));
        });
        if let Some(error) = self.keys_error() {
            ui.colored_label(super::icons::error_color(ui.visuals()), error);
        }
    }

    fn modes(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("dialog.mode"));
        for mode in MODES {
            ui.horizontal(|ui| {
                let label = tr(&format!("mode.{}_label", mode.as_str()));
                ui.radio_value(&mut self.mode, mode, label);
                if mode == Mode::Repeat {
                    let count = egui::DragValue::new(&mut self.count).range(2..=MAX_COUNT);
                    ui.add_enabled(self.mode == Mode::Repeat, count);
                    ui.label(tr("dialog.count"));
                }
            });
        }
    }

    fn delay(&mut self, ui: &mut egui::Ui) {
        let timed = self.delay_enabled();
        ui.add_enabled_ui(timed, |ui| {
            ui.label(tr("dialog.delay"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.random, false, tr("dialog.delay_fixed"));
                ui.add_enabled(!self.random, ms(&mut self.fixed_ms));
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.random, true, tr("dialog.delay_random"));
                ui.add_enabled(self.random, ms(&mut self.low_ms));
                ui.label(tr("dialog.delay_and"));
                ui.add_enabled(self.random, ms(&mut self.high_ms));
            });
        });
        if timed {
            let hint = if self.step_count() > 1 {
                "dialog.delay_hint_steps"
            } else if self.mode == Mode::Once {
                "dialog.delay_hint_once"
            } else {
                "dialog.delay_hint_loop"
            };
            ui.label(tr(hint));
        }
    }
}

#[cfg(test)]
mod tests {
    use linmbc_core::keys::code::{BTN_SIDE, KEY_1, KEY_2, KEY_E, KEY_LEFTCTRL, KEY_Q, KEY_R};

    use super::*;

    #[test]
    fn new_form_shows_an_existing_action() {
        let action = Action::timed(
            vec![KEY_LEFTCTRL, KEY_2],
            Play::new(Mode::Repeat, 5),
            Delay::range(100, 900),
        );
        let form = MappingForm::new(BTN_SIDE, Some(&action));
        assert_eq!(form.keys, "Ctrl+2");
        assert_eq!(
            (form.mode, form.count, form.random),
            (Mode::Repeat, 5, true)
        );
        assert_eq!((form.low_ms, form.high_ms), (100, 900));
        assert_eq!(form.result(), Some(action));
    }

    #[test]
    fn hold_ignores_the_delay_and_repeat_keeps_its_count() {
        let mut form = MappingForm::new(BTN_SIDE, None);
        form.keys = "1".into();
        assert_eq!(form.result(), Some(Action::hold(vec![KEY_1])));
        form.mode = Mode::Repeat;
        form.count = 3;
        form.fixed_ms = 120;
        assert_eq!(
            form.result(),
            Some(Action::timed(
                vec![KEY_1],
                Play::new(Mode::Repeat, 3),
                Delay::fixed(120)
            ))
        );
    }

    #[test]
    fn invalid_keys_or_a_reversed_range_give_no_action() {
        let mut form = MappingForm::new(BTN_SIDE, None);
        assert_eq!(form.result(), None);
        form.keys = "Ctrl+e!".into();
        assert!(form.keys_error().is_some());
        // keys joined with + are pressed together: the error shows the sequence
        form.keys = "t+e+s+t".into();
        let error = form.keys_error().unwrap();
        assert!(
            error.starts_with("T ") && error.ends_with("T, E, S, T"),
            "{error}"
        );
        form.keys = "1".into();
        form.mode = Mode::Toggle;
        form.random = true;
        form.low_ms = 900;
        form.high_ms = 100;
        assert_eq!(form.result(), None);
    }

    #[test]
    fn a_sequence_is_saved_with_its_delay_and_never_as_a_plain_hold() {
        let mut form = MappingForm::new(BTN_SIDE, None);
        form.keys = "1, Ctrl+2".into();
        form.fixed_ms = 150;
        let steps = vec![vec![KEY_1], vec![KEY_LEFTCTRL, KEY_2]];
        // hold has no meaning for a sequence: it plays once per click
        assert_eq!(
            form.result(),
            Some(Action::sequence(
                Steps::new(steps.clone()).unwrap(),
                Play::Once,
                Delay::fixed(150)
            ))
        );
        assert!(form.delay_enabled());
        form.mode = Mode::Toggle;
        let action = form.result().unwrap();
        assert_eq!(action.steps.as_slice(), steps);
        assert_eq!(MappingForm::new(BTN_SIDE, Some(&action)).keys, "1, Ctrl+2");
    }

    #[test]
    fn typed_letters_play_one_after_another_and_plus_keeps_them_together() {
        let mut form = MappingForm::new(BTN_SIDE, None);
        form.keys = "erq".into();
        form.fixed_ms = 80;
        assert_eq!(form.keys_error(), None);
        let action = form.result().unwrap();
        assert_eq!(action.steps.as_slice(), [[KEY_E], [KEY_R], [KEY_Q]]);
        assert_eq!((action.play, action.delay), (Play::Once, Delay::fixed(80)));
        assert_eq!(MappingForm::new(BTN_SIDE, Some(&action)).keys, "erq");
        // a profile with the three pressed together still shows (and saves) that way
        let together = Action::hold(vec![KEY_E, KEY_R, KEY_Q]);
        let form = MappingForm::new(BTN_SIDE, Some(&together));
        assert_eq!(form.keys, "E+R+Q");
        assert_eq!(form.result(), Some(together));
    }

    #[test]
    fn record_after_a_comma_adds_a_step() {
        let mut form = MappingForm::new(BTN_SIDE, None);
        form.keys = "1,".into();
        form.start_recording();
        form.recorded(&[KEY_LEFTCTRL, KEY_2]);
        assert_eq!(form.keys, "1, Ctrl+2");
        form.start_recording(); // no trailing comma: replaces
        form.recorded(&[KEY_2]);
        assert_eq!(form.keys, "2");
    }

    #[test]
    fn every_button_the_daemon_lists_has_a_label_in_every_language() {
        for code in (0x100..=0x109).chain(0x110..=0x117) {
            let key = format!("button.{}", name_of(code).unwrap());
            for (language, _, _) in crate::i18n::LANGUAGES {
                assert_ne!(crate::i18n::tr_in(language, &key), key, "{language} {key}");
            }
        }
    }

    #[test]
    fn help_text_loses_its_markup() {
        assert_eq!(
            plain("<b>What</b><br>• <code>E</code> &amp; F1"),
            "What\n• E & F1"
        );
    }
}
