//! The main window: on/off, profiles, one row per mouse button, log.

pub mod game;
pub mod icons;
pub mod mapping;
pub mod model;
pub mod profiles;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, IntoAtoms, RichText};
use egui_extras::{Column, TableBuilder};
use linmbc_core::keys::Code;
use linmbc_core::profile::{Action, Profile};

use crate::client::{Client, Event, Request};
use crate::games::{
    Game, installed_lutris_games, installed_steam_games, lutris_roots, merge_games, steam_roots,
};
use crate::i18n::{self, AUTO, LANGUAGES, tr, tr_with};
use crate::keynames::format_steps;
use crate::settings::{GuiSettings, save_settings};
use crate::store::ProfileStore;
use model::{
    DEFAULT_PROFILE, LOG_TAIL_ON_START, Model, describe_delay, describe_mode, display_name,
};

const ROW_ICON: f32 = 32.0;
/// Row height of the button table: the icon plus a little air.
const ROW_HEIGHT: f32 = ROW_ICON + 8.0;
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
        Self {
            client,
            store,
            settings,
            settings_path,
            games: installed_games,
            model: Model::default(),
            dialog: None,
            log_open: false,
            window_edit: (String::new(), String::new()),
        }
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

    /// One row per button. Fixed columns (icon, name, keys taking the spare
    /// width, mode, delay, actions pinned right), so cells line up whatever the
    /// texts and the table spans the panel.
    fn button_table(&mut self, ui: &mut egui::Ui, profile: &Profile) {
        let codes = self.model.button_codes(profile);
        let mut configure = None;
        let mut clear = None;
        let header = |ui: &mut egui::Ui, key: &str| {
            ui.label(RichText::new(tr(&format!("mapping.col_{key}"))).strong());
        };
        TableBuilder::new(ui)
            .id_salt("buttons")
            .striped(true)
            .resizable(false)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(ROW_ICON + 4.0))
            .column(Column::auto().at_least(120.0))
            .column(Column::remainder().at_least(140.0).clip(true))
            .column(Column::auto().at_least(120.0))
            .column(Column::auto().at_least(90.0))
            .column(Column::exact(76.0))
            .header(26.0, |mut row| {
                row.col(|_| {});
                row.col(|ui| header(ui, "button"));
                row.col(|ui| header(ui, "keys"));
                row.col(|ui| header(ui, "mode"));
                row.col(|ui| header(ui, "delay"));
                row.col(|_| {});
            })
            .body(|mut body| {
                for code in codes {
                    let action = profile.buttons.get(&code);
                    let allowed = self.model.can_configure(code);
                    body.row(ROW_HEIGHT, |mut row| {
                        let mut double_clicked = false;
                        row.col(|ui| {
                            double_clicked |=
                                icons::mouse_icon(ui, code, ROW_ICON).double_clicked();
                        });
                        row.col(|ui| {
                            let name = mapping::button_label(code);
                            let text = if action.is_some() {
                                RichText::new(name).strong()
                            } else {
                                RichText::new(name)
                            };
                            let label = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
                            double_clicked |= label.double_clicked();
                        });
                        let [keys, mode, delay] = action.map_or_else(
                            || [tr("mapping.none"), tr("delay.none"), tr("delay.none")],
                            |a| [format_steps(&a.steps), describe_mode(a), describe_delay(a)],
                        );
                        let quiet = action.is_none();
                        for text in [keys, mode, delay] {
                            row.col(|ui| {
                                let shown = if quiet {
                                    RichText::new(&text).weak()
                                } else {
                                    RichText::new(&text)
                                };
                                ui.add(egui::Label::new(shown).truncate())
                                    .on_hover_text(&text);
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
                            if gear.clicked() || (allowed && double_clicked) {
                                configure = Some(code);
                            }
                            if x.clicked() {
                                clear = Some(code);
                            }
                        });
                    });
                }
            });
        if let Some(code) = configure {
            let form = mapping::MappingForm::new(code, profile.buttons.get(&code));
            self.dialog = Some(Dialog::Mapping(form));
        }
        if let Some(code) = clear {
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
        for event in self.client.drain() {
            let first_state = matches!(event, Event::State(_)) && !self.model.have_state;
            self.model.apply(event, &self.store);
            if first_state {
                self.load_log_tail();
            }
        }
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
