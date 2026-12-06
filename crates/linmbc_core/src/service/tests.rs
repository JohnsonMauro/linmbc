//! Ported from the Python daemon's `tests/test_service.py`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use super::*;
use crate::actions::ActionRunner;
use crate::keys::code::*;
use crate::profile::{Delay, Mode, Play, save};
use crate::random::SplitMix64;
use crate::remap::Output;

fn node(path: &str, name: &str, vendor: &str, product: &str, keys: &[Code]) -> MouseNode {
    let mut node = MouseNode::new(path.into(), name.into(), vendor.into(), product.into());
    node.keys = keys.iter().copied().collect();
    node
}

fn wl() -> MouseNode {
    node("/dev/input/event8", "WL MOUSE", "36a7", "a868", &[])
}

fn kc() -> MouseNode {
    node("/dev/input/event3", "Keychron Mouse", "3434", "0d80", &[])
}

struct GrabState {
    node: MouseNode,
    runner: ActionRunner,
    closed: bool,
    records: Vec<ButtonRecord>,
    error: Option<GrabError>,
    tick_error: Option<GrabError>,
    ticks: u32,
    released: Output,
    deadline: Option<f64>,
}

type Shared = Rc<RefCell<GrabState>>;

struct FakeGrab {
    node: MouseNode,
    state: Shared,
    /// Any open fd will do for the poll set.
    file: std::fs::File,
}

impl Grab for FakeGrab {
    fn node(&self) -> &MouseNode {
        &self.node
    }

    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.file)
    }

    fn fd(&self) -> i32 {
        100 + self
            .node
            .path
            .trim_start_matches("/dev/input/event")
            .parse::<i32>()
            .unwrap()
    }

    fn pump(&mut self) -> Result<Vec<ButtonRecord>, GrabError> {
        let mut state = self.state.borrow_mut();
        if let Some(error) = state.error.clone() {
            return Err(error);
        }
        Ok(std::mem::take(&mut state.records))
    }

    fn tick(&mut self) -> Result<(), GrabError> {
        let mut state = self.state.borrow_mut();
        state.ticks += 1;
        state.tick_error.clone().map_or(Ok(()), Err)
    }

    fn next_deadline(&self) -> Option<f64> {
        self.state.borrow().deadline
    }

    fn is_looping(&self) -> bool {
        self.state.borrow().runner.is_looping()
    }

    fn set_actions(&mut self, actions: HashMap<Code, Action>) -> Result<(), GrabError> {
        let mut state = self.state.borrow_mut();
        let released = state.runner.set_actions(actions);
        state.released.extend(released);
        Ok(())
    }

    fn close(&mut self) {
        self.state.borrow_mut().closed = true;
    }
}

#[derive(Default)]
struct World {
    mice: Vec<MouseNode>,
    /// Nodes whose buttons are down when grabbed.
    held: HashSet<DeviceKey>,
    /// Nodes another program holds: key -> error.
    busy: HashMap<DeviceKey, String>,
    grabs: Vec<Shared>,
    logs: Vec<String>,
    buttons: Vec<(String, String, i32)>,
}

struct FakeDevices(Rc<RefCell<World>>);

impl Devices for FakeDevices {
    fn find_mice(&mut self) -> Vec<MouseNode> {
        self.0.borrow().mice.clone()
    }

    fn open(
        &mut self,
        node: &MouseNode,
        actions: HashMap<Code, Action>,
    ) -> Result<Box<dyn Grab>, OpenError> {
        let mut world = self.0.borrow_mut();
        if world.held.contains(node.key()) {
            return Err(OpenError::ButtonsHeld);
        }
        if let Some(error) = world.busy.get(node.key()) {
            return Err(OpenError::Io(error.clone()));
        }
        let state = Rc::new(RefCell::new(GrabState {
            node: node.clone(),
            runner: ActionRunner::with_rng(actions, Box::new(SplitMix64::new(3))),
            closed: false,
            records: Vec::new(),
            error: None,
            tick_error: None,
            ticks: 0,
            released: Vec::new(),
            deadline: None,
        }));
        world.grabs.push(Rc::clone(&state));
        Ok(Box::new(FakeGrab {
            node: node.clone(),
            state,
            file: std::fs::File::open("/dev/null").unwrap(),
        }))
    }
}

struct FakeEvents(Rc<RefCell<World>>);

impl Events for FakeEvents {
    fn log(&mut self, line: &str) {
        self.0.borrow_mut().logs.push(line.to_owned());
    }

    fn button(&mut self, device_key: &str, button: &str, value: i32) {
        self.0
            .borrow_mut()
            .buttons
            .push((device_key.into(), button.into(), value));
    }

    fn latency_seconds(&self, _kernel_time: f64) -> f64 {
        0.0
    }
}

struct Harness {
    world: Rc<RefCell<World>>,
    service: Service<FakeDevices, FakeEvents>,
    profiles: std::path::PathBuf,
}

impl Harness {
    fn new(dir: &tempfile::TempDir, mice: Vec<MouseNode>) -> Self {
        let world = Rc::new(RefCell::new(World {
            mice,
            ..World::default()
        }));
        let profiles = dir.path().join("profiles");
        let service = Service::new(
            dir.path().join("config.toml"),
            profiles.clone(),
            FakeDevices(Rc::clone(&world)),
            FakeEvents(Rc::clone(&world)),
        );
        Self {
            world,
            service,
            profiles,
        }
    }

    fn open_grabs(&self) -> Vec<Shared> {
        self.world
            .borrow()
            .grabs
            .iter()
            .filter(|g| !g.borrow().closed)
            .cloned()
            .collect()
    }

    fn open_nodes(&self) -> Vec<String> {
        self.open_grabs()
            .iter()
            .map(|g| g.borrow().node.name().to_owned())
            .collect()
    }

    fn logs(&self) -> Vec<String> {
        self.world.borrow().logs.clone()
    }

    fn add_profile(&self, name: &str, matches: &[&str], key: Code, mode: Mode) {
        let action = Action::timed(vec![key], Play::new(mode, 1), Delay::default());
        let profile = Profile {
            name: name.into(),
            matches: matches.iter().map(|m| (*m).to_owned()).collect(),
            buttons: BTreeMap::from([(BTN_SIDE, action)]),
        };
        let file = format!("{}.toml", name.to_lowercase().replace(' ', "-"));
        save(&profile, &self.profiles.join(file)).unwrap();
    }

    fn add_hold(&self, name: &str, matches: &[&str], key: Code) {
        self.add_profile(name, matches, key, Mode::Hold);
    }

    /// What the first grabbed mouse sends for a `BTN_SIDE` press right now.
    fn side_output(&self) -> Output {
        let grab = self.open_grabs()[0].clone();
        let mut state = grab.borrow_mut();
        let out = state.runner.key(BTN_SIDE, 1, 0.0);
        state.runner.key(BTN_SIDE, 0, 0.0);
        out
    }

    fn active(&self) -> String {
        self.service.state().active_profile
    }

    fn window(&mut self, class: &str, name: &str, title: &str) {
        self.service.set_active_window(class, name, title);
    }
}

#[test]
fn enable_grabs_every_physical_mouse() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.set_enabled(true);
    let names: BTreeSet<String> = h.open_nodes().into_iter().collect();
    assert_eq!(
        names,
        BTreeSet::from(["WL MOUSE".into(), "Keychron Mouse".into()])
    );
}

#[test]
fn mouse_with_a_button_held_is_grabbed_at_a_later_rescan() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.world.borrow_mut().held.insert(wl().key().clone());
    h.service.set_enabled(true);
    h.service.rescan();
    assert!(h.open_grabs().is_empty());
    let waits = h
        .logs()
        .iter()
        .filter(|l| l.contains("released") && l.contains("wait"))
        .count();
    assert_eq!(waits, 1);
    h.world.borrow_mut().held.clear();
    h.service.rescan();
    assert_eq!(h.open_nodes(), vec!["WL MOUSE"]);
}

#[test]
fn a_busy_mouse_is_logged_once_until_its_error_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    let busy = |h: &Harness, error: &str| {
        h.world
            .borrow_mut()
            .busy
            .insert(wl().key().clone(), error.to_owned());
    };
    let cannot = |h: &Harness| {
        h.logs()
            .iter()
            .filter(|l| l.contains("cannot grab"))
            .count()
    };
    busy(&h, "Device or resource busy");
    h.service.set_enabled(true);
    h.service.rescan();
    h.service.rescan();
    assert_eq!(cannot(&h), 1);
    busy(&h, "Permission denied");
    h.service.rescan();
    assert_eq!(cannot(&h), 2);
    h.world.borrow_mut().busy.clear();
    h.service.rescan();
    assert_eq!(h.open_nodes(), vec!["WL MOUSE"]);
}

#[test]
fn a_busy_mouse_that_comes_back_is_logged_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.world
        .borrow_mut()
        .busy
        .insert(wl().key().clone(), "Device or resource busy".into());
    h.service.set_enabled(true);
    h.world.borrow_mut().mice.clear(); // unplugged
    h.service.rescan();
    h.world.borrow_mut().mice.push(wl()); // plugged back, still busy
    h.service.rescan();
    let cannot = h
        .logs()
        .iter()
        .filter(|l| l.contains("cannot grab"))
        .count();
    assert_eq!(cannot, 2);
}

#[test]
fn disable_releases_every_grab() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.set_enabled(true);
    h.service.set_enabled(false);
    assert!(h.open_grabs().is_empty());
}

#[test]
fn state_is_persisted_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.add_hold("Desktop", &[], KEY_1);
    h.service.reload_profiles();
    h.service.set_default_profile(Some("Desktop")).unwrap();
    h.service.set_enabled(true);
    let saved = load_config(&dir.path().join("config.toml"));
    assert_eq!(
        saved,
        Config {
            enabled: true,
            default_profile: Some("Desktop".into()),
            ..Config::default()
        }
    );

    let mut h2 = Harness::new(&dir, vec![wl(), kc()]);
    h2.service.start();
    assert_eq!(h2.open_grabs().len(), 2);
    assert_eq!(h2.side_output(), vec![(KEY_1, 1)]);
}

#[test]
fn window_of_a_game_activates_its_profile_and_leaving_restores_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.add_hold("Desktop", &[], KEY_9);
    h.add_hold("Last Epoch", &["steam_app_899770"], KEY_1);
    h.service.reload_profiles();
    h.service.set_default_profile(Some("Desktop")).unwrap();
    h.service.set_enabled(true);

    h.window("steam_app_899770", "last epoch.exe", "");
    assert_eq!(h.active(), "Last Epoch");
    assert_eq!(h.side_output(), vec![(KEY_1, 1)]);

    h.window("google-chrome", "chrome", "");
    assert_eq!(h.active(), "Desktop");
    assert_eq!(h.side_output(), vec![(KEY_9, 1)]);
}

#[test]
fn window_match_is_case_insensitive_and_also_checks_resource_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("PoE", &["PathOfExile.exe"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_238960", "pathofexile.exe", "");
    assert_eq!(h.active(), "PoE");
}

#[test]
fn title_entry_matches_the_whole_title_in_any_case() {
    // Lutris/umu games without an id all get the class steam_app_default
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Diablo IV", &["title:Diablo IV"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_default", "steam_app_default", "diablo iv");
    assert_eq!(h.active(), "Diablo IV");
    h.window("steam_app_default", "steam_app_default", "Battle.net");
    assert_eq!(h.active(), "");
    h.window(
        "firefox",
        "firefox",
        "Diablo IV build guide — Mozilla Firefox",
    );
    assert_eq!(h.active(), "");
}

#[test]
fn title_match_wins_over_class_match() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Battle.net", &["steam_app_default"], KEY_1);
    h.add_hold("Diablo IV", &["title:Diablo IV"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_default", "steam_app_default", "Diablo IV");
    assert_eq!(h.active(), "Diablo IV");
    h.window("steam_app_default", "steam_app_default", "Battle.net");
    assert_eq!(h.active(), "Battle.net");
}

#[test]
fn plain_entry_also_matches_the_whole_title_and_the_title_wins() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Battle.net", &["steam_app_default"], KEY_1);
    h.add_hold("Diablo IV", &["diablo iv"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_default", "steam_app_default", "Diablo IV");
    assert_eq!(h.active(), "Diablo IV");
    h.window(
        "firefox",
        "firefox",
        "Diablo IV build guide — Mozilla Firefox",
    );
    assert_eq!(h.active(), "");
}

#[test]
fn title_entry_is_not_compared_to_the_class() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Odd", &["title:", "title:firefox"], KEY_1);
    h.service.reload_profiles();
    h.window("firefox", "firefox", "");
    assert_eq!(h.active(), "");
}

#[test]
fn title_changing_on_the_focused_window_switches_profile() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Diablo IV", &["title:Diablo IV"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_default", "steam_app_default", "Wine");
    h.window("steam_app_default", "steam_app_default", "Diablo IV");
    assert_eq!(h.active(), "Diablo IV");
    assert_eq!(h.service.state().window_title, "Diablo IV");
}

#[test]
fn state_lists_recent_windows_newest_first_without_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.window("steam_app_default", "steam_app_default", "Wine");
    h.window("steam_app_default", "steam_app_default", "Diablo IV"); // renamed
    h.window("firefox", "firefox", "Guide");
    h.window("steam_app_default", "steam_app_default", "Diablo IV");
    let recent = h.service.state().recent_windows;
    let rw = |c: &str, n: &str, t: &str| RecentWindow {
        class: c.into(),
        name: n.into(),
        title: t.into(),
    };
    assert_eq!(
        recent,
        vec![
            rw("steam_app_default", "steam_app_default", "Diablo IV"),
            rw("firefox", "firefox", "Guide")
        ]
    );
}

#[test]
fn recent_windows_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    for i in 0..RECENT_WINDOWS + 5 {
        h.window(&format!("app{i}"), "x", "");
    }
    let recent = h.service.state().recent_windows;
    assert_eq!(recent.len(), RECENT_WINDOWS);
    assert_eq!(recent[0].class, format!("app{}", RECENT_WINDOWS + 4));
}

#[test]
fn no_default_profile_means_buttons_unchanged_outside_games() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.add_hold("Last Epoch", &["steam_app_899770"], KEY_1);
    h.service.reload_profiles();
    h.service.set_enabled(true);
    h.window("konsole", "konsole", "");
    assert_eq!(h.active(), "");
    assert_eq!(h.side_output(), vec![(BTN_SIDE, 1)]);
}

#[test]
fn profile_switch_is_logged_once_with_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.add_hold("Last Epoch", &["steam_app_899770"], KEY_1);
    h.service.reload_profiles();
    h.window("steam_app_899770", "x", "");
    h.window("steam_app_899770", "x", "");
    let switches: Vec<String> = h
        .logs()
        .into_iter()
        .filter(|l| l.contains("steam_app_899770"))
        .collect();
    assert_eq!(
        switches,
        vec!["window steam_app_899770 -> profile Last Epoch"]
    );
}

#[test]
fn unknown_default_profile_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    assert!(
        h.service
            .set_default_profile(Some("nope"))
            .unwrap_err()
            .contains("nope")
    );
}

#[test]
fn broken_profile_file_is_logged_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    std::fs::create_dir_all(&h.profiles).unwrap();
    std::fs::write(h.profiles.join("broken.toml"), "name = ").unwrap();
    h.add_hold("Good", &[], KEY_1);
    h.service.reload_profiles();
    let names: Vec<String> = h
        .service
        .state()
        .profiles
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, vec!["Good"]);
    assert!(h.logs().iter().any(|l| l.contains("broken.toml")));
}

#[test]
fn duplicate_profile_name_keeps_the_first_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    std::fs::create_dir_all(&h.profiles).unwrap();
    std::fs::write(
        h.profiles.join("a.toml"),
        "name = \"Same\"\nmatch = [\"a\"]\n",
    )
    .unwrap();
    std::fs::write(
        h.profiles.join("b.toml"),
        "name = \"Same\"\nmatch = [\"b\"]\n",
    )
    .unwrap();
    h.service.reload_profiles();
    let profiles = h.service.state().profiles;
    assert_eq!(
        profiles,
        vec![ProfileSummary {
            name: "Same".into(),
            matches: vec!["a".into()]
        }]
    );
    assert!(
        h.logs()
            .iter()
            .any(|l| l == "skipping b.toml: duplicate profile name 'Same'")
    );
}

#[test]
fn reload_reapplies_the_active_profile() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.add_hold("Desktop", &[], KEY_1);
    h.service.reload_profiles();
    h.service.set_default_profile(Some("Desktop")).unwrap();
    h.service.set_enabled(true);
    h.add_hold("Desktop", &[], KEY_2);
    h.service.reload_profiles();
    assert_eq!(h.side_output(), vec![(KEY_2, 1)]);
}

#[test]
fn rescan_picks_up_replugged_mouse() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.service.set_enabled(true);
    assert!(h.open_grabs().is_empty());
    h.world.borrow_mut().mice = vec![wl()];
    h.service.rescan();
    assert_eq!(h.open_nodes(), vec!["WL MOUSE"]);
}

#[test]
fn unplugged_mouse_is_dropped_and_service_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.service.set_enabled(true);
    let grab = h.open_grabs()[0].clone();
    grab.borrow_mut().error = Some(GrabError::Lost("No such device".into()));
    h.service.on_ready(108);
    assert!(grab.borrow().closed);
    assert!(h.service.state().enabled);
    assert!(
        h.logs()
            .iter()
            .any(|l| l.contains("WL MOUSE") && l.contains("lost"))
    );
}

#[test]
fn unexpected_error_fails_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.set_enabled(true);
    h.open_grabs()[0].borrow_mut().error = Some(GrabError::Unexpected("boom".into()));
    let fd = 100
        + if h.open_grabs()[0].borrow().node.name() == "WL MOUSE" {
            8
        } else {
            3
        };
    h.service.on_ready(fd);
    assert!(h.open_grabs().is_empty());
    assert!(!h.service.state().enabled);
    assert!(!load_config(&dir.path().join("config.toml")).enabled);
    assert!(h.logs().iter().any(|l| l.contains("boom")));
}

#[test]
fn unexpected_error_in_tick_fails_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.service.set_enabled(true);
    h.open_grabs()[0].borrow_mut().tick_error = Some(GrabError::Unexpected("tick boom".into()));
    h.service.tick();
    assert!(h.open_grabs().is_empty());
    assert!(!h.service.state().enabled);
}

#[test]
fn tick_and_deadline_cover_every_grab() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.set_enabled(true);
    let grabs = h.open_grabs();
    grabs[0].borrow_mut().deadline = Some(5.0);
    grabs[1].borrow_mut().deadline = Some(2.0);
    assert_eq!(h.service.next_deadline(), Some(2.0));
    h.service.tick();
    assert!(grabs.iter().all(|g| g.borrow().ticks == 1));
}

#[test]
fn looping_on_any_mouse_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.set_enabled(true);
    assert!(!h.service.is_looping());
    let grabs = h.open_grabs();
    let toggle = Action::timed(vec![KEY_1], Play::new(Mode::Toggle, 1), Delay::fixed(100));
    let mut second = grabs[1].borrow_mut();
    second
        .runner
        .set_actions(HashMap::from([(BTN_SIDE, toggle)]));
    second.runner.key(BTN_SIDE, 1, 0.0);
    drop(second);
    assert!(h.service.is_looping());
    grabs[1].borrow_mut().runner.key(BTN_SIDE, 1, 0.5);
    assert!(!h.service.is_looping());
}

#[test]
fn button_records_are_logged_and_signalled() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.service.set_enabled(true);
    h.open_grabs()[0].borrow_mut().records = vec![ButtonRecord {
        source: BTN_SIDE,
        value: 1,
        output: vec![(KEY_1, 1)],
        timestamp: 0.0,
    }];
    h.service.on_ready(108);
    assert_eq!(
        h.world.borrow().buttons,
        vec![(wl().key().to_string(), "BTN_SIDE".into(), 1)]
    );
    assert!(
        h.logs()
            .iter()
            .any(|l| l == "BTN_SIDE down -> KEY_1 down [no profile] 0.00 ms")
    );
}

#[test]
fn unmapped_button_is_signalled_but_not_logged() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.service.set_enabled(true);
    h.open_grabs()[0].borrow_mut().records = vec![ButtonRecord {
        source: BTN_LEFT,
        value: 1,
        output: vec![(BTN_LEFT, 1)],
        timestamp: 0.0,
    }];
    let before = h.logs().len();
    h.service.on_ready(108);
    assert_eq!(h.world.borrow().buttons.len(), 1);
    assert_eq!(h.logs().len(), before);
}

#[test]
fn state_reports_grabbed_mice_profiles_and_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.add_hold("Last Epoch", &["steam_app_899770"], KEY_1);
    h.service.reload_profiles();
    h.service.set_enabled(true);
    h.window("steam_app_899770", "x", "");
    let state = h.service.state();
    assert_eq!(state.mice, vec!["WL MOUSE"]);
    assert_eq!(
        state.profiles,
        vec![ProfileSummary {
            name: "Last Epoch".into(),
            matches: vec!["steam_app_899770".into()]
        }]
    );
    assert_eq!(state.window_class, "steam_app_899770");
}

#[test]
fn state_json_has_the_python_daemon_keys() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::new(&dir, vec![]);
    let json = serde_json::to_value(h.service.state()).unwrap();
    let keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut expected = vec![
        "enabled",
        "default_profile",
        "active_profile",
        "window_class",
        "window_title",
        "recent_windows",
        "profiles",
        "mice",
        "buttons",
        "locked_profile", // added in the Rust port (tray / manual switch)
    ];
    let mut keys_sorted = keys.clone();
    keys_sorted.sort_unstable();
    expected.sort_unstable();
    assert_eq!(keys_sorted, expected);
}

#[test]
fn switching_profile_releases_keys_of_a_running_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.add_profile("Last Epoch", &["steam_app_899770"], KEY_1, Mode::Toggle);
    h.service.reload_profiles();
    h.service.set_enabled(true);
    h.window("steam_app_899770", "x", "");
    let grab = h.open_grabs()[0].clone();
    assert_eq!(
        grab.borrow_mut().runner.key(BTN_SIDE, 1, 0.0),
        vec![(KEY_1, 1)]
    ); // loop running
    h.window("konsole", "konsole", "");
    assert_eq!(grab.borrow().released, vec![(KEY_1, 0)]);
}

#[test]
fn detected_mice_are_reported_even_when_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl(), kc()]);
    h.service.start();
    let state = h.service.state();
    assert!(!state.enabled);
    assert_eq!(state.mice, vec!["WL MOUSE", "Keychron Mouse"]);
    assert!(h.open_grabs().is_empty());
}

#[test]
fn gui_is_told_about_every_focus_change_even_without_profile_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![]);
    h.service.take_changed();
    h.window("firefox", "firefox", "");
    assert!(h.service.take_changed());
    h.window("konsole", "konsole", "");
    assert!(h.service.take_changed());
    h.window("konsole", "konsole", "");
    assert!(!h.service.take_changed());
}

#[test]
fn state_lists_buttons_of_detected_mice() {
    let mut wl_keys = vec![KEY_UNKNOWN];
    wl_keys.extend(BTN_LEFT..=BTN_EXTRA);
    let wl = node("/dev/input/event8", "WL MOUSE", "36a7", "a868", &wl_keys);
    let big = node(
        "/dev/input/event9",
        "Big",
        "1234",
        "0001",
        &[0x110, 0x115, 0x116],
    );
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl, big]);
    h.service.start();
    assert_eq!(
        h.service.state().buttons,
        vec![
            "BTN_LEFT",
            "BTN_RIGHT",
            "BTN_MIDDLE",
            "BTN_SIDE",
            "BTN_EXTRA",
            "BTN_FORWARD",
            "BTN_BACK"
        ]
    );
}

#[test]
fn focus_change_within_the_same_profile_keeps_a_running_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![wl()]);
    h.add_profile(
        "Last Epoch",
        &["steam_app_899770", "last epoch.exe"],
        KEY_1,
        Mode::Toggle,
    );
    h.service.reload_profiles();
    h.service.set_enabled(true);
    h.window("steam_app_899770", "x", "");
    let grab = h.open_grabs()[0].clone();
    grab.borrow_mut().runner.key(BTN_SIDE, 1, 0.0); // loop running
    h.window("whatever", "last epoch.exe", ""); // same profile
    assert_eq!(grab.borrow().released, vec![]);
}

#[test]
fn mouse_function_of_a_keyboard_is_grabbed_but_not_shown() {
    let mut kb_mouse = node("/dev/input/event3", "K8 Mouse", "3434", "0d80", &[]);
    kb_mouse.keys = (0x110..0x118).collect();
    kb_mouse.on_keyboard = true;
    let mut wl = node("/dev/input/event8", "WL MOUSE", "36a7", "a868", &[]);
    wl.keys = (0x110..0x115).collect();
    let dir = tempfile::tempdir().unwrap();
    let mut h = Harness::new(&dir, vec![kb_mouse, wl]);
    h.service.set_enabled(true);
    let names: BTreeSet<String> = h.open_nodes().into_iter().collect();
    assert_eq!(
        names,
        BTreeSet::from(["K8 Mouse".into(), "WL MOUSE".into()])
    );
    let state = h.service.state();
    assert_eq!(state.mice, vec!["WL MOUSE"]);
    assert_eq!(
        state.buttons,
        vec![
            "BTN_LEFT",
            "BTN_RIGHT",
            "BTN_MIDDLE",
            "BTN_SIDE",
            "BTN_EXTRA"
        ]
    );
}

fn locking_harness(dir: &tempfile::TempDir) -> Harness {
    let mut h = Harness::new(dir, vec![wl()]);
    h.add_hold("Desktop", &[], KEY_9);
    h.add_hold("Diablo4", &["Diablo IV"], KEY_2);
    h.add_hold("Last Epoch", &["steam_app_899770"], KEY_1);
    h.service.reload_profiles();
    h.service.set_default_profile(Some("Desktop")).unwrap();
    h.service.set_enabled(true);
    h
}

#[test]
fn a_locked_profile_wins_over_the_focused_window_until_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = locking_harness(&dir);
    h.service.set_locked_profile(Some("Last Epoch")).unwrap();
    assert_eq!(h.active(), "Last Epoch");
    assert_eq!(h.side_output(), vec![(KEY_1, 1)]);
    h.window("steam_app_default", "", "Diablo IV");
    assert_eq!(h.active(), "Last Epoch");
    assert_eq!(h.service.state().locked_profile, "Last Epoch");
    h.service.set_locked_profile(None).unwrap();
    assert_eq!(h.active(), "Diablo4");
    assert!(h.service.set_locked_profile(Some("Nope")).is_err());
    assert_eq!(h.service.state().locked_profile, "");
}

#[test]
fn the_lock_survives_a_restart_and_a_deleted_profile_falls_back_to_automatic() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = locking_harness(&dir);
    h.service.set_locked_profile(Some("Diablo4")).unwrap();
    drop(h);
    let mut h = Harness::new(&dir, vec![wl()]);
    h.service.start();
    assert_eq!(h.active(), "Diablo4");
    std::fs::remove_file(h.profiles.join("diablo4.toml")).unwrap();
    h.service.reload_profiles();
    assert_eq!(h.active(), "Desktop");
}

#[test]
fn next_profile_locks_each_profile_in_turn_then_goes_back_to_automatic() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = locking_harness(&dir);
    h.window("steam_app_899770", "", "");
    let mut seen = Vec::new();
    for _ in 0..4 {
        h.service.next_profile();
        seen.push(h.service.state().locked_profile);
    }
    assert_eq!(seen, vec!["Desktop", "Diablo4", "Last Epoch", ""]);
    assert_eq!(h.active(), "Last Epoch"); // automatic again: the focused game
}

#[test]
fn extra_buttons_of_the_btn_misc_block_get_rows_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut many = wl();
    many.keys = [BTN_LEFT, BTN_RIGHT, BTN_MISC, BTN_MISC + 9, BTN_MISC + 10]
        .into_iter()
        .collect();
    let mut h = Harness::new(&dir, vec![many]);
    h.service.start();
    // BTN_0..BTN_9 are buttons on such mice; 0x10a.. is not a named button
    assert_eq!(
        h.service.state().buttons,
        vec!["BTN_0", "BTN_9", "BTN_LEFT", "BTN_RIGHT"]
    );
}
