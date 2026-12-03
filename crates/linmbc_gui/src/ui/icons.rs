//! Mouse icons with one button lit, drawn in the theme's colours.
//!
//! Same 24x24 geometry as the Qt version: top of the mouse = where the cable is;
//! the thumb rests on the left side.

use eframe::egui::{self, CornerRadius, Rect, Sense, Stroke, StrokeKind, Vec2};
use linmbc_core::keys::Code;

const GRID: f32 = 24.0;
const BODY: [f32; 4] = [7.0, 2.0, 11.0, 20.0]; // x, y, w, h
const SPLIT_Y: f32 = 10.0;
const MID_X: f32 = 12.5;
const WHEEL: [f32; 4] = [11.0, 3.8, 3.0, 4.4];
const SIDE_FRONT: [f32; 4] = [4.2, 9.5, 2.3, 3.2];
const SIDE_REAR: [f32; 4] = [4.2, 13.5, 2.3, 3.2];
const RIGHT_UPPER: [f32; 4] = [18.5, 9.5, 2.3, 3.2];
const RIGHT_LOWER: [f32; 4] = [18.5, 13.5, 2.3, 3.2];
const TASK_DOT: [f32; 4] = [11.3, 11.5, 2.4, 2.4];

/// Where a button sits on the grid, and the corner radii of its shape.
fn area(code: Code) -> Option<([f32; 4], CornerRadius)> {
    let round = |r: u8| CornerRadius::same(r);
    let half_w = BODY[2] / 2.0;
    let top_h = SPLIT_Y - BODY[1];
    Some(match code {
        0x110 => (
            [BODY[0], BODY[1], half_w, top_h],
            CornerRadius {
                nw: 5,
                ..Default::default()
            },
        ),
        0x111 => (
            [MID_X, BODY[1], half_w, top_h],
            CornerRadius {
                ne: 5,
                ..Default::default()
            },
        ),
        0x112 => (WHEEL, round(1)),
        0x113 => (SIDE_REAR, round(1)),
        0x114 => (SIDE_FRONT, round(1)),
        0x115 => (RIGHT_UPPER, round(1)),
        0x116 => (RIGHT_LOWER, round(1)),
        0x117 => (TASK_DOT, round(2)),
        _ => return None,
    })
}

/// Fill of the lit button: the theme's text-on-selection colour. The selection
/// background (what the Qt version used) is 2.3:1 on the dark panel and 1.6:1 on
/// the light one, below the 3:1 a meaningful graphic needs.
fn lit_color(visuals: &egui::Visuals) -> egui::Color32 {
    visuals.selection.stroke.color
}

/// Red for error text and the remove icon, per theme: #e06c75 is 5.4:1 on the
/// dark panel but 3.0:1 on the light one; #b02a37 is 6.1:1 there. egui's own
/// `error_fg_color` fails both (4.3 / 3.8).
/// Opacity of the selection colour behind the selected profile row.
const SELECTED_ROW_ALPHA: f32 = 0.35;

/// Background of a list row: the selection colour made translucent when
/// selected, a light tint while hovered, none otherwise.
pub fn row_fill(visuals: &egui::Visuals, selected: bool, hovered: bool) -> Option<egui::Color32> {
    if selected {
        Some(visuals.selection.bg_fill.gamma_multiply(SELECTED_ROW_ALPHA))
    } else if hovered {
        Some(visuals.widgets.hovered.weak_bg_fill.gamma_multiply(0.5))
    } else {
        None
    }
}

pub fn error_color(visuals: &egui::Visuals) -> egui::Color32 {
    if visuals.dark_mode {
        egui::Color32::from_rgb(0xe0, 0x6c, 0x75)
    } else {
        egui::Color32::from_rgb(0xb0, 0x2a, 0x37)
    }
}

fn to_screen(rect: Rect, [x, y, w, h]: [f32; 4]) -> Rect {
    let scale = rect.width() / GRID;
    Rect::from_min_size(rect.min + Vec2::new(x, y) * scale, Vec2::new(w, h) * scale)
}

/// Paint the mouse with `lit` highlighted, in a square of `size` points.
/// Senses clicks so a double click on the icon can open the button's mapping.
pub fn mouse_icon(ui: &mut egui::Ui, lit: Code, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals();
    let line = Stroke::new(
        (size / GRID).max(1.0),
        visuals.text_color().gamma_multiply(0.7),
    );
    let accent = lit_color(visuals);
    let painter = ui.painter_at(rect);
    let scale = rect.width() / GRID;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let body_radius = CornerRadius::same((5.5 * scale).round() as u8);

    if let Some((shape, radius)) = area(lit) {
        let radius = scaled(radius, scale);
        painter.rect_filled(to_screen(rect, shape), radius, accent);
    }
    painter.rect_stroke(to_screen(rect, BODY), body_radius, line, StrokeKind::Inside);
    let at = |x: f32, y: f32| rect.min + Vec2::new(x, y) * scale;
    painter.line_segment([at(BODY[0], SPLIT_Y), at(BODY[0] + BODY[2], SPLIT_Y)], line);
    painter.line_segment([at(MID_X, BODY[1]), at(MID_X, WHEEL[1])], line);
    painter.line_segment([at(MID_X, WHEEL[1] + WHEEL[3]), at(MID_X, SPLIT_Y)], line);
    for (shape, code) in [(WHEEL, 0x112), (SIDE_FRONT, 0x114), (SIDE_REAR, 0x113)] {
        if code != lit {
            painter.rect_stroke(
                to_screen(rect, shape),
                CornerRadius::same(1),
                line,
                StrokeKind::Inside,
            );
        }
    }
    // Forward/Back/Task exist on few mice: drawn only when they are the lit one.
    response
}

fn scaled(radius: CornerRadius, scale: f32) -> CornerRadius {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = |r: u8| (f32::from(r) * scale).round() as u8;
    CornerRadius {
        nw: s(radius.nw),
        ne: s(radius.ne),
        sw: s(radius.sw),
        se: s(radius.se),
    }
}

#[cfg(test)]
mod tests {
    use super::super::contrast;
    use super::*;

    #[test]
    fn every_mouse_button_has_an_area_inside_the_grid() {
        for code in 0x110..=0x117 {
            let ([x, y, w, h], _) = area(code).unwrap();
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= GRID && y + h <= GRID,
                "{code:#x}"
            );
        }
        assert!(area(0x100).is_none());
    }

    #[test]
    fn lit_button_stands_out_from_the_panel_in_both_themes() {
        // WCAG 1.4.11: a graphical part that carries meaning needs 3:1.
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let ratio = contrast(lit_color(&visuals), visuals.panel_fill);
            assert!(
                ratio >= 3.0,
                "dark_mode={} ratio={ratio}",
                visuals.dark_mode
            );
        }
    }

    #[test]
    fn error_red_is_readable_as_text_in_both_themes() {
        // WCAG 1.4.3: text needs 4.5:1, on panels and in dialogs (window fill)
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            for surface in [visuals.panel_fill, visuals.window_fill] {
                let ratio = contrast(error_color(&visuals), surface);
                assert!(
                    ratio >= 4.5,
                    "dark_mode={} ratio={ratio}",
                    visuals.dark_mode
                );
            }
        }
    }

    #[test]
    fn row_text_stays_readable_on_selected_and_hovered_rows() {
        // WCAG 1.4.3 (4.5:1) for the row text, normal and strong (active profile)
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            for (selected, hovered) in [(true, false), (true, true), (false, true)] {
                let fill = row_fill(&visuals, selected, hovered).unwrap();
                let background = visuals.panel_fill.blend(fill);
                for text in [
                    visuals.widgets.inactive.text_color(),
                    visuals.strong_text_color(),
                ] {
                    let ratio = contrast(text, background);
                    assert!(
                        ratio >= 4.5,
                        "dark_mode={} selected={selected} hovered={hovered} ratio={ratio}",
                        visuals.dark_mode
                    );
                }
            }
        }
    }

    #[test]
    fn selected_row_is_tinted_and_an_idle_row_is_not() {
        let visuals = egui::Visuals::dark();
        assert_eq!(row_fill(&visuals, false, false), None);
        let fill = row_fill(&visuals, true, false).unwrap();
        assert!(fill.a() > 0 && fill.a() < 255, "translucent: {fill:?}");
    }

    #[test]
    fn halves_split_the_body_at_the_middle() {
        let (left, _) = area(0x110).unwrap();
        let (right, _) = area(0x111).unwrap();
        assert!((left[0] + left[2] - right[0]).abs() < f32::EPSILON);
        assert!((right[0] + right[2] - (BODY[0] + BODY[2])).abs() < f32::EPSILON);
    }
}
