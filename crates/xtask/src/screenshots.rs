//! The website's app screenshots: the main window and the button dialog, one
//! PNG pair per language (`main-<lang>.png`, `mapping-<lang>.png`).
//!
//! Rendered headless with `egui_kittest` on wgpu, against a detached client and
//! throwaway profiles, so no real device, game, path or log line ends up in a
//! picture. Dark theme, 1 pixel per point, 1100×430 (the window's default
//! width, at which the button table fits every language). CJK text comes from the system fonts, as in the real window
//! (`egui_system_font_provider`, what eframe installs); a missing glyph panics.

use std::path::Path;
use std::sync::Arc;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use linmbc_core::keys::Code;
use linmbc_core::keys::code::{BTN_EXTRA, BTN_MIDDLE, BTN_SIDE, KEY_2, KEY_LEFTCTRL, KEY_Q, KEY_R};
use linmbc_core::profile::{Action, Delay, Mode, Play, Profile};
use linmbc_gui::client::{Client, DaemonState, Event, ProfileSummary};
use linmbc_gui::i18n;
use linmbc_gui::settings::GuiSettings;
use linmbc_gui::store::ProfileStore;
use linmbc_gui::ui::LinmbcApp;
use linmbc_gui::ui::mapping::MappingForm;

const MAIN_SIZE: [f32; 2] = [1100.0, 430.0];
const BUTTONS: [&str; 5] = [
    "BTN_LEFT",
    "BTN_RIGHT",
    "BTN_MIDDLE",
    "BTN_SIDE",
    "BTN_EXTRA",
];
/// Generic window class and mouse: no real game id or mouse model in a picture.
const WINDOW: &str = "steam_app_…";
const MOUSE: &str = "Gaming Mouse";
/// The dialog's button.
const DIALOG_BUTTON: Code = BTN_EXTRA;

/// Two generic game profiles per language.
fn game_names(language: &str) -> (&'static str, &'static str) {
    match language {
        "pt_BR" => ("Jogo A", "Jogo B"),
        "es" => ("Juego A", "Juego B"),
        "fr" => ("Jeu A", "Jeu B"),
        "de" => ("Spiel A", "Spiel B"),
        "ru" => ("Игра A", "Игра B"),
        "pl" => ("Gra A", "Gra B"),
        "ja" => ("ゲーム A", "ゲーム B"),
        "ko" => ("게임 A", "게임 B"),
        "zh_CN" => ("游戏 A", "游戏 B"),
        _ => ("Game A", "Game B"),
    }
}

/// The front side button's loop: Ctrl+2 every 80–140 ms (the website's example).
fn loop_action() -> Action {
    Action::timed(
        vec![KEY_LEFTCTRL, KEY_2],
        Play::Toggle,
        Delay::range(80, 140),
    )
}

fn profiles(game: &str, other: &str) -> [Profile; 3] {
    let named = |name: &str| Profile {
        name: name.to_owned(),
        matches: vec![WINDOW.to_owned()],
        ..Profile::default()
    };
    let mut playing = named(game);
    playing.buttons.insert(BTN_SIDE, Action::hold(vec![KEY_Q]));
    playing.buttons.insert(BTN_EXTRA, loop_action());
    playing.buttons.insert(
        BTN_MIDDLE,
        Action::timed(vec![KEY_R], Play::new(Mode::Repeat, 3), Delay::fixed(50)),
    );
    let default = Profile {
        name: "Default".to_owned(),
        ..Profile::default()
    };
    [default, playing, named(other)]
}

fn state(game: &str, profiles: &[Profile]) -> DaemonState {
    DaemonState {
        enabled: true,
        default_profile: "Default".to_owned(),
        active_profile: game.to_owned(),
        window_class: WINDOW.to_owned(),
        profiles: profiles
            .iter()
            .map(|p| ProfileSummary {
                name: p.name.clone(),
                matches: p.matches.clone(),
            })
            .collect(),
        mice: vec![MOUSE.to_owned()],
        buttons: BUTTONS.map(String::from).to_vec(),
        ..DaemonState::default()
    }
}

/// System fonts for the scripts egui's own fonts lack, and the flag loader.
fn setup(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
    ctx.add_font_provider(Arc::new(
        egui_system_font_provider::SystemFontProvider::new(),
    ));
}

fn builder<State>() -> egui_kittest::HarnessBuilder<State> {
    Harness::<State>::builder()
        .with_pixels_per_point(1.0)
        .with_theme(egui::Theme::Dark)
        .with_render_cursor(false)
        // a picture, not a test: the window's own accessibility is tested elsewhere
        .with_accessibility_check(false)
        .with_context_setup(setup)
        .wgpu()
}

fn save(image: &image::RgbaImage, path: &Path) -> Result<(), String> {
    image
        .save(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn main_window(language: &str, out: &Path) -> Result<(), String> {
    let (game, other) = game_names(language);
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let store = ProfileStore::new(dir.path().join("profiles"));
    std::fs::create_dir_all(store.directory()).map_err(|e| e.to_string())?;
    let profiles = profiles(game, other);
    for profile in &profiles {
        store.save(profile, None)?;
    }
    let settings = GuiSettings {
        language: language.to_owned(),
        profile_order: Vec::new(),
    };
    let (client, _requests, events) = Client::detached();
    for event in [Event::Available(true), Event::State(state(game, &profiles))] {
        events.send(event).map_err(|e| e.to_string())?;
    }
    let settings_path = dir.path().join("gui.toml");
    let mut harness = builder()
        .with_size(MAIN_SIZE)
        .build_eframe(|_| LinmbcApp::new(client, store, settings, settings_path));
    harness.run();
    harness.get_by_label(game).click();
    harness.run();
    // every row's clear button must be in the picture (long languages pushed it out)
    let clear = i18n::tr("mapping.clear");
    for node in harness.get_all_by_label(&clear) {
        if node.rect().right() > MAIN_SIZE[0] {
            return Err(format!(
                "{language}: the button table is wider than the window"
            ));
        }
    }
    save(
        &harness.render()?,
        &out.join(format!("main-{language}.png")),
    )
}

fn mapping_dialog(language: &str, out: &Path) -> Result<(), String> {
    let mut form = MappingForm::new(DIALOG_BUTTON, Some(&loop_action()));
    let mut harness = builder().with_size([980.0, 700.0]).build_ui(move |ui| {
        form.show(ui.ctx());
    });
    harness.run();
    // the dialog's own rect: its Modal area (id from `MappingForm::show`)
    let id = egui::Id::unique(("mapping", DIALOG_BUTTON));
    let rect = harness
        .ctx
        .memory(|m| m.area_rect(id))
        .ok_or("the button dialog was not drawn")?;
    let image = harness.render()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let [x, y, w, h] =
        [rect.left(), rect.top(), rect.width(), rect.height()].map(|v| v.round() as u32);
    let cropped = image::imageops::crop_imm(&image, x, y, w, h).to_image();
    save(&cropped, &out.join(format!("mapping-{language}.png")))
}

/// Write every language's pair into `out`.
pub fn run(args: &[String]) -> Result<String, String> {
    let [out] = args else {
        return Err("usage: cargo xtask screenshots <dir>".to_owned());
    };
    let out = Path::new(out);
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for (language, _, _) in i18n::LANGUAGES {
        i18n::set_language(language);
        main_window(language, out)?;
        mapping_dialog(language, out)?;
    }
    Ok(format!(
        "wrote main-<lang>.png and mapping-<lang>.png for {} languages to {}",
        i18n::LANGUAGES.len(),
        out.display()
    ))
}
