//! The button table: one row per mouse button with its keys, mode and delay.
//!
//! Columns whose texts are known in advance (button name, mode, delay) get the
//! width of their widest possible text in the current language, so they never
//! cut a word and do not jump when a value changes. Keys is the only open-ended
//! text (a sequence can grow without limit): it takes the space left and is cut
//! with the full text on hover.

use eframe::egui::{self, Color32, Rect, RichText, TextStyle};
use egui_extras::{Column, TableBuilder};
use linmbc_core::keys::Code;
use linmbc_core::profile::{Action, Delay, MAX_COUNT, MAX_DELAY_MS, Mode, Play};

use super::icons;
use super::mapping::button_label;
use super::model::{describe_delay, describe_mode};
use crate::i18n::tr;
use crate::keynames::format_steps;

pub const ROW_ICON: f32 = 32.0;
/// The icon plus a little air.
const ROW_HEIGHT: f32 = ROW_ICON + 8.0;
const HEADER_HEIGHT: f32 = 26.0;
/// Keys never shrinks below this.
const MIN_KEYS_WIDTH: f32 = 140.0;
/// Two small buttons.
const ACTIONS_WIDTH: f32 = 76.0;
/// Air after a measured column's widest text, so columns do not run together.
const GUTTER: f32 = 16.0;

/// One button's row.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    pub code: Code,
    pub action: Option<&'a Action>,
    /// False for the left button in the default profile.
    pub allowed: bool,
}

/// Which text column a drawn label belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Name,
    Keys,
    Mode,
    Delay,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub configure: Option<Code>,
    pub clear: Option<Code>,
    /// Every text drawn and where (lets tests check nothing is cut).
    pub texts: Vec<(Code, Cell, String, Rect)>,
}

/// Every mode text a row can show, the longest repeat count included.
pub fn mode_texts() -> Vec<String> {
    let mut texts = vec![tr("delay.none")];
    for mode in Mode::ALL {
        texts.push(describe_mode(&Action::timed(
            vec![],
            Play::new(mode, MAX_COUNT),
            Delay::default(),
        )));
    }
    texts
}

/// Every shape of delay text, with the largest numbers allowed (a range needs
/// low < high, or it is shown as fixed).
pub fn delay_texts() -> Vec<String> {
    let fixed = Action::timed(vec![], Play::Toggle, Delay::fixed(MAX_DELAY_MS));
    let random = Action::timed(
        vec![],
        Play::Toggle,
        Delay::range(MAX_DELAY_MS - 1, MAX_DELAY_MS),
    );
    vec![
        tr("delay.none"),
        describe_delay(&fixed),
        describe_delay(&random),
    ]
}

fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = TextStyle::Body.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

/// The width of the widest of `texts` (and the column's header), plus the gutter
/// (which also keeps rounding from cutting the last letter).
fn widest(ui: &egui::Ui, header: &str, texts: &[String]) -> f32 {
    texts
        .iter()
        .map(String::as_str)
        .chain([header])
        .map(|t| text_width(ui, t))
        .fold(0.0, f32::max)
        + GUTTER
}

fn header(ui: &mut egui::Ui, key: &str) {
    ui.label(RichText::new(tr(&format!("mapping.col_{key}"))).strong());
}

/// Draw the table; returns what was clicked.
pub fn button_table(ui: &mut egui::Ui, rows: &[Row<'_>]) -> Outcome {
    let mut outcome = Outcome::default();
    let names: Vec<String> = rows.iter().map(|r| button_label(r.code)).collect();
    let name_width = widest(ui, &tr("mapping.col_button"), &names);
    let mode_width = widest(ui, &tr("mapping.col_mode"), &mode_texts());
    let delay_width = widest(ui, &tr("mapping.col_delay"), &delay_texts());
    TableBuilder::new(ui)
        .id_salt("buttons")
        .striped(true)
        .resizable(false)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(ROW_ICON + 4.0))
        .column(Column::exact(name_width))
        .column(Column::remainder().at_least(MIN_KEYS_WIDTH).clip(true))
        .column(Column::exact(mode_width))
        .column(Column::exact(delay_width))
        .column(Column::exact(ACTIONS_WIDTH))
        .header(HEADER_HEIGHT, |mut row| {
            row.col(|_| {});
            row.col(|ui| header(ui, "button"));
            row.col(|ui| header(ui, "keys"));
            row.col(|ui| header(ui, "mode"));
            row.col(|ui| header(ui, "delay"));
            row.col(|_| {});
        })
        .body(|mut body| {
            for (row_data, name) in rows.iter().zip(names) {
                body.row(ROW_HEIGHT, |mut row| {
                    draw_row(&mut row, *row_data, &name, &mut outcome);
                });
            }
        });
    outcome
}

fn draw_row(row: &mut egui_extras::TableRow<'_, '_>, data: Row<'_>, name: &str, out: &mut Outcome) {
    let Row {
        code,
        action,
        allowed,
    } = data;
    let mut double_clicked = false;
    row.col(|ui| {
        double_clicked |= icons::mouse_icon(ui, code, ROW_ICON).double_clicked();
    });
    row.col(|ui| {
        let text = if action.is_some() {
            RichText::new(name).strong()
        } else {
            RichText::new(name)
        };
        let label = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
        double_clicked |= label.double_clicked();
        out.texts
            .push((code, Cell::Name, name.to_owned(), label.rect));
    });
    let [keys, mode, delay] = action.map_or_else(
        || [tr("mapping.none"), tr("delay.none"), tr("delay.none")],
        |a| {
            [
                format_steps(a.steps.as_slice()),
                describe_mode(a),
                describe_delay(a),
            ]
        },
    );
    let quiet = action.is_none();
    for (cell, text) in [(Cell::Keys, keys), (Cell::Mode, mode), (Cell::Delay, delay)] {
        row.col(|ui| {
            let shown = if quiet {
                RichText::new(&text).weak()
            } else {
                RichText::new(&text)
            };
            // only Keys can outgrow its column; the others are sized to fit
            let label = if cell == Cell::Keys {
                ui.add(egui::Label::new(shown).truncate())
                    .on_hover_text(&text)
            } else {
                ui.add(egui::Label::new(shown).extend())
            };
            out.texts.push((code, cell, text.clone(), label.rect));
        });
    }
    row.col(|ui| {
        let gear = ui
            .add_enabled(allowed, egui::Button::new("⚙"))
            .on_hover_text(tr("mapping.configure"))
            .on_disabled_hover_text(tr("mapping.left_blocked"));
        let x = ui
            .add_enabled(action.is_some(), egui::Button::new("✕"))
            .on_hover_text(tr("mapping.clear"));
        // the glyphs are no names for a screen reader
        let label_as = |response: &egui::Response, enabled: bool, key: &'static str| {
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tr(key)));
        };
        label_as(&gear, allowed, "mapping.configure");
        label_as(&x, action.is_some(), "mapping.clear");
        if gear.clicked() || (allowed && double_clicked) {
            out.configure = Some(code);
        }
        if x.clicked() {
            out.clear = Some(code);
        }
    });
}

#[cfg(test)]
mod tests {
    use egui::{Pos2, RawInput, vec2};
    use linmbc_core::keys::code::{BTN_LEFT, BTN_MIDDLE, BTN_SIDE, KEY_1, KEY_E, KEY_R};
    use linmbc_core::profile::Steps;

    use super::*;

    /// Draw the table once in a window `width` wide; what it reported.
    fn draw(width: f32, rows: &[Row<'_>]) -> (Outcome, Vec<(String, f32)>) {
        let ctx = egui::Context::default();
        let mut result = (Outcome::default(), Vec::new());
        for _ in 0..2 {
            // two passes: the table sizes its columns from the first one
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let outcome = button_table(ui, rows);
                let full = outcome
                    .texts
                    .iter()
                    .map(|(_, _, text, _)| (text.clone(), text_width(ui, text)))
                    .collect();
                result = (outcome, full);
            });
            output.textures_delta.clear();
        }
        result
    }

    #[test]
    fn icon_buttons_are_named_for_screen_readers() {
        let action = Action::hold(vec![KEY_1]);
        let rows = [Row {
            code: BTN_SIDE,
            action: Some(&action),
            allowed: true,
        }];
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            button_table(ui, &rows);
        });
        output.textures_delta.clear();
        let labels = super::super::button_labels(&output);
        assert!(labels.contains(&tr("mapping.configure")), "{labels:?}");
        assert!(labels.contains(&tr("mapping.clear")), "{labels:?}");
        assert!(!labels.iter().any(|l| l == "⚙" || l == "✕"), "{labels:?}");
    }

    #[test]
    fn mode_and_delay_texts_are_never_cut() {
        let toggle = Action::timed(vec![KEY_R], Play::Toggle, Delay::range(100, 900));
        let repeat = Action::timed(
            vec![KEY_E],
            Play::new(Mode::Repeat, MAX_COUNT),
            Delay::fixed(2000),
        );
        let rows = [
            Row {
                code: BTN_LEFT,
                action: None,
                allowed: true,
            },
            Row {
                code: BTN_MIDDLE,
                action: Some(&toggle),
                allowed: true,
            },
            Row {
                code: BTN_SIDE,
                action: Some(&repeat),
                allowed: true,
            },
        ];
        // English (the default): tests share the global language, so none switch it
        let (outcome, full) = draw(900.0, &rows);
        for ((_, cell, text, rect), (_, needed)) in outcome.texts.iter().zip(&full) {
            if *cell != Cell::Keys {
                assert!(rect.width() + 0.5 >= *needed, "{cell:?} {text:?} cut");
            }
        }
    }

    #[test]
    fn a_long_key_sequence_is_cut_to_the_space_left() {
        let steps = Steps::new((0..60).map(|_| vec![KEY_1]).collect()).unwrap();
        let long = Action::sequence(steps, Play::Once, Delay::fixed(50));
        let rows = [Row {
            code: BTN_SIDE,
            action: Some(&long),
            allowed: true,
        }];
        let (outcome, full) = draw(900.0, &rows);
        let (index, keys) = outcome
            .texts
            .iter()
            .enumerate()
            .find(|(_, t)| t.1 == Cell::Keys)
            .unwrap();
        assert!(keys.3.right() <= 900.0, "keys ran out of the window");
        assert!(
            keys.3.width() < full[index].1,
            "a sequence this long must be cut"
        );
    }

    #[test]
    fn mode_and_delay_candidates_cover_the_longest_values() {
        assert!(mode_texts().contains(&"Repeat 1000 times".to_owned()));
        assert!(delay_texts().contains(&"59999–60000 ms (random)".to_owned()));
    }
}
