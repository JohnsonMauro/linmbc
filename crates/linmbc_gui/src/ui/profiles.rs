//! The profile list: pick a profile, drag one to reorder, remove one.

use eframe::egui::{self, Rect, RichText};

use super::model::display_name;

/// What the user did in the list this frame.
#[derive(Debug, Default)]
pub struct Outcome {
    pub picked: Option<String>,
    /// `(dragged, dropped on)`.
    pub moved: Option<(String, String)>,
    pub remove: Option<String>,
    /// Where each profile's row was drawn (lets tests point at a row).
    pub name_rects: Vec<(String, Rect)>,
    /// Where each remove button was drawn.
    pub trash_rects: Vec<(String, Rect)>,
}

/// Draw `names` in order. `pinned` (the default profile) cannot be dragged or
/// removed; `active` is shown in bold, `selected` highlighted.
pub fn profile_list(
    ui: &mut egui::Ui,
    names: &[String],
    selected: &str,
    active: &str,
    pinned: &str,
) -> Outcome {
    let mut outcome = Outcome::default();
    for name in names {
        let label = display_name(name);
        let text = if name == active {
            RichText::new(&label).strong()
        } else {
            RichText::new(&label)
        };
        let movable = name != pinned;
        let row = profile_row(ui, &label, text.clone(), name == selected, movable);
        outcome.name_rects.push((name.clone(), row.pick.rect));
        if movable {
            drag_source(ui, &row.pick, name, text);
        }
        if row.pick.clicked() {
            outcome.picked = Some(name.clone());
        }
        if let Some(trash) = row.trash {
            outcome.trash_rects.push((name.clone(), trash.rect));
            if trash.clicked() {
                outcome.remove = Some(name.clone());
            }
        }
        if movable && let Some(dragged) = row.pick.dnd_release_payload::<String>() {
            outcome.moved = Some(((*dragged).clone(), name.clone()));
        }
    }
    outcome
}

/// Space above and below a row's text: rows reach the 24 pt WCAG 2.5.8 asks.
const ROW_PADDING: f32 = 4.0;

struct Row {
    /// The whole row: click to pick, drag to move.
    pick: egui::Response,
    trash: Option<egui::Response>,
}

/// One full-width row: the name, and a remove button on the right when `movable`.
/// The row itself senses click (and drag when movable), so a click anywhere but
/// on the remove button picks it; the button is added after the row, so it wins
/// its own clicks (`hit_test.rs`: the widget added last is on top).
fn profile_row(
    ui: &mut egui::Ui,
    label: &str,
    text: RichText,
    selected: bool,
    movable: bool,
) -> Row {
    let side = ui.spacing().interact_size.y;
    let height = side + 2.0 * ROW_PADDING;
    let sense = if movable {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::click()
    };
    let (rect, pick) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
    pick.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let padding = ui.spacing().button_padding.x;
    let trash_rect = movable.then(|| {
        let center = egui::pos2(rect.right() - padding - side / 2.0, rect.center().y);
        Rect::from_center_size(center, egui::vec2(side + 4.0, side))
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let hovered = pick.contains_pointer() || pick.dragged();
        if let Some(fill) = super::icons::row_fill(visuals, selected, hovered) {
            ui.painter()
                .rect_filled(rect, visuals.widgets.inactive.corner_radius, fill);
        }
        if pick.has_focus() {
            ui.painter().rect_stroke(
                rect,
                visuals.widgets.inactive.corner_radius,
                visuals.selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let right = trash_rect.map_or(rect.right(), |t| t.left()) - padding;
        let galley = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (right - rect.left() - padding).max(0.0),
            egui::TextStyle::Button,
        );
        let pos = egui::pos2(
            rect.left() + padding,
            rect.center().y - galley.size().y / 2.0,
        );
        if galley.elided {
            pick.clone().on_hover_text(label);
        }
        ui.painter()
            .galley(pos, galley, visuals.widgets.inactive.text_color());
    }
    let trash = trash_rect.map(|trash_rect| {
        let trash = ui
            .put(
                trash_rect,
                egui::Button::new(
                    RichText::new("🗑").color(super::icons::error_color(ui.visuals())),
                ),
            )
            .on_hover_text(crate::i18n::tr("profiles.remove"));
        // the glyph is no name for a screen reader
        trash.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, crate::i18n::tr("profiles.remove"))
        });
        trash
    });
    Row { pick, trash }
}

/// Carry `name` as the drag payload while `pick` is dragged, and draw its label
/// at the pointer. egui clears the payload when the button is released.
fn drag_source(ui: &egui::Ui, pick: &egui::Response, name: &str, text: RichText) {
    if pick.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), name.to_owned());
    }
    if pick.hovered() && !pick.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    if pick.dragged()
        && let Some(pointer) = ui.ctx().pointer_interact_pos()
    {
        egui::Area::new(pick.id.with("dragged"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(pointer + egui::vec2(12.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, vec2};

    const PINNED: &str = "Default";

    fn names() -> Vec<String> {
        ["Default", "Diablo4", "Last Epoch"]
            .map(String::from)
            .to_vec()
    }

    /// Runs one frame of the list with `events` and returns what it reported.
    fn frame(ctx: &egui::Context, events: Vec<Event>) -> Outcome {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            events,
            ..RawInput::default()
        };
        let mut outcome = Outcome::default();
        let mut output = ctx.run_ui(input, |ui| {
            outcome = profile_list(ui, &names(), "Default", "", PINNED);
        });
        // No renderer here: drop the font atlas uploads (epaint asserts otherwise).
        output.textures_delta.clear();
        outcome
    }

    fn centre_of(outcome: &Outcome, name: &str) -> Pos2 {
        outcome
            .name_rects
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| r.center())
            .unwrap()
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// Click (press + release, no motion) at `pos`; returns the release frame.
    fn click(ctx: &egui::Context, pos: Pos2) -> Outcome {
        frame(ctx, vec![Event::PointerMoved(pos)]);
        frame(ctx, vec![button(pos, true)]);
        frame(ctx, vec![button(pos, false)])
    }

    #[test]
    fn remove_buttons_are_named_for_screen_readers() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            profile_list(ui, &names(), "Default", "", PINNED);
        });
        output.textures_delta.clear();
        let labels = super::super::button_labels(&output);
        let remove = crate::i18n::tr("profiles.remove");
        assert_eq!(
            labels.iter().filter(|l| **l == remove).count(),
            2,
            "{labels:?}"
        );
        assert!(!labels.iter().any(|l| l.contains('🗑')), "{labels:?}");
    }

    #[test]
    fn remove_buttons_line_up_whatever_the_name_length() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let rights: Vec<f32> = layout.trash_rects.iter().map(|(_, r)| r.right()).collect();
        assert_eq!(rights.len(), 2);
        assert!((rights[0] - rights[1]).abs() < 0.5, "{rights:?}");
    }

    #[test]
    fn clicking_a_movable_profile_picks_it() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let outcome = click(&ctx, centre_of(&layout, "Diablo4"));
        assert_eq!(outcome.picked.as_deref(), Some("Diablo4"));
    }

    fn trash_of<'a>(outcome: &'a Outcome, name: &str) -> &'a Rect {
        outcome
            .trash_rects
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| r)
            .unwrap()
    }

    #[test]
    fn clicking_the_empty_part_of_a_row_picks_it() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let trash = trash_of(&layout, "Diablo4");
        let outcome = click(&ctx, Pos2::new(trash.left() - 30.0, trash.center().y));
        assert_eq!(outcome.picked.as_deref(), Some("Diablo4"));
        let row = centre_of(&layout, PINNED);
        let outcome = click(&ctx, Pos2::new(380.0, row.y));
        assert_eq!(
            outcome.picked.as_deref(),
            Some(PINNED),
            "the pinned row too"
        );
    }

    #[test]
    fn clicking_remove_does_not_pick_the_row() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let outcome = click(&ctx, trash_of(&layout, "Last Epoch").center());
        assert_eq!(outcome.remove.as_deref(), Some("Last Epoch"));
        assert!(outcome.picked.is_none(), "{:?}", outcome.picked);
    }

    #[test]
    fn rows_are_at_least_24_points_tall() {
        // WCAG 2.5.8 target size; egui's default buttons are 20
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        for (name, rect) in &layout.name_rects {
            assert!(rect.height() >= 24.0, "{name}: {}", rect.height());
        }
    }

    #[test]
    fn clicking_the_pinned_profile_picks_it() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let outcome = click(&ctx, centre_of(&layout, PINNED));
        assert_eq!(outcome.picked.as_deref(), Some(PINNED));
    }

    #[test]
    fn dragging_a_profile_onto_another_moves_it() {
        let ctx = egui::Context::default();
        let layout = frame(&ctx, vec![]);
        let from = centre_of(&layout, "Last Epoch");
        let to = centre_of(&layout, "Diablo4");
        frame(&ctx, vec![Event::PointerMoved(from)]);
        frame(&ctx, vec![button(from, true)]);
        let mut outcome = Outcome::default();
        for step in 1..=10 {
            #[allow(clippy::cast_precision_loss)]
            let at = from + (to - from) * (step as f32 / 10.0);
            outcome = frame(&ctx, vec![Event::PointerMoved(at)]);
            assert!(outcome.picked.is_none(), "a drag is not a click");
        }
        outcome.moved = frame(&ctx, vec![button(to, false)]).moved;
        assert_eq!(
            outcome.moved,
            Some(("Last Epoch".to_owned(), "Diablo4".to_owned()))
        );
    }
}
