//! Pick the game (or any application) a new profile is for.

use eframe::egui::{self, Color32};

use crate::client::RecentWindow;
use crate::games::Game;
use crate::i18n::{tr, tr_with};

/// This GUI's app id; its own window is never offered.
const OWN_CLASS: &str = "linmbc";
/// Classes many windows share, so the title is what tells them apart:
/// Lutris/umu games without a umu id all get `steam_app_default`.
const SHARED_CLASSES: &[&str] = &["steam_app_default"];

fn seen_label(window: &RecentWindow) -> String {
    [window.title.as_str(), window.class.as_str()]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" — ")
}

/// The profile a focused window suggests: the title for shared classes, else the class.
pub fn as_game(window: &RecentWindow) -> Game {
    let shared = SHARED_CLASSES.contains(&window.class.to_lowercase().as_str());
    let use_title = !window.title.is_empty() && shared;
    let name = if window.title.is_empty() {
        &window.class
    } else {
        &window.title
    };
    let matched = if use_title {
        &window.title
    } else {
        &window.class
    };
    Game {
        name: name.clone(),
        matches: vec![matched.clone()],
    }
}

#[derive(Debug, Clone)]
pub struct GameForm {
    pub games: Vec<Game>,
    pub seen: Vec<RecentWindow>,
    taken: Vec<String>,
    pub from_list: bool,
    pub selected: Option<usize>,
    pub name: String,
    pub window: String,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum Outcome {
    Open,
    Cancel,
    Add(Game),
}

impl GameForm {
    pub fn new(games: Vec<Game>, taken: &[String], seen: &[RecentWindow]) -> Self {
        let seen = seen
            .iter()
            .filter(|w| w.class.to_lowercase() != OWN_CLASS)
            .cloned()
            .collect();
        Self {
            from_list: !games.is_empty(),
            games,
            seen,
            taken: taken.iter().map(|n| n.to_lowercase()).collect(),
            selected: None,
            name: String::new(),
            window: String::new(),
            error: None,
        }
    }

    pub fn is_taken(&self, name: &str) -> bool {
        self.taken.contains(&name.to_lowercase())
    }

    pub fn chosen(&self) -> Option<Game> {
        if self.from_list {
            return self.selected.and_then(|i| self.games.get(i)).cloned();
        }
        let (name, window) = (self.name.trim(), self.window.trim());
        if name.is_empty() || window.is_empty() {
            return None;
        }
        let matches = window
            .split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(String::from);
        Some(Game {
            name: name.to_owned(),
            matches: matches.collect(),
        })
    }

    pub fn fill_from_seen(&mut self, index: usize) {
        if let Some(window) = self.seen.get(index) {
            let game = as_game(window);
            self.name = game.name;
            self.window = game.matches.join(", ");
            self.from_list = false;
        }
    }

    /// OK pressed: the game, or an error shown in the dialog.
    pub fn accept(&mut self) -> Option<Game> {
        let game = self.chosen()?;
        if self.is_taken(&game.name) {
            self.error = Some(tr_with("game.exists", &[("name", &game.name)]));
            return None;
        }
        Some(game)
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        let mut outcome = Outcome::Open;
        let modal = egui::Modal::new(egui::Id::unique("add-profile")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(tr("game.title"));
            ui.radio_value(&mut self.from_list, true, tr("game.installed"));
            self.games_list(ui, &mut outcome);
            ui.radio_value(&mut self.from_list, false, tr("game.other"));
            self.seen_list(ui);
            egui::Grid::new("game-other").num_columns(2).show(ui, |ui| {
                ui.label(tr("game.name"));
                if ui.text_edit_singleline(&mut self.name).changed() {
                    self.from_list = false;
                }
                ui.end_row();
                ui.label(tr("game.window"));
                if ui.text_edit_singleline(&mut self.window).changed() {
                    self.from_list = false;
                }
                ui.end_row();
            });
            ui.label(egui::RichText::new(tr("game.window_hint")).small());
            if let Some(error) = &self.error {
                ui.colored_label(Color32::from_rgb(0xe0, 0x6c, 0x75), error);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.chosen().is_some(), egui::Button::new(tr("dialog.ok")))
                    .clicked()
                    && let Some(game) = self.accept()
                {
                    outcome = Outcome::Add(game);
                }
                if ui.button(tr("dialog.cancel")).clicked() {
                    outcome = Outcome::Cancel;
                }
            });
        });
        if modal.should_close() && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Cancel;
        }
        outcome
    }

    fn games_list(&mut self, ui: &mut egui::Ui, outcome: &mut Outcome) {
        if self.games.is_empty() {
            ui.weak(tr("game.none_found"));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("games")
            .max_height(180.0)
            .show(ui, |ui| {
                for index in 0..self.games.len() {
                    let name = self.games[index].name.clone();
                    let taken = self.is_taken(&name);
                    let selected = self.from_list && self.selected == Some(index);
                    let row = ui.add_enabled(!taken, egui::Button::selectable(selected, name));
                    if row.clicked() {
                        self.selected = Some(index);
                        self.from_list = true;
                    }
                    if row.double_clicked()
                        && let Some(game) = self.accept()
                    {
                        *outcome = Outcome::Add(game);
                    }
                }
            });
    }

    fn seen_list(&mut self, ui: &mut egui::Ui) {
        if self.seen.is_empty() {
            return;
        }
        ui.label(tr("game.seen"));
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("seen")
            .max_height(120.0)
            .show(ui, |ui| {
                for (index, window) in self.seen.iter().enumerate() {
                    if ui.button(seen_label(window)).clicked() {
                        picked = Some(index);
                    }
                }
            });
        if let Some(index) = picked {
            self.fill_from_seen(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(class: &str, title: &str) -> RecentWindow {
        RecentWindow {
            class: class.into(),
            name: class.into(),
            title: title.into(),
        }
    }

    fn game(name: &str, matched: &str) -> Game {
        Game {
            name: name.into(),
            matches: vec![matched.into()],
        }
    }

    #[test]
    fn shared_class_suggests_the_title_else_the_class() {
        assert_eq!(
            as_game(&window("steam_app_default", "Diablo IV")),
            game("Diablo IV", "Diablo IV")
        );
        assert_eq!(
            as_game(&window("steam_app_899770", "Last Epoch")),
            game("Last Epoch", "steam_app_899770")
        );
        assert_eq!(as_game(&window("konsole", "")), game("konsole", "konsole"));
    }

    #[test]
    fn own_window_is_not_offered() {
        let form = GameForm::new(
            vec![],
            &[],
            &[window("linmbc", "LinMBC"), window("firefox", "x")],
        );
        assert_eq!(form.seen.len(), 1);
        assert!(!form.from_list); // no games: "other" is preselected
    }

    #[test]
    fn picking_a_seen_window_fills_name_and_match() {
        let mut form = GameForm::new(vec![], &[], &[window("steam_app_default", "Diablo IV")]);
        form.fill_from_seen(0);
        assert_eq!(form.chosen(), Some(game("Diablo IV", "Diablo IV")));
    }

    #[test]
    fn a_name_already_used_is_refused() {
        let mut form = GameForm::new(
            vec![game("Last Epoch", "steam_app_899770")],
            &["last epoch".into()],
            &[],
        );
        form.selected = Some(0);
        assert_eq!(form.accept(), None);
        assert!(form.error.is_some());
    }

    #[test]
    fn other_application_splits_the_window_list() {
        let mut form = GameForm::new(vec![], &[], &[]);
        form.name = "PoE".into();
        form.window = "PathOfExile.exe, steam_app_238960 ,".into();
        let expected = Game {
            name: "PoE".into(),
            matches: vec!["PathOfExile.exe".into(), "steam_app_238960".into()],
        };
        assert_eq!(form.accept(), Some(expected));
    }
}
