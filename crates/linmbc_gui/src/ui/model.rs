//! The main window's state and rules, without drawing (unit-tested).

use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use linmbc_core::keys::code::{BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE};
use linmbc_core::keys::{Code, code_of};
use linmbc_core::profile::{Action, Play, Profile};

use crate::client::{DaemonState, Event, Request};
use crate::i18n::{tr, tr_with};
use crate::settings::ordered;
use crate::store::ProfileStore;

/// Internal name of the profile used outside games.
pub const DEFAULT_PROFILE: &str = "Default";
pub const LOG_LINES: usize = 2000;
pub const LOG_TAIL_ON_START: usize = 200;
/// The Python daemon's first "on" blocked it 2–3 s; past this the button is
/// released even without an answer (and the state reread).
pub const TOGGLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Shown when no mouse is detected yet; otherwise the rows come from the mouse.
pub const STANDARD_BUTTONS: [Code; 5] = [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA];

pub fn describe_mode(action: &Action) -> String {
    if let Play::Repeat(count) = action.play {
        return tr_with("mode.repeat", &[("count", &count.to_string())]);
    }
    tr(&format!("mode.{}", action.mode().as_str()))
}

pub fn describe_delay(action: &Action) -> String {
    let delay = action.delay;
    if action.is_plain_hold() {
        tr("delay.none")
    } else if delay.is_random() {
        tr_with(
            "delay.random",
            &[
                ("low", &delay.low_ms.to_string()),
                ("high", &delay.high_ms.to_string()),
            ],
        )
    } else {
        tr_with("delay.fixed", &[("ms", &delay.low_ms.to_string())])
    }
}

pub fn display_name(name: &str) -> String {
    match name {
        "" => tr("status.no_profile"),
        DEFAULT_PROFILE => tr("profiles.default"),
        other => other.to_owned(),
    }
}

#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts (daemon seen, state seen, Default sent, quitting), not one state"
)]
pub struct Model {
    pub state: DaemonState,
    pub have_state: bool,
    pub available: bool,
    /// On/off value asked of the daemon and not confirmed yet: the button stays
    /// disabled meanwhile, or a second click would queue behind the first and undo it.
    pub pending: Option<(bool, Instant)>,
    pub log: VecDeque<String>,
    pub default_sent: bool,
    pub selected: String,
    /// The daemon starts at login; `None` until known, or when it cannot be
    /// changed (no systemd unit): the window then hides the switch.
    pub autostart: Option<bool>,
    /// The tray's "Quit" asked the window to close: the daemon going away is
    /// wanted then, so it is not started again.
    pub quitting: bool,
    /// Requests the window wants sent.
    pub outbox: Vec<Request>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            state: DaemonState::default(),
            have_state: false,
            available: false,
            pending: None,
            log: VecDeque::new(),
            default_sent: false,
            selected: DEFAULT_PROFILE.to_owned(),
            autostart: None,
            quitting: false,
            outbox: Vec::new(),
        }
    }
}

impl Model {
    pub fn push_log(&mut self, line: String) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    /// Apply what the D-Bus thread reports; true when the state just arrived
    /// for the first time (the window then loads the log tail).
    pub fn apply(&mut self, event: Event, store: &ProfileStore) -> bool {
        match event {
            Event::State(state) => {
                let first = !self.have_state;
                if self
                    .pending
                    .is_some_and(|(asked, _)| asked == state.enabled)
                {
                    self.pending = None;
                }
                self.state = state;
                self.have_state = true;
                if store.list().contains_key(DEFAULT_PROFILE) {
                    self.ensure_default();
                }
                return first;
            }
            Event::Log(line) => self.push_log(line),
            Event::Button { .. } => {}
            Event::Available(up) => {
                self.available = up;
                if !up && !self.quitting {
                    self.outbox.push(Request::StartDaemon);
                }
            }
            Event::Autostart(enabled) => self.autostart = enabled,
            Event::Error(message) => {
                self.push_log(tr_with("error.dbus", &[("message", &message)]));
                self.pending = None;
            }
        }
        false
    }

    /// The window is closing because the daemon is stopping on request: never
    /// start it again, not even a start already queued.
    pub fn quit(&mut self) {
        self.quitting = true;
        self.outbox
            .retain(|request| *request != Request::StartDaemon);
    }

    /// Make the daemon use our Default profile outside games; ask once per session.
    pub fn ensure_default(&mut self) {
        if self.default_sent || self.state.default_profile == DEFAULT_PROFILE {
            return;
        }
        self.default_sent = true;
        self.outbox
            .push(Request::SetDefaultProfile(DEFAULT_PROFILE.to_owned()));
    }

    pub fn enabled(&self) -> bool {
        self.state.enabled && self.available
    }

    pub fn toggle_clicked(&mut self, now: Instant) {
        if self.pending.is_some() || !self.available {
            return;
        }
        let asked = !self.state.enabled;
        self.pending = Some((asked, now));
        self.outbox.push(Request::SetEnabled(asked));
    }

    /// Read again whether the daemon starts at login (the tray may have changed it).
    pub fn refresh_autostart(&mut self) {
        self.outbox.push(Request::ReadAutostart);
    }

    /// Ask for the daemon to start at login or not; the switch follows the answer.
    pub fn set_autostart(&mut self, enabled: bool) {
        if self.autostart.is_some() {
            self.outbox.push(Request::SetAutostart(enabled));
        }
    }

    /// Release the button when the daemon never answered.
    pub fn tick(&mut self, now: Instant) {
        if self
            .pending
            .is_some_and(|(_, since)| now.duration_since(since) >= TOGGLE_TIMEOUT)
        {
            self.pending = None;
            self.outbox.push(Request::Refresh);
        }
    }

    pub fn state_text(&self) -> String {
        tr(if self.enabled() {
            "state.on"
        } else {
            "state.off"
        })
    }

    pub fn toggle_text(&self) -> String {
        match self.pending {
            Some((true, _)) => tr("toggle.turning_on"),
            Some((false, _)) => tr("toggle.turning_off"),
            None if self.enabled() => tr("toggle.turn_off"),
            None => tr("toggle.turn_on"),
        }
    }

    pub fn toggle_enabled(&self) -> bool {
        self.available && self.pending.is_none()
    }

    pub fn status_lines(&self) -> Vec<String> {
        if !self.available {
            return vec![tr("status.daemon_missing")];
        }
        let mice = &self.state.mice;
        let mut lines = vec![if mice.is_empty() {
            tr("status.no_mouse")
        } else {
            tr_with("status.mice", &[("names", &mice.join(", "))])
        }];
        if !self.state.window_class.is_empty() {
            let parts = [
                self.state.window_class.as_str(),
                self.state.window_title.as_str(),
            ];
            let window = parts
                .iter()
                .filter(|p| !p.is_empty())
                .copied()
                .collect::<Vec<_>>();
            let profile = display_name(&self.state.active_profile);
            lines.push(tr_with(
                "status.window",
                &[("window", &window.join(" — ")), ("profile", &profile)],
            ));
        }
        if !self.state.locked_profile.is_empty() {
            let profile = display_name(&self.state.locked_profile);
            lines.push(tr_with("status.locked", &[("profile", &profile)]));
        }
        lines
    }

    /// `(name, label)` for the profile lock: automatic ("") first, then the
    /// daemon's profiles.
    pub fn lock_choices(&self) -> Vec<(String, String)> {
        let mut choices = vec![(String::new(), tr("lock.auto"))];
        choices.extend(
            self.state
                .profiles
                .iter()
                .map(|p| (p.name.clone(), display_name(&p.name))),
        );
        choices
    }

    pub fn lock_text(&self) -> String {
        match self.state.locked_profile.as_str() {
            "" => tr("lock.auto"),
            name => display_name(name),
        }
    }

    pub fn set_lock(&mut self, name: &str) {
        self.outbox.push(Request::SetProfileLock(name.to_owned()));
    }

    /// Default first, then the game profiles in the saved order.
    pub fn profile_names(&self, store: &ProfileStore, order: &[String]) -> Vec<String> {
        let games: Vec<String> = store
            .list()
            .into_keys()
            .filter(|n| n != DEFAULT_PROFILE)
            .collect();
        let mut names = vec![DEFAULT_PROFILE.to_owned()];
        names.extend(ordered(&games, order));
        names
    }

    pub fn selected_profile(&self, store: &ProfileStore) -> Profile {
        store
            .list()
            .remove(&self.selected)
            .unwrap_or_else(|| Profile {
                name: self.selected.clone(),
                ..Profile::default()
            })
    }

    /// The detected mouse's buttons (or the standard 5), plus any already configured.
    pub fn button_codes(&self, profile: &Profile) -> Vec<Code> {
        let detected: Vec<Code> = self
            .state
            .buttons
            .iter()
            .filter_map(|n| code_of(n).ok())
            .collect();
        let base = if detected.is_empty() {
            STANDARD_BUTTONS.to_vec()
        } else {
            detected
        };
        let codes: BTreeSet<Code> = base
            .into_iter()
            .chain(profile.buttons.keys().copied())
            .collect();
        codes.into_iter().collect()
    }

    /// Outside games a remapped left button leaves the desktop without clicks.
    pub fn can_configure(&self, code: Code) -> bool {
        !(code == BTN_LEFT && self.selected == DEFAULT_PROFILE)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn store() -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        (dir, store)
    }

    fn state(enabled: bool) -> Event {
        Event::State(DaemonState {
            enabled,
            ..DaemonState::default()
        })
    }

    fn up() -> Model {
        Model {
            available: true,
            ..Model::default()
        }
    }

    #[test]
    fn autostart_follows_the_answer_and_is_only_set_when_known() {
        let (_dir, store) = store();
        let mut model = up();
        model.set_autostart(false);
        assert!(
            model.outbox.is_empty(),
            "nothing to change before it is known"
        );
        model.refresh_autostart();
        assert_eq!(std::mem::take(&mut model.outbox), [Request::ReadAutostart]);
        model.apply(Event::Autostart(Some(true)), &store);
        assert_eq!(model.autostart, Some(true));
        model.set_autostart(false);
        assert_eq!(model.outbox, [Request::SetAutostart(false)]);
        // the switch shows the answer, not the click
        assert_eq!(model.autostart, Some(true));
        model.apply(Event::Autostart(None), &store);
        assert_eq!(model.autostart, None);
    }

    #[test]
    fn only_the_first_state_asks_for_the_log_tail() {
        let (_dir, store) = store();
        let mut model = up();
        assert!(!model.apply(Event::Log("early".into()), &store));
        assert!(model.apply(state(false), &store));
        assert!(!model.apply(state(true), &store));
    }

    #[test]
    fn state_and_action_are_shown_apart() {
        let (_dir, store) = store();
        let mut model = up();
        model.apply(state(false), &store);
        assert_eq!(
            (model.state_text(), model.toggle_text()),
            ("Remapping is off".into(), "Turn on".into())
        );
        model.apply(state(true), &store);
        assert_eq!(
            (model.state_text(), model.toggle_text()),
            ("Remapping is on".into(), "Turn off".into())
        );
    }

    #[test]
    fn a_locked_profile_is_shown_and_offered_with_automatic_first() {
        let (_dir, store) = store();
        let mut model = up();
        model.apply(
            Event::State(DaemonState {
                locked_profile: "Diablo4".into(),
                active_profile: "Diablo4".into(),
                window_class: "konsole".into(),
                profiles: ["Default", "Diablo4", "Last Epoch"]
                    .map(|name| crate::client::ProfileSummary {
                        name: name.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..DaemonState::default()
            }),
            &store,
        );
        assert!(
            model
                .status_lines()
                .contains(&"Profile locked: Diablo4".to_owned())
        );
        let choices = model.lock_choices();
        assert_eq!(
            choices[0],
            (String::new(), "Automatic (by window)".to_owned())
        );
        assert_eq!(choices[1].0, "Default");
        assert_eq!(choices.len(), 4);
        assert_eq!(model.lock_text(), "Diablo4");
        model.set_lock("");
        assert_eq!(model.outbox, vec![Request::SetProfileLock(String::new())]);
    }

    #[test]
    fn toggle_waits_for_the_daemon_so_a_second_click_cannot_undo_the_first() {
        let (_dir, store) = store();
        let mut model = up();
        let now = Instant::now();
        model.apply(state(false), &store);
        model.toggle_clicked(now);
        model.toggle_clicked(now); // ignored while the daemon has not answered
        assert_eq!(model.outbox, vec![Request::SetEnabled(true)]);
        assert!(!model.toggle_enabled());
        assert_eq!(model.toggle_text(), "Turning on…");
        model.apply(state(false), &store); // an unrelated update is not the answer
        assert!(!model.toggle_enabled());
        model.apply(state(true), &store);
        assert!(model.toggle_enabled());
        assert_eq!(model.toggle_text(), "Turn off");
    }

    #[test]
    fn toggle_is_released_on_error_or_timeout() {
        let (_dir, store) = store();
        let mut model = up();
        let start = Instant::now();
        model.apply(state(true), &store);
        model.toggle_clicked(start);
        model.apply(Event::Error("no reply".into()), &store);
        assert!(model.toggle_enabled());
        model.toggle_clicked(start);
        model.tick(start + Duration::from_secs(5));
        assert!(!model.toggle_enabled());
        model.tick(start + TOGGLE_TIMEOUT);
        assert!(model.toggle_enabled());
        assert_eq!(model.outbox.last(), Some(&Request::Refresh));
    }

    #[test]
    fn a_missing_daemon_is_started_and_reported() {
        let (_dir, store) = store();
        let mut model = Model::default();
        model.apply(Event::Available(false), &store);
        assert_eq!(model.outbox, vec![Request::StartDaemon]);
        assert_eq!(
            model.status_lines(),
            vec!["Starting the background service…".to_owned()]
        );
        assert!(!model.toggle_enabled());
    }

    #[test]
    fn a_daemon_stopped_by_quit_is_not_started_again() {
        let (_dir, store) = store();
        let mut model = Model::default();
        // the daemon went away before the window saw the quit: drop that start
        model.apply(Event::Available(false), &store);
        model.quit();
        assert!(model.outbox.is_empty(), "{:?}", model.outbox);
        model.apply(Event::Available(false), &store);
        assert!(model.outbox.is_empty(), "{:?}", model.outbox);
    }

    #[test]
    fn status_shows_mice_window_and_profile() {
        let (_dir, store) = store();
        let mut model = up();
        let daemon = DaemonState {
            mice: vec!["WL MOUSE".into()],
            window_class: "steam_app_default".into(),
            window_title: "Diablo IV".into(),
            active_profile: "Diablo4".into(),
            ..DaemonState::default()
        };
        model.apply(Event::State(daemon), &store);
        assert_eq!(
            model.status_lines(),
            vec![
                "Mouse: WL MOUSE".to_owned(),
                "Focused window: steam_app_default — Diablo IV → profile: Diablo4".to_owned()
            ]
        );
    }

    #[test]
    fn default_profile_is_sent_once_when_it_exists() {
        let (_dir, store) = store();
        store
            .save(
                &Profile {
                    name: DEFAULT_PROFILE.into(),
                    ..Profile::default()
                },
                None,
            )
            .unwrap();
        let mut model = up();
        model.apply(state(false), &store);
        model.apply(state(false), &store);
        assert_eq!(
            model.outbox,
            vec![Request::SetDefaultProfile(DEFAULT_PROFILE.into())]
        );
    }

    #[test]
    fn rows_come_from_the_mouse_plus_configured_buttons() {
        let mut model = up();
        model.state.buttons = vec!["BTN_LEFT".into(), "BTN_RIGHT".into()];
        let profile = Profile {
            name: "x".into(),
            buttons: BTreeMap::from([(BTN_SIDE, Action::hold(vec![2]))]),
            ..Profile::default()
        };
        assert_eq!(
            model.button_codes(&profile),
            vec![BTN_LEFT, BTN_RIGHT, BTN_SIDE]
        );
        model.state.buttons.clear();
        assert_eq!(
            model.button_codes(&Profile::default()),
            STANDARD_BUTTONS.to_vec()
        );
    }

    #[test]
    fn left_button_is_blocked_only_in_the_default_profile() {
        let mut model = up();
        assert!(!model.can_configure(BTN_LEFT));
        model.selected = "Diablo4".into();
        assert!(model.can_configure(BTN_LEFT));
    }

    #[test]
    fn profile_list_pins_default_and_follows_the_saved_order() {
        let (_dir, store) = store();
        for name in ["A", "B", "C"] {
            store
                .save(
                    &Profile {
                        name: name.into(),
                        ..Profile::default()
                    },
                    None,
                )
                .unwrap();
        }
        let model = up();
        let names = model.profile_names(&store, &["C".into(), "A".into()]);
        assert_eq!(names, vec!["Default", "C", "A", "B"]);
    }

    #[test]
    fn log_is_capped() {
        let mut model = up();
        for i in 0..=LOG_LINES {
            model.push_log(i.to_string());
        }
        assert_eq!(model.log.len(), LOG_LINES);
        assert_eq!(model.log.front().map(String::as_str), Some("1"));
    }
}
