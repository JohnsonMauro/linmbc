//! Daemon logic without IPC or event loop: grab the mice, pick the profile, run actions.
//!
//! Every physical mouse is grabbed while enabled. The profile in effect is the one
//! whose `match` names the focused window (class, resource name or whole title,
//! any case; a title match wins over a class match, and a "title:" entry is
//! compared to the title only), else the default profile. Devices and events come
//! in as traits, so every rule here is unit-tested with fakes.
//!
//! Failure policy is fail-open: on an unexpected error every grab is released, so
//! the mouse falls back to its normal behaviour.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::PathBuf;

use serde::Serialize;

use crate::config::{Config, load_config, save_config};
use crate::devices::{DeviceKey, MouseNode};
use crate::keys::Code;
use crate::keys::code::{BTN_LEFT, BTN_MISC, BTN_TASK};
use crate::keys::display_name;
use crate::profile::{Action, Profile, load, match_title};
use crate::translator::ButtonRecord;

/// Focused windows offered by "Add profile".
pub const RECENT_WINDOWS: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    pub class: String,
    pub name: String,
    pub title: String,
}

/// Why a grabbed mouse stopped working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrabError {
    /// The device went away (unplugged): dropped, re-grabbed when it returns.
    Lost(String),
    /// Anything else: fail open.
    Unexpected(String),
}

/// Why a mouse could not be grabbed now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// A button or key is down: grabbing now would swallow its release, and the
    /// desktop would keep that button down (a stuck click). Retried at the rescan.
    ButtonsHeld,
    Io(String),
}

/// One grabbed physical mouse.
pub trait Grab {
    fn node(&self) -> &MouseNode;
    /// Identity passed back to `Service::on_ready`.
    fn fd(&self) -> i32;
    /// What the daemon polls for readability.
    fn as_fd(&self) -> BorrowedFd<'_>;
    fn pump(&mut self) -> Result<Vec<ButtonRecord>, GrabError>;
    fn tick(&mut self) -> Result<(), GrabError>;
    fn next_deadline(&self) -> Option<f64>;
    /// A toggle loop or a repeat is playing (`ActionRunner::is_looping`).
    fn is_looping(&self) -> bool;
    /// Also writes the releases of loops that stop.
    fn set_actions(&mut self, actions: HashMap<Code, Action>) -> Result<(), GrabError>;
    /// Release held outputs, then the grab. Safe on an unplugged device.
    fn close(&mut self);
}

/// Device access: discovery and grabbing (the virtual devices live behind it).
pub trait Devices {
    fn find_mice(&mut self) -> Vec<MouseNode>;
    fn open(
        &mut self,
        node: &MouseNode,
        actions: HashMap<Code, Action>,
    ) -> Result<Box<dyn Grab>, OpenError>;
}

/// What the service tells the outside world.
pub trait Events {
    fn log(&mut self, line: &str);
    /// Every physical press/release, for the GUI's "press the button" capture.
    fn button(&mut self, device_key: &str, button: &str, value: i32);
    /// Seconds between a kernel event time and now.
    fn latency_seconds(&self, kernel_time: f64) -> f64;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecentWindow {
    pub class: String,
    pub name: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileSummary {
    pub name: String,
    #[serde(rename = "match")]
    pub matches: Vec<String>,
}

/// What `GetState` returns (the daemon adds `log_path`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct State {
    pub enabled: bool,
    pub default_profile: String,
    /// "" = automatic (by window).
    pub locked_profile: String,
    pub active_profile: String,
    pub window_class: String,
    pub window_title: String,
    pub recent_windows: Vec<RecentWindow>,
    pub profiles: Vec<ProfileSummary>,
    /// What the user thinks of as "the mouse": detected (grabbed or not), minus
    /// the mouse function of keyboards, which is grabbed but not configured here.
    pub mice: Vec<String>,
    pub buttons: Vec<String>,
}

pub struct Service<D: Devices, E: Events> {
    config_path: PathBuf,
    profiles_dir: PathBuf,
    devices: D,
    events: E,
    config: Config,
    profiles: Vec<Profile>,
    window: Window,
    /// Newest first; kept in memory, never logged.
    recent: Vec<Window>,
    /// Profile in effect right now (`None` = buttons unchanged).
    active: Option<String>,
    grabs: BTreeMap<DeviceKey, Box<dyn Grab>>,
    /// Mice not grabbed yet: a button was held.
    waiting: HashSet<DeviceKey>,
    /// Mice that could not be opened, with the error last logged: logged again
    /// only when it changes, not at every rescan.
    failing: HashMap<DeviceKey, String>,
    detected: Vec<MouseNode>,
    /// The GUI should be told (`take_changed`).
    changed: bool,
}

impl<D: Devices, E: Events> std::fmt::Debug for Service<D, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("config", &self.config)
            .field("active", &self.active)
            .field("grabs", &self.grabs.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<D: Devices, E: Events> Service<D, E> {
    pub fn new(config_path: PathBuf, profiles_dir: PathBuf, devices: D, events: E) -> Self {
        let config = load_config(&config_path);
        Self {
            config_path,
            profiles_dir,
            devices,
            events,
            config,
            profiles: Vec::new(),
            window: Window::default(),
            recent: Vec::new(),
            active: None,
            grabs: BTreeMap::new(),
            waiting: HashSet::new(),
            failing: HashMap::new(),
            detected: Vec::new(),
            changed: false,
        }
    }

    pub fn events_mut(&mut self) -> &mut E {
        &mut self.events
    }

    // --- lifecycle -------------------------------------------------------------

    pub fn start(&mut self) {
        self.reload_profiles();
        self.sync(true);
    }

    pub fn shutdown(&mut self) {
        self.release_all();
    }

    /// True once after anything the GUI shows has changed.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    // --- commands --------------------------------------------------------------

    pub fn set_enabled(&mut self, enabled: bool) {
        self.update_config(Config {
            enabled,
            ..self.config.clone()
        });
        self.events.log(if enabled {
            "remapping enabled"
        } else {
            "remapping disabled"
        });
        self.sync(true);
    }

    /// Profile used outside games; `None` = buttons unchanged.
    pub fn set_default_profile(&mut self, name: Option<&str>) -> Result<(), String> {
        let name = self.known(name)?;
        let line = format!("default profile: {}", name.as_deref().unwrap_or("(none)"));
        self.update_config(Config {
            default_profile: name,
            ..self.config.clone()
        });
        self.events.log(&line);
        self.choose_profile(false);
        Ok(())
    }

    /// Use `name` whatever window has the focus (`None` = back to automatic).
    /// Kept across restarts; the only way to switch profile without `KWin`.
    pub fn set_locked_profile(&mut self, name: Option<&str>) -> Result<(), String> {
        let name = self.known(name)?;
        self.lock(name);
        Ok(())
    }

    /// Lock the next profile (in the daemon's order); after the last, automatic.
    pub fn next_profile(&mut self) {
        let next = match self.locked() {
            None => self.profiles.first(),
            Some(locked) => self.profiles.iter().skip_while(|p| p.name != locked).nth(1),
        };
        self.lock(next.map(|p| p.name.clone()));
    }

    /// `name` owned if it is a loaded profile (or `None`), else the error to return.
    fn known(&self, name: Option<&str>) -> Result<Option<String>, String> {
        match name {
            Some(name) if !self.profiles.iter().any(|p| p.name == name) => {
                Err(format!("unknown profile: {}", py_repr(name)))
            }
            _ => Ok(name.map(str::to_owned)),
        }
    }

    fn lock(&mut self, name: Option<String>) {
        let line = match &name {
            None => "profile: automatic (by window)".to_owned(),
            Some(name) => format!("profile locked: {name}"),
        };
        self.update_config(Config {
            locked_profile: name,
            ..self.config.clone()
        });
        self.events.log(&line);
        self.choose_profile(false);
    }

    /// The lock in effect: the configured one if that profile still exists.
    fn locked(&self) -> Option<&str> {
        self.config
            .locked_profile
            .as_deref()
            .filter(|name| self.profiles.iter().any(|p| p.name == *name))
    }

    /// Called by the `KWin` script when another window gets focus or its title changes.
    pub fn set_active_window(&mut self, class: &str, name: &str, title: &str) {
        let window = Window {
            class: class.into(),
            name: name.into(),
            title: title.into(),
        };
        if window == self.window {
            return;
        }
        self.remember(&window);
        self.window = window;
        self.choose_profile(false);
    }

    pub fn reload_profiles(&mut self) {
        let mut paths: Vec<PathBuf> =
            std::fs::read_dir(&self.profiles_dir).map_or_default(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                    .collect()
            });
        paths.sort();
        let mut profiles: Vec<Profile> = Vec::new();
        for path in paths {
            match load(&path) {
                Err(error) => self.events.log(&format!("skipping profile {error}")),
                Ok(profile) if profiles.iter().any(|p| p.name == profile.name) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    self.events.log(&format!(
                        "skipping {file}: duplicate profile name {}",
                        py_repr(&profile.name)
                    ));
                }
                Ok(profile) => profiles.push(profile),
            }
        }
        self.profiles = profiles;
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        let listed = if names.is_empty() {
            "none".to_owned()
        } else {
            names.join(", ")
        };
        self.events.log(&format!("profiles loaded: {listed}"));
        if let Some(default) = &self.config.default_profile
            && !self.profiles.iter().any(|p| &p.name == default)
        {
            self.events.log(&format!(
                "default profile {} not found; buttons pass through unchanged",
                py_repr(default)
            ));
        }
        self.choose_profile(true);
    }

    /// Called periodically: picks up replugged mice, drops vanished ones.
    pub fn rescan(&mut self) {
        self.sync(false);
    }

    // --- events ----------------------------------------------------------------

    /// Every grabbed mouse's fd, to poll: `(fd for on_ready, borrowed fd)`.
    pub fn fds(&self) -> Vec<(i32, BorrowedFd<'_>)> {
        self.grabs.values().map(|g| (g.fd(), g.as_fd())).collect()
    }

    /// Read a mouse that has input. Runs for every batch of events (up to
    /// thousands a second): nothing is copied on the way.
    pub fn on_ready(&mut self, fd: i32) {
        let Some((key, grab)) = self.grabs.iter_mut().find(|(_, g)| g.fd() == fd) else {
            return;
        };
        let error = match grab.pump() {
            Ok(records) => {
                for record in &records {
                    report(
                        &mut self.events,
                        self.active.as_deref(),
                        grab.node(),
                        record,
                    );
                }
                return;
            }
            Err(error) => error,
        };
        match error {
            GrabError::Lost(error) => {
                self.events.log(&format!(
                    "{}: device lost ({error}); waiting for it to come back",
                    grab.node().name()
                ));
                let key = key.clone();
                self.drop_grab(&key);
                self.changed = true;
            }
            GrabError::Unexpected(error) => self.fail_open(&error),
        }
    }

    /// Run timed taps that are due (the daemon calls this at `next_deadline()`).
    pub fn tick(&mut self) {
        let mut outcome = Ok(());
        for grab in self.grabs.values_mut() {
            outcome = grab.tick();
            if outcome.is_err() {
                break;
            }
        }
        match outcome {
            Ok(()) => {}
            Err(GrabError::Lost(_)) => self.rescan(), // a mouse went away mid-loop
            Err(GrabError::Unexpected(error)) => self.fail_open(&error),
        }
    }

    pub fn next_deadline(&self) -> Option<f64> {
        self.grabs
            .values()
            .filter_map(|g| g.next_deadline())
            .min_by(f64::total_cmp)
    }

    /// A toggle loop or a repeat is playing on any mouse (the tray's dot). Cheap:
    /// the daemon asks after every batch of events.
    pub fn is_looping(&self) -> bool {
        self.grabs.values().any(|g| g.is_looping())
    }

    // --- state for the GUI -------------------------------------------------------

    pub fn state(&self) -> State {
        State {
            enabled: self.config.enabled,
            default_profile: self.config.default_profile.clone().unwrap_or_default(),
            locked_profile: self.locked().unwrap_or_default().to_owned(),
            active_profile: self.active.clone().unwrap_or_default(),
            window_class: self.window.class.clone(),
            window_title: self.window.title.clone(),
            recent_windows: self
                .recent
                .iter()
                .map(|w| RecentWindow {
                    class: w.class.clone(),
                    name: w.name.clone(),
                    title: w.title.clone(),
                })
                .collect(),
            profiles: self
                .profiles
                .iter()
                .map(|p| ProfileSummary {
                    name: p.name.clone(),
                    matches: p.matches.clone(),
                })
                .collect(),
            mice: self
                .pointing_devices()
                .map(|n| n.name().to_owned())
                .collect(),
            buttons: self
                .detected_buttons()
                .iter()
                .map(|&c| display_name(c))
                .collect(),
        }
    }

    // --- internals ---------------------------------------------------------------

    fn update_config(&mut self, config: Config) {
        if let Err(error) = save_config(&config, &self.config_path) {
            self.events.log(&format!(
                "could not save {}: {error}",
                self.config_path.display()
            ));
        }
        self.config = config;
    }

    fn pointing_devices(&self) -> impl Iterator<Item = &MouseNode> {
        self.detected.iter().filter(|n| !n.on_keyboard)
    }

    /// Mouse buttons (`BTN_0..=BTN_9`, `BTN_LEFT..=BTN_TASK`) any detected mouse
    /// declares, in code order.
    fn detected_buttons(&self) -> Vec<Code> {
        let codes: BTreeSet<Code> = self
            .pointing_devices()
            .flat_map(|n| n.keys.iter().copied())
            .filter(|c| (BTN_MISC..=BTN_MISC + 9).contains(c) || (BTN_LEFT..=BTN_TASK).contains(c))
            .collect();
        codes.into_iter().collect()
    }

    fn remember(&mut self, window: &Window) {
        if window.class.is_empty() {
            return;
        }
        let mut recent: Vec<Window> = self
            .recent
            .iter()
            .filter(|w| *w != window)
            .cloned()
            .collect();
        if recent
            .first()
            .is_some_and(|w| w.class == window.class && w.name == window.name)
        {
            recent.remove(0); // the focused window renamed itself (or a browser tab changed)
        }
        recent.insert(0, window.clone());
        recent.truncate(RECENT_WINDOWS);
        self.recent = recent;
    }

    fn profile_for_window(&self) -> Option<&str> {
        if let Some(locked) = self.locked() {
            return Some(locked);
        }
        let names: HashSet<String> = [&self.window.class, &self.window.name]
            .into_iter()
            .filter(|n| !n.is_empty())
            .map(|n| n.to_lowercase())
            .collect();
        let title = self.window.title.trim().to_lowercase();
        let mut by_class = None;
        for profile in &self.profiles {
            for entry in &profile.matches {
                let wanted = if let Some(title_only) = match_title(entry) {
                    title_only.to_owned()
                } else {
                    let plain = entry.trim();
                    if by_class.is_none() && names.contains(&plain.to_lowercase()) {
                        by_class = Some(profile.name.as_str());
                    }
                    plain.to_owned()
                };
                if !wanted.is_empty() && wanted.to_lowercase() == title {
                    return Some(&profile.name);
                }
            }
        }
        by_class.or_else(|| {
            let default = self.config.default_profile.as_deref()?;
            self.profiles
                .iter()
                .any(|p| p.name == default)
                .then_some(default)
        })
    }

    fn actions(&self) -> HashMap<Code, Action> {
        let Some(active) = self.active.as_deref() else {
            return HashMap::new();
        };
        self.profiles
            .iter()
            .find(|p| p.name == active)
            .map_or_default(|p| p.buttons.iter().map(|(c, a)| (*c, a.clone())).collect())
    }

    /// Pick the profile for the focused window; always tells the GUI.
    ///
    /// Actions are swapped only when the profile changes or was reloaded, so a
    /// running loop survives focus moving between windows of the same profile.
    fn choose_profile(&mut self, reapply: bool) {
        // owned: the log below needs `self` (one copy per focus change)
        let chosen = self.profile_for_window().map(str::to_owned);
        let changed = chosen != self.active;
        if changed {
            let window = if self.window.class.is_empty() {
                "(no window)"
            } else {
                &self.window.class
            };
            let profile = chosen.as_deref().unwrap_or("(none: buttons unchanged)");
            self.events
                .log(&format!("window {window} -> profile {profile}"));
            self.active = chosen;
        }
        if changed || reapply {
            self.apply_actions();
        }
        self.changed = true;
    }

    fn apply_actions(&mut self) {
        let actions = self.actions();
        let mut failure = None;
        for grab in self.grabs.values_mut() {
            if let Err(error) = grab.set_actions(actions.clone()) {
                failure = Some(error);
                break;
            }
        }
        match failure {
            None => {}
            Some(GrabError::Lost(_)) => self.sync(false),
            Some(GrabError::Unexpected(error)) => self.fail_open(&error),
        }
    }

    fn sync(&mut self, force_notify: bool) {
        let key_list = |grabs: &BTreeMap<DeviceKey, Box<dyn Grab>>, detected: &[MouseNode]| {
            (
                grabs.keys().cloned().collect::<Vec<_>>(),
                detected.iter().map(|n| n.key().clone()).collect::<Vec<_>>(),
            )
        };
        let before = key_list(&self.grabs, &self.detected);
        self.detected = self.devices.find_mice();
        let wanted: Vec<MouseNode> = if self.config.enabled {
            self.detected.clone()
        } else {
            Vec::new()
        };
        let wanted_keys: HashSet<DeviceKey> = wanted.iter().map(|n| n.key().clone()).collect();
        let stale: Vec<DeviceKey> = self
            .grabs
            .keys()
            .filter(|k| !wanted_keys.contains(*k))
            .cloned()
            .collect();
        for key in stale {
            self.drop_grab(&key);
        }
        // A mouse that went away is reported afresh if it comes back.
        self.waiting.retain(|k| wanted_keys.contains(k));
        self.failing.retain(|k, _| wanted_keys.contains(k));
        for node in wanted {
            if !self.grabs.contains_key(node.key()) {
                self.open(&node);
            }
        }
        if force_notify || before != key_list(&self.grabs, &self.detected) {
            self.changed = true;
        }
    }

    fn open(&mut self, node: &MouseNode) {
        let key = node.key().clone();
        match self.devices.open(node, self.actions()) {
            Ok(grab) => {
                self.waiting.remove(&key);
                self.failing.remove(&key);
                self.events
                    .log(&format!("{}: grabbed {}", node.name(), node.path));
                self.grabs.insert(key, grab);
            }
            Err(OpenError::ButtonsHeld) => {
                if self.waiting.insert(key) {
                    self.events.log(&format!(
                        "{}: waiting until every button is released to grab it",
                        node.name()
                    ));
                }
            }
            Err(OpenError::Io(error)) => {
                if self.failing.get(&key) != Some(&error) {
                    self.events.log(&format!(
                        "{}: cannot grab {} ({error}); retrying quietly",
                        node.name(),
                        node.path
                    ));
                    self.failing.insert(key, error);
                }
            }
        }
    }

    fn drop_grab(&mut self, key: &DeviceKey) {
        if let Some(mut grab) = self.grabs.remove(key) {
            grab.close();
            self.events
                .log(&format!("{}: released", grab.node().name()));
        }
    }

    fn release_all(&mut self) {
        while let Some((_, mut grab)) = self.grabs.pop_first() {
            grab.close();
            self.events
                .log(&format!("{}: released", grab.node().name()));
        }
    }

    fn fail_open(&mut self, error: &str) {
        self.events.log(&format!(
            "unexpected error, releasing every mouse and disabling: {error}"
        ));
        self.release_all();
        self.update_config(Config {
            enabled: false,
            ..self.config.clone()
        });
        self.changed = true;
    }
}

/// Tell the GUI about a press or release, and log it when it was remapped.
fn report<E: Events>(
    events: &mut E,
    active: Option<&str>,
    node: &MouseNode,
    record: &ButtonRecord,
) {
    let source = display_name(record.source);
    events.button(node.key().as_str(), &source, record.value);
    if record.output == [(record.source, record.value)] {
        return; // unmapped button: not logged, a left click per line would flood it
    }
    let state = if record.value == 1 { "down" } else { "up" };
    let output: Vec<String> = record
        .output
        .iter()
        .map(|&(c, v)| format!("{} {}", display_name(c), if v == 1 { "down" } else { "up" }))
        .collect();
    let output = if output.is_empty() {
        "(nothing)".to_owned()
    } else {
        output.join(", ")
    };
    let latency_ms = events.latency_seconds(record.timestamp) * 1000.0;
    let profile = active.unwrap_or("no profile");
    events.log(&format!(
        "{source} {state} -> {output} [{profile}] {latency_ms:.2} ms"
    ));
}

/// Python's `repr` of a string, as the Python daemon logged it.
fn py_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "\\'"))
    }
}

#[cfg(test)]
mod tests;
