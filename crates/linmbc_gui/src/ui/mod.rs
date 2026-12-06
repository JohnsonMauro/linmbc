//! The main window: on/off, profiles, one row per mouse button, log.

pub mod buttons;
pub mod game;
pub mod icons;
pub mod mapping;
pub mod model;
pub mod profiles;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, IntoAtoms, RichText};
use linmbc_core::keys::Code;
use linmbc_core::profile::{Action, Profile};

use crate::client::{Client, Request};
use crate::games::{
    Game, installed_lutris_games, installed_steam_games, lutris_roots, merge_games, steam_roots,
};
use crate::i18n::{self, AUTO, LANGUAGES, tr, tr_with};
use crate::instance::Remote;
use crate::settings::{GuiSettings, save_settings};
use crate::store::ProfileStore;
use model::{DEFAULT_PROFILE, LOG_TAIL_ON_START, Model, display_name};

/// WCAG 2.x contrast ratio between two opaque colours.
#[cfg(test)]
pub(crate) fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let luminance = |c: egui::Color32| {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    };
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Labels of the buttons in a frame's AccessKit tree (what a screen reader reads).
#[cfg(test)]
pub(crate) fn button_labels(output: &egui::FullOutput) -> Vec<String> {
    output
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|update| &update.nodes)
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
        .filter_map(|(_, node)| node.label().map(String::from))
        .collect()
}

/// Space between groups of controls on one line.
const SECTION_GAP: f32 = 16.0;
const FLAG_SIZE: egui::Vec2 = egui::Vec2::new(20.0, 15.0);

/// Work a dialog asks for once it is closed (it holds `self` borrowed while open).
type Deferred = Box<dyn FnOnce(&mut LinmbcApp)>;

enum Dialog {
    Mapping(mapping::MappingForm),
    Game(game::GameForm),
    Remove(String),
    Error(String),
}

pub struct LinmbcApp {
    client: Client,
    store: ProfileStore,
    settings: GuiSettings,
    settings_path: PathBuf,
    games: fn() -> Vec<Game>,
    model: Model,
    dialog: Option<Dialog>,
    log_open: bool,
    /// The selected profile's match list being typed, and whose it is.
    window_edit: (String, String),
    /// The window had the focus last frame (gaining it rereads the autostart switch).
    focused: bool,
    /// What other programs asked over the bus: come forward (a second launch),
    /// close (the tray's "Quit").
    remote: Arc<Remote>,
}

impl std::fmt::Debug for LinmbcApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinmbcApp")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

fn installed_games() -> Vec<Game> {
    merge_games(
        installed_steam_games(&steam_roots()),
        installed_lutris_games(&lutris_roots()),
    )
}

impl LinmbcApp {
    pub fn new(
        client: Client,
        store: ProfileStore,
        settings: GuiSettings,
        settings_path: PathBuf,
    ) -> Self {
        let mut model = Model::default();
        model.refresh_autostart();
        Self {
            client,
            store,
            settings,
            settings_path,
            games: installed_games,
            model,
            dialog: None,
            log_open: false,
            window_edit: (String::new(), String::new()),
            focused: false,
            remote: Arc::default(),
        }
    }

    /// Come forward when another launch asks, close when the tray quits (see
    /// `instance`).
    #[must_use]
    pub fn with_remote(mut self, remote: Arc<Remote>) -> Self {
        self.remote = remote;
        self
    }

    /// Un-minimise and ask for the focus. Under Wayland the focus request does
    /// nothing (`KWin` activates the window itself, `instance`); elsewhere the
    /// attention request at least marks it in the taskbar.
    fn come_forward(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    fn flush(&mut self) {
        for request in self.model.outbox.drain(..) {
            self.client.send(request);
        }
    }

    fn load_log_tail(&mut self) {
        let Ok(text) = std::fs::read_to_string(&self.model.state.log_path) else {
            return;
        };
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(LOG_TAIL_ON_START);
        let tail: Vec<String> = lines[start..].iter().map(|l| (*l).to_owned()).collect();
        let earlier: Vec<String> = self.model.log.drain(..).collect();
        for line in tail.into_iter().chain(earlier) {
            self.model.push_log(line);
        }
    }

    fn save_profile(&mut self, profile: &Profile, previous: Option<&str>) -> bool {
        let exists = previous.is_some_and(|p| self.store.list().contains_key(p));
        match self
            .store
            .save(profile, if exists { previous } else { None })
        {
            Ok(_) => {
                self.model.outbox.push(Request::ReloadProfiles);
                if profile.name == DEFAULT_PROFILE {
                    self.model.ensure_default();
                }
                true
            }
            Err(message) => {
                self.dialog = Some(Dialog::Error(message));
                false
            }
        }
    }

    fn set_mapping(&mut self, code: Code, action: Action) {
        if !self.model.can_configure(code) {
            return;
        }
        let mut profile = self.model.selected_profile(&self.store);
        profile.buttons.insert(code, action);
        let name = profile.name.clone();
        self.save_profile(&profile, Some(&name));
    }

    fn clear_button(&mut self, code: Code) {
        let mut profile = self.model.selected_profile(&self.store);
        profile.buttons.remove(&code);
        let name = profile.name.clone();
        self.save_profile(&profile, Some(&name));
    }

    fn remove_profile(&mut self, name: &str) {
        if name == DEFAULT_PROFILE {
            return;
        }
        match self.store.delete(name) {
            Ok(()) => {
                self.model.outbox.push(Request::ReloadProfiles);
                if self.model.selected == name {
                    DEFAULT_PROFILE.clone_into(&mut self.model.selected);
                }
            }
            Err(message) => self.dialog = Some(Dialog::Error(message)),
        }
    }

    fn set_language(&mut self, setting: &str) {
        setting.clone_into(&mut self.settings.language);
        let _ = save_settings(&self.settings, &self.settings_path);
        i18n::set_language(&i18n::resolve(setting, &i18n::system_locale()));
    }

    fn move_profile(&mut self, from: &str, to: &str) {
        let mut names = self
            .model
            .profile_names(&self.store, &self.settings.profile_order);
        names.retain(|n| n != DEFAULT_PROFILE);
        let Some(from_index) = names.iter().position(|n| n == from) else {
            return;
        };
        let name = names.remove(from_index);
        let to_index = names.iter().position(|n| n == to).unwrap_or(names.len());
        names.insert(to_index, name);
        self.settings.profile_order = names;
        let _ = save_settings(&self.settings, &self.settings_path);
    }

    // --- drawing ------------------------------------------------------------

    /// Two rows: the controls (centred on one line, language on the right), then
    /// the status as quiet text. One row mixing the two-line status with the
    /// controls left their baselines apart and ran the status under the language.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.model.state_text()).strong());
            let button = egui::Button::new(RichText::new(self.model.toggle_text()).strong())
                .min_size(egui::vec2(120.0, 0.0));
            let response = ui
                .add_enabled(self.model.toggle_enabled(), button)
                .on_hover_text(tr("toggle.tooltip"));
            if response.clicked() {
                self.model.toggle_clicked(Instant::now());
            }
            ui.add_space(SECTION_GAP);
            self.lock_picker(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.language_picker(ui);
                ui.label(tr("language.label"));
                ui.add_space(SECTION_GAP);
                self.autostart_switch(ui);
            });
        });
        ui.horizontal_wrapped(|ui| {
            for (index, line) in self.model.status_lines().into_iter().enumerate() {
                if index > 0 {
                    ui.weak("·");
                }
                ui.weak(line);
            }
        });
    }

    /// Start the daemon at login (the tray menu offers the same); hidden when the
    /// systemd unit is not there (a source checkout).
    fn autostart_switch(&mut self, ui: &mut egui::Ui) {
        let Some(mut enabled) = self.model.autostart else {
            return;
        };
        let response = ui
            .checkbox(&mut enabled, tr("autostart.label"))
            .on_hover_text(tr("autostart.tooltip"));
        if response.changed() {
            self.model.set_autostart(enabled);
        }
    }

    /// Profile used whatever window has the focus (the tray menu offers the same).
    fn lock_picker(&mut self, ui: &mut egui::Ui) {
        let mut chosen = None;
        ui.label(tr("lock.label"));
        egui::ComboBox::from_id_salt("lock")
            .selected_text(self.model.lock_text())
            .show_ui(ui, |ui| {
                for (name, label) in self.model.lock_choices() {
                    let current = name == self.model.state.locked_profile;
                    if ui.selectable_label(current, label).clicked() {
                        chosen = Some(name);
                    }
                }
            })
            .response
            .on_hover_text(tr("lock.tooltip"));
        if let Some(name) = chosen {
            self.model.set_lock(&name);
        }
    }

    fn language_picker(&mut self, ui: &mut egui::Ui) {
        let flag = |code: &str| {
            i18n::flag_svg(code).map(|svg| {
                egui::Image::from_bytes(format!("bytes://flag-{code}.svg"), svg)
                    .fit_to_exact_size(FLAG_SIZE)
            })
        };
        let current = self.settings.language.clone();
        let label = |code: &str| -> String {
            if code == AUTO {
                return tr("language.auto");
            }
            LANGUAGES
                .iter()
                .find(|(c, _, _)| *c == code)
                .map_or(code, |(_, name, _)| name)
                .to_owned()
        };
        // "auto" shows the flag of the language it resolved to
        let shown_flag = if current == AUTO {
            i18n::language()
        } else {
            current.clone()
        };
        let mut chosen = None;
        let selected = match flag(&shown_flag) {
            Some(image) => (image, label(&current)).into_atoms(),
            None => label(&current).into_atoms(),
        };
        egui::ComboBox::from_id_salt("language")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                if ui
                    .add(egui::Button::selectable(
                        current == AUTO,
                        tr("language.auto"),
                    ))
                    .clicked()
                {
                    chosen = Some(AUTO.to_owned());
                }
                for (code, name, _) in LANGUAGES {
                    let item = match flag(code) {
                        Some(image) => (image, *name).into_atoms(),
                        None => (*name).into_atoms(),
                    };
                    if ui
                        .add(egui::Button::selectable(current == *code, item))
                        .clicked()
                    {
                        chosen = Some((*code).to_owned());
                    }
                }
            });
        if let Some(code) = chosen {
            self.set_language(&code);
        }
    }

    fn profiles_panel(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("profiles.title")).strong());
        let names = self
            .model
            .profile_names(&self.store, &self.settings.profile_order);
        let active = self.model.state.active_profile.clone();
        // Footer pinned to the bottom (laid out bottom-up): "Add profile" across
        // the panel, the drag hint above it, the list scrolling in what is left.
        let (outcome, add) = ui
            .with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y + 6.0);
                let add = ui.add_sized(size, egui::Button::new(tr("profiles.add")));
                if names.len() > 2 {
                    ui.weak(tr("profiles.drag_hint"));
                }
                let outcome = ui
                    .with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("profiles")
                            .show(ui, |ui| {
                                let selected = &self.model.selected;
                                profiles::profile_list(
                                    ui,
                                    &names,
                                    selected,
                                    &active,
                                    DEFAULT_PROFILE,
                                )
                            })
                            .inner
                    })
                    .inner;
                (outcome, add)
            })
            .inner;
        if let Some(name) = outcome.picked {
            self.model.selected = name;
        }
        if add.clicked() {
            let taken: Vec<String> = self.store.list().into_keys().collect();
            let form =
                game::GameForm::new((self.games)(), &taken, &self.model.state.recent_windows);
            self.dialog = Some(Dialog::Game(form));
        }
        if let Some((from, to)) = outcome.moved {
            self.move_profile(&from, &to);
        }
        if let Some(name) = outcome.remove {
            self.dialog = Some(Dialog::Remove(name));
        }
    }

    fn profile_panel(&mut self, ui: &mut egui::Ui) {
        let profile = self.model.selected_profile(&self.store);
        let is_default = profile.name == DEFAULT_PROFILE;
        ui.label(
            RichText::new(display_name(&profile.name))
                .strong()
                .size(16.0),
        );
        if is_default {
            ui.label(tr("profile.window_default"));
        } else {
            if self.window_edit.0 != profile.name {
                self.window_edit = (profile.name.clone(), profile.matches.join(", "));
            }
            ui.horizontal(|ui| {
                ui.label(tr("profile.window_label"));
                let edit = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.window_edit.1)
                            .desired_width(f32::INFINITY),
                    )
                    .on_hover_text(tr("profile.window_hint"));
                if edit.lost_focus() {
                    let matches: Vec<String> = self
                        .window_edit
                        .1
                        .split(',')
                        .map(str::trim)
                        .filter(|w| !w.is_empty())
                        .map(String::from)
                        .collect();
                    if matches != profile.matches {
                        let updated = Profile {
                            matches,
                            ..profile.clone()
                        };
                        self.save_profile(&updated, Some(&profile.name));
                    }
                }
            });
        }
        ui.add_space(6.0);
        self.button_table(ui, &profile);
    }

    fn button_table(&mut self, ui: &mut egui::Ui, profile: &Profile) {
        let codes = self.model.button_codes(profile);
        let rows: Vec<buttons::Row<'_>> = codes
            .iter()
            .map(|&code| buttons::Row {
                code,
                action: profile.buttons.get(&code),
                allowed: self.model.can_configure(code),
            })
            .collect();
        let outcome = buttons::button_table(ui, &rows);
        if let Some(code) = outcome.configure {
            let form = mapping::MappingForm::new(code, profile.buttons.get(&code));
            self.dialog = Some(Dialog::Mapping(form));
        }
        if let Some(code) = outcome.clear {
            self.clear_button(code);
        }
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let header = egui::CollapsingHeader::new(tr("log.title"))
            .id_salt("log")
            .default_open(false);
        let shown = header.show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("log-lines")
                .max_height(160.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.model.log {
                        ui.monospace(line);
                    }
                });
            if !self.model.state.log_path.is_empty() && ui.button(tr("log.open_file")).clicked() {
                let _ = std::process::Command::new("xdg-open")
                    .arg(&self.model.state.log_path)
                    .spawn();
            }
        });
        self.log_open = shown.body_returned.is_some();
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let mut close = false;
        let mut then: Option<Deferred> = None;
        match dialog {
            Dialog::Mapping(form) => match form.show(ctx) {
                mapping::Outcome::Open => {}
                mapping::Outcome::Cancel => close = true,
                mapping::Outcome::Save(action) => {
                    let code = form.source;
                    close = true;
                    then = Some(Box::new(move |app: &mut Self| {
                        app.set_mapping(code, action);
                    }));
                }
            },
            Dialog::Game(form) => match form.show(ctx) {
                game::Outcome::Open => {}
                game::Outcome::Cancel => close = true,
                game::Outcome::Add(game) => {
                    close = true;
                    then = Some(Box::new(move |app: &mut Self| {
                        let profile = Profile {
                            name: game.name.clone(),
                            matches: game.matches,
                            ..Profile::default()
                        };
                        if app.save_profile(&profile, None) {
                            app.model.selected = game.name;
                        }
                    }));
                }
            },
            Dialog::Remove(name) => {
                let name = name.clone();
                let modal = egui::Modal::new(egui::Id::unique("remove")).show(ctx, |ui| {
                    ui.heading(tr("profiles.remove"));
                    ui.label(tr_with("profiles.remove_confirm", &[("name", &name)]));
                    ui.horizontal(|ui| {
                        if ui.button(tr("profiles.remove")).clicked() {
                            then = Some(Box::new(move |app: &mut Self| app.remove_profile(&name)));
                            close = true;
                        }
                        if ui.button(tr("dialog.cancel")).clicked() {
                            close = true;
                        }
                    });
                });
                close |= modal.should_close();
            }
            Dialog::Error(message) => {
                let message = message.clone();
                let modal = egui::Modal::new(egui::Id::unique("error")).show(ctx, |ui| {
                    ui.heading(tr("app.title"));
                    ui.label(message);
                    if ui.button(tr("dialog.ok")).clicked() {
                        close = true;
                    }
                });
                close |= modal.should_close();
            }
        }
        if close {
            self.dialog = None;
        }
        if let Some(action) = then {
            action(self);
        }
    }
}

impl eframe::App for LinmbcApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // before the events: the daemon stopping on request is not restarted
        if self.remote.quit_asked() && !self.model.quitting {
            self.model.quit();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        for event in self.client.drain() {
            if self.model.apply(event, &self.store) {
                self.load_log_tail();
            }
        }
        if self.remote.take_raise() {
            Self::come_forward(ctx);
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        if focused && !self.focused {
            self.model.refresh_autostart();
        }
        self.focused = focused;
        self.model.tick(Instant::now());
        self.flush();
        if self.model.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("log").show(ui, |ui| self.log_panel(ui));
        egui::Panel::left("profiles")
            .resizable(false)
            .exact_size(260.0)
            .show(ui, |ui| {
                self.profiles_panel(ui);
            });
        egui::CentralPanel::default().show(ui, |ui| self.profile_panel(ui));
        let ctx = ui.ctx().clone();
        self.dialogs(&ctx);
        self.flush();
    }
}
