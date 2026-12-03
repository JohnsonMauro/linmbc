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
    /// Where each profile's name was drawn (lets tests point at a row).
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
            RichText::new(label).strong()
        } else {
            RichText::new(label)
        };
        let movable = name != pinned;
        let row = ui.horizontal(|ui| {
            // One widget senses both: `Ui::dnd_drag_source` lays a drag-only
            // area over its contents, and egui gives a click on a drag-only top
            // widget to nobody (`hit_test.rs`, 0.37) — the name could not be picked.
            let sense = if movable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::click()
            };
            let pick =
                ui.add(egui::Button::selectable(name == selected, text.clone()).sense(sense));
            outcome.name_rects.push((name.clone(), pick.rect));
            if movable {
                drag_source(ui, &pick, name, text);
            }
            if pick.clicked() {
                outcome.picked = Some(name.clone());
            }
            if movable {
                // pinned to the right edge, so every row's trash lines up
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let trash = ui
                        .add(egui::Button::new(
                            RichText::new("🗑").color(super::icons::error_color(ui.visuals())),
                        ))
                        .on_hover_text(crate::i18n::tr("profiles.remove"));
                    outcome.trash_rects.push((name.clone(), trash.rect));
                    if trash.clicked() {
                        outcome.remove = Some(name.clone());
                    }
                });
            }
        });
        if movable && let Some(dragged) = row.response.dnd_release_payload::<String>() {
            outcome.moved = Some(((*dragged).clone(), name.clone()));
        }
    }
    outcome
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
