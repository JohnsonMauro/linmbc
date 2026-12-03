---
name: egui-styling
description: Use before changing how the LinMBC window looks — any colour, RichText, highlight, icon, spacing, font or painter-drawn shape in crates/linmbc_gui (ui/mod.rs, ui/icons.rs, ui/profiles.rs, ui/mapping.rs, ui/game.rs) — and when reviewing the window for contrast or accessibility. Covers the default egui theme that follows the desktop's light/dark setting, the colours hard-coded today and their measured contrast, focus visuals, grid alignment traps, painted icons, the WCAG contrast test in ui/icons.rs, and how to measure layout without a screenshot (the user may be playing). For behaviour, state, dialogs and tests load egui-app.
---

# How the LinMBC window looks

egui/eframe are pinned to `=0.37.0` (`crates/linmbc_gui/Cargo.toml`). egui changes
its style API between minors: every egui fact here was read in the installed
`egui-0.37.0` source on 2026-12-01; re-read it when the pin moves.

## The model, and what this window does with it

egui has no stylesheet. Every widget reads one `egui::Style` each frame:
`style.spacing` (`item_spacing`, `button_padding`, `interact_size`…),
`style.text_styles` (`TextStyle → FontId`), and `style.visuals` (backgrounds such
as `panel_fill`/`window_fill`, `selection`, and `visuals.widgets` with one
`WidgetVisuals` per state: `noninteractive`, `inactive`, `hovered`, `active`,
`open`).

This window sets **no** style: no `set_theme`, `set_visuals` or `set_style` anywhere
in `crates/linmbc_gui`. So:

- `ThemePreference` keeps its default, `System`: the window follows KDE's light or
  dark setting. Every colour must work on `Visuals::dark()` **and**
  `Visuals::light()`.
- Emphasis goes through `RichText` and theme-aware helpers, not colours:
  `.strong()` (active profile, configured button, state label), `ui.weak(..)`
  (hints), `.small()`, `ui.heading(..)`, `ui.monospace(..)` (log).
- Panel and dialog backgrounds: `panel_fill` (gray 27 dark / 248 light);
  `Modal` uses `Frame::popup`, i.e. `window_fill` (same values). Text fields use
  `extreme_bg_color` (gray 10 / 255).

If a real theme is ever added, build it once at start from named tokens and set it
for both themes (`ctx.set_style_of(Theme::Dark, ..)` and `Theme::Light`, or
`all_styles_mut`); `ctx.set_visuals` alone edits only the current theme.

## Colours hard-coded today

| Where | Colour | Use | Contrast (dark / light) |
|---|---|---|---|
| `ui/icons.rs` `error_color()` | `#e06c75` dark, `#b02a37` light | error text in `ui/mapping.rs` and `ui/game.rs`, 🗑 in `ui/profiles.rs` | 5.39 / 6.1 |
| `ui/icons.rs` `row_fill()` | `selection.bg_fill` at 35 % opacity (selected), `hovered.weak_bg_fill` at 50 % (hover) | profile row background (user, 2026-12-02: selection shown by a translucent fill) | row text (`inactive` 215 / `strong`) ≥ 4.5:1 on it, both themes |
| `ui/icons.rs` `lit_color()` | `selection.stroke.color` | lit button in the mouse icons | 12.41 / 7.81 |

Both are asserted in the `ui/icons.rs` tests (`error_color` ≥ 4.5:1 on panel and
window fill, `lit_color` ≥ 3:1). The single red was `#e06c75` until 2026-12-01: 3.01:1
on the light theme, below 4.5:1 for text. egui's own `visuals.error_fg_color`
(`#ff0000`) fails too: 4.31 dark / 3.76 light. A new colour goes through one named
function, picked per theme (`visuals.dark_mode`), with its pair added to the test.

## Pitfalls

| What | Why | Do |
|---|---|---|
| A highlight in `visuals.selection.bg_fill` is hard to see | against `panel_fill` it is 2.33:1 (dark) and 1.55:1 (light), below the 3:1 a meaningful graphic needs | use `visuals.selection.stroke.color` (12.41:1 / 7.81:1), as `icons::lit_color` does, and keep it in the test |
| Keyboard focus looks like a press | `Widgets::style()` gives a focused widget the `active` visuals (`style.rs`, `has_focus()` next to `is_pointer_button_down_on()`) | a custom style must give `active` an outline strong enough to read as focus |
| Buttons are 20 pt tall | default `spacing.interact_size` is `vec2(40.0, 20.0)`; WCAG 2.5.8 asks 24 px targets | the window uses the default today; a style change would set `interact_size.y = 24.0` |
| Icon and name in a `Grid` row hang below the other cells | a nested `ui.horizontal` is laid out `interact_size.y` tall and the grid centres that short rect; a 32 pt icon overflows downwards | one grid cell per widget, as `button_table` in `ui/mod.rs` does (icon cell, name cell, then the texts) |
| `ui.horizontal(..).response.double_clicked()` is never true | the scope senses hover only | give the widgets inside a click sense (`Label::new(t).sense(Sense::click())`, `allocate_exact_size(.., Sense::click())`) and OR their responses |
| A glyph draws as a box | the fonts lack it | egui's default fonts stay as fallbacks; eframe's `system_fonts` feature loads a system font for missing characters (CJK works). Check a new symbol headless: one `ctx.run_ui` pass (clear its `textures_delta`), then `ctx.fonts_mut(\|f\| f.has_glyphs(&font_id, "⚙"))` — egui's fonts only, eframe's system fallback is not loaded in a test |
| Deprecated in 0.37 | `Ui::id()`, `Id::new`, `TopBottomPanel`/`show_inside` | `Ui::scope_id`, `Id::unique`, `egui::Panel::top/bottom/left(id).show(ui, ..)` |

## Local overrides

- `ui.scope(|ui| { ui.visuals_mut().widgets.inactive = ..; .. })` restyles only what
  is drawn inside the scope — for one kind of button without touching the rest.
- `Button::selectable(selected, text)` draws a frame only when selected
  (`frame_when_inactive(selected)`); the game list uses it. The profile list paints
  its own full-width rows (`profiles::profile_row`, fill from `icons::row_fill`).
- `Button::new(..).frame_when_inactive(false)` shows a frame only on hover/press.
- `egui::Frame::new().fill(..).stroke(..).corner_radius(..).inner_margin(..)` for a
  box; a frame has one border colour, so extras (an accent bar on one edge) are
  painted afterwards on `frame.show(..).response.rect`.
- A background under rows whose height is known only afterwards:
  `let idx = ui.painter().add(Shape::Noop)` before them, `ui.painter().set(idx, ..)`
  after; the shape lands underneath.

## Painted icons

`ui/icons.rs` draws the mouse with one button lit, the model for any painted
widget here:

- `allocate_exact_size(Vec2::splat(size), Sense::click())` (it senses clicks so a
  double click opens the mapping), return early when `!ui.is_rect_visible(rect)`,
  paint with `ui.painter_at(rect)`.
- Geometry on a fixed 24×24 grid (`GRID`), scaled by `rect.width() / GRID`; corner
  radii scaled too (`scaled`).
- Colours from the theme only: outline `visuals.text_color().gamma_multiply(0.7)`,
  lit part `lit_color(visuals)` = `visuals.selection.stroke.color`.
- An icon-only button needs words for screen readers:
  `response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label))` plus
  `on_hover_text(label)` (egui-app §Accessibility: how the icon-only buttons do it and how it is tested).

## Fonts

No font is embedded: egui's built-in fonts (their licences ship in
`packaging/licenses/egui-fonts/`) plus eframe's system-font fallback. Embedding one
means `FontDefinitions::default()`, the new `FontData::from_static(include_bytes!(..))`
at the front of the family and egui's defaults kept behind it, `ctx.set_fonts` once
at start (it rebuilds the atlas), and its licence added to the package.

## Contrast as a test

`ui::contrast` (`#[cfg(test)]` in `ui/mod.rs`) holds the WCAG 2.x
relative-luminance formula; the `ui/icons.rs` tests use it, e.g.
`lit_button_stands_out_from_the_panel_in_both_themes`, which loops over
`Visuals::dark()` and `Visuals::light()`. Every colour that carries meaning gets a
pair there: text ≥ 4.5:1 on each surface it can sit on (`panel_fill`,
`window_fill` for dialogs, `extreme_bg_color` for fields), graphics and outlines
≥ 3:1. A translucent fill is checked on `panel_fill.blend(fill)`. Prove a new
assertion by planting a failing colour once (egui's dark button text is gray 215,
readable even on opaque `selection.bg_fill`: making the fill opaque does not fail
the row test, a light fill does).

## Measuring layout without a screenshot

The window must not be started or captured while the user may be playing (it takes
the game's focus). Layout questions — is the icon centred with the name, did a cell
move — are answered headless: have the drawing function return the rects it drew
(as `profiles::Outcome::name_rects` does), run it on a bare `egui::Context` with
`ctx.run_ui(RawInput { screen_rect: Some(..), .. }, ..)`, clear
`output.textures_delta`, and assert on the rects (centres within 1 pt). Recipe in
egui-app §Tests without a window.

Looking at the real window is a last step, done only after asking the user, never
by eyeballing a fix into place.
