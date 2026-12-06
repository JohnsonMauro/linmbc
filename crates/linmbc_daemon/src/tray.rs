//! The tray icon: an `org.kde.StatusNotifierItem` with a `com.canonical.dbusmenu`
//! menu, served on the daemon's own connection (zbus 6; no GTK, no second D-Bus
//! library), so it is there whenever the daemon runs.
//!
//! Menu: remapping on/off, the profile (automatic or locked to one), start at
//! login (when the systemd unit is there), open the window, quit. Left click opens the window, middle click turns remapping on or
//! off. KDE Plasma hosts it natively; desktops without a `StatusNotifierWatcher`
//! simply show no icon, and the window offers the same actions.
//!
//! Texts follow the window's language (`gui.toml`), read again each time the menu
//! is built, so a language switch in the window reaches the menu.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use linmbc_core::autostart;
use linmbc_core::i18n::{resolve, system_locale, tr_in};
use linmbc_core::settings::{load_settings, settings_path};
use serde::Serialize;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Structure, Type, Variant};

use crate::bus::{self, BUS_NAME, Command, Mailbox};

pub const ITEM_PATH: &str = "/StatusNotifierItem";
pub const MENU_PATH: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ICON: &str = "linmbc";
/// Breeze badge drawn over the icon while remapping is off.
const OFF_OVERLAY: &str = "media-playback-pause";
/// The dot drawn over the icon while a toggle loop or a repeat plays: Breeze's
/// positive green, ringed dark so it stands out on light and dark panels.
const DOT_FILL: [u8; 3] = [0x27, 0xae, 0x60];
const DOT_RING: [u8; 3] = [0x10, 0x3d, 0x22];
/// Square sizes offered to the host, which scales the badge to a corner.
const DOT_SIZES: [i32; 3] = [16, 24, 32];
/// The profile used outside games (named like this by the window).
const DEFAULT_PROFILE: &str = "Default";

const ROOT: i32 = 0;
const REMAPPING: i32 = 1;
const PROFILE_MENU: i32 = 3;
const OPEN: i32 = 5;
const QUIT: i32 = 6;
const AUTOSTART: i32 = 7;
const AUTOSTART_SEPARATOR: i32 = 8;
const AUTOMATIC: i32 = 100;
const FIRST_PROFILE: i32 = 101;

/// What the menu and tooltip show; the main loop sets it on every state change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayState {
    pub enabled: bool,
    pub profiles: Vec<String>,
    /// "" = automatic.
    pub locked: String,
    pub active: String,
    /// A toggle loop or a repeat is playing: the icon gets a dot.
    pub looping: bool,
}

#[derive(Debug, Default)]
struct Shared {
    state: TrayState,
    /// The daemon starts at login; `None` = cannot be told (no systemd unit).
    autostart: Option<bool>,
    /// Bumped whenever the layout changes (dbusmenu clients cache by it).
    revision: u32,
}

type SharedState = Arc<Mutex<Shared>>;
/// `a(iiay)`: icon images (width, height, ARGB32 bytes in network order).
type Pixmaps = Vec<(i32, i32, Vec<u8>)>;

/// A filled circle with a ring, anti-aliased by 4x4 supersampling.
fn dot(size: i32) -> (i32, i32, Vec<u8>) {
    const SAMPLES: i32 = 4;
    let extent = f64::from(size);
    let center = extent / 2.0;
    let outer = center - 0.5;
    let inner = outer - (extent / 8.0).max(1.0);
    let mut bytes = Vec::with_capacity(usize::try_from(size * size * 4).unwrap_or(0));
    for y in 0..size {
        for x in 0..size {
            let (mut ring, mut fill) = (0, 0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = f64::from(x) + (f64::from(sx) + 0.5) / f64::from(SAMPLES);
                    let py = f64::from(y) + (f64::from(sy) + 0.5) / f64::from(SAMPLES);
                    let distance = (px - center).hypot(py - center);
                    if distance <= inner {
                        fill += 1;
                    } else if distance <= outer {
                        ring += 1;
                    }
                }
            }
            let covered = ring + fill;
            let colour = if fill >= ring { DOT_FILL } else { DOT_RING };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let alpha = (covered * 255 / (SAMPLES * SAMPLES)) as u8;
            bytes.extend_from_slice(&[alpha, colour[0], colour[1], colour[2]]);
        }
    }
    (size, size, bytes)
}

/// What the icon carries: the pause badge while off, the dot while a loop plays.
fn overlay(state: &TrayState) -> (&'static str, Pixmaps) {
    if !state.enabled {
        (OFF_OVERLAY, Vec::new())
    } else if state.looping {
        ("", DOT_SIZES.iter().map(|size| dot(*size)).collect())
    } else {
        ("", Vec::new())
    }
}

fn snapshot(shared: &SharedState) -> (TrayState, Option<bool>, u32) {
    let guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    (guard.state.clone(), guard.autostart, guard.revision)
}

/// Store what systemd says now; true (and a new revision) when it changed.
fn store_autostart(shared: &SharedState, autostart: Option<bool>) -> Option<u32> {
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.autostart == autostart {
        return None;
    }
    guard.autostart = autostart;
    guard.revision = guard.revision.wrapping_add(1);
    Some(guard.revision)
}

// --- the menu, as plain data (unit-tested) ---------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Toggle {
    Check(bool),
    Radio(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Separator,
    Item {
        label: String,
        toggle: Option<Toggle>,
        children: Vec<i32>,
    },
}

/// What a click on a menu entry asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Click {
    ToggleEnabled,
    /// `None` = automatic (by window).
    Lock(Option<String>),
    /// Start at login: on when off, off when on.
    ToggleAutostart,
    Open,
    Quit,
}

fn language() -> String {
    resolve(&load_settings(&settings_path()).language, &system_locale())
}

fn profile_label(language: &str, name: &str) -> String {
    if name == DEFAULT_PROFILE {
        tr_in(language, "profiles.default")
    } else {
        name.to_owned()
    }
}

fn item(label: String, toggle: Option<Toggle>, children: Vec<i32>) -> Entry {
    Entry::Item {
        label,
        toggle,
        children,
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn profile_id(index: usize) -> i32 {
    FIRST_PROFILE + index as i32
}

fn menu(state: &TrayState, autostart: Option<bool>, language: &str) -> BTreeMap<i32, Entry> {
    let tr = |key: &str| tr_in(language, key);
    let current = if state.locked.is_empty() {
        tr("lock.auto")
    } else {
        profile_label(language, &state.locked)
    };
    let mut entries = BTreeMap::new();
    let mut top = vec![REMAPPING, 2, PROFILE_MENU, 4];
    if let Some(on) = autostart {
        top.extend([AUTOSTART, AUTOSTART_SEPARATOR]);
        let label = tr("autostart.label");
        entries.insert(AUTOSTART, item(label, Some(Toggle::Check(on)), vec![]));
        entries.insert(AUTOSTART_SEPARATOR, Entry::Separator);
    }
    top.extend([OPEN, QUIT]);
    entries.insert(ROOT, item(String::new(), None, top));
    entries.insert(
        REMAPPING,
        item(
            tr("tray.remapping"),
            Some(Toggle::Check(state.enabled)),
            vec![],
        ),
    );
    entries.insert(2, Entry::Separator);
    let mut profile_ids = vec![AUTOMATIC];
    entries.insert(
        AUTOMATIC,
        item(
            tr("lock.auto"),
            Some(Toggle::Radio(state.locked.is_empty())),
            vec![],
        ),
    );
    for (index, name) in state.profiles.iter().enumerate() {
        let id = profile_id(index);
        profile_ids.push(id);
        let chosen = Some(Toggle::Radio(*name == state.locked));
        entries.insert(id, item(profile_label(language, name), chosen, vec![]));
    }
    let title = format!("{}: {current}", tr("lock.label"));
    entries.insert(PROFILE_MENU, item(title, None, profile_ids));
    entries.insert(4, Entry::Separator);
    entries.insert(OPEN, item(tr("tray.open"), None, vec![]));
    entries.insert(QUIT, item(tr("tray.quit"), None, vec![]));
    entries
}

fn click(id: i32, state: &TrayState) -> Option<Click> {
    match id {
        REMAPPING => Some(Click::ToggleEnabled),
        AUTOMATIC => Some(Click::Lock(None)),
        AUTOSTART => Some(Click::ToggleAutostart),
        OPEN => Some(Click::Open),
        QUIT => Some(Click::Quit),
        _ => {
            let index = usize::try_from(id.checked_sub(FIRST_PROFILE)?).ok()?;
            state
                .profiles
                .get(index)
                .cloned()
                .map(|name| Click::Lock(Some(name)))
        }
    }
}

fn tooltip(state: &TrayState, language: &str) -> String {
    let tr = |key: &str| tr_in(language, key);
    let on_off = tr(if state.enabled {
        "state.on"
    } else {
        "state.off"
    });
    let profile = if state.active.is_empty() {
        tr("status.no_profile")
    } else {
        profile_label(language, &state.active)
    };
    let text = format!("{on_off}\n{}: {profile}", tr("lock.label"));
    if state.looping {
        format!("{text}\n{}", tr("tray.looping"))
    } else {
        text
    }
}

// --- dbusmenu wire format -------------------------------------------------------

type Properties = HashMap<String, Variant<'static>>;

/// `(ia{sv}av)`: an item, its properties and its children (each a variant
/// holding the same structure).
#[derive(Debug, Serialize, Type)]
pub struct Layout {
    id: i32,
    properties: Properties,
    children: Vec<Variant<'static>>,
}

impl Layout {
    fn into_variant(self) -> Option<Variant<'static>> {
        Structure::builder()
            .add_field(self.id)
            .add_field(self.properties)
            .add_field(self.children)
            .build()
            .ok()
            .map(Variant::from)
    }
}

fn properties(id: i32, entry: &Entry, wanted: &[String]) -> Properties {
    let mut props: Vec<(&str, Variant<'static>)> = Vec::new();
    match entry {
        Entry::Separator => props.push(("type", Variant::from("separator".to_owned()))),
        Entry::Item {
            label,
            toggle,
            children,
        } => {
            if id != ROOT {
                props.push(("label", Variant::from(label.clone())));
            }
            if !children.is_empty() {
                props.push(("children-display", Variant::from("submenu".to_owned())));
            }
            match toggle {
                Some(Toggle::Check(on)) => {
                    props.push(("toggle-type", Variant::from("checkmark".to_owned())));
                    props.push(("toggle-state", Variant::from(i32::from(*on))));
                }
                Some(Toggle::Radio(on)) => {
                    props.push(("toggle-type", Variant::from("radio".to_owned())));
                    props.push(("toggle-state", Variant::from(i32::from(*on))));
                }
                None => {}
            }
        }
    }
    props
        .into_iter()
        .filter(|(name, _)| wanted.is_empty() || wanted.iter().any(|w| w == name))
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// `depth` < 0: everything below `id`; 0: `id` alone.
fn layout(menu: &BTreeMap<i32, Entry>, id: i32, depth: i32, wanted: &[String]) -> Option<Layout> {
    let entry = menu.get(&id)?;
    let children = match entry {
        Entry::Item { children, .. } if depth != 0 => children
            .iter()
            .filter_map(|child| layout(menu, *child, depth - 1, wanted))
            .filter_map(Layout::into_variant)
            .collect(),
        _ => Vec::new(),
    };
    Some(Layout {
        id,
        properties: properties(id, entry, wanted),
        children,
    })
}

// --- the served objects ---------------------------------------------------------

/// The window, started outside the daemon's service (a restart of the daemon
/// must not close it): through systemd when it is there, else directly.
fn open_window() {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("linmbc")))
        .filter(|path| path.is_file());
    let program = sibling.unwrap_or_else(|| PathBuf::from("linmbc"));
    let through_systemd = std::process::Command::new("systemd-run")
        .args(["--user", "--quiet", "--collect", "--"])
        .arg(&program)
        .status()
        .is_ok_and(|status| status.success());
    if !through_systemd && let Ok(mut child) = std::process::Command::new(&program).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// Turn starting at login on or off from the menu; the result goes to the log.
async fn toggle_autostart(shared: &SharedState, mailbox: &Mailbox) {
    let Some(on) = snapshot(shared).1 else {
        return;
    };
    let line = match autostart::set_enabled(!on) {
        Ok(()) if on => "tray: will not start at login".to_owned(),
        Ok(()) => "tray: will start at login".to_owned(),
        Err(error) => format!("tray: {error}"),
    };
    store_autostart(shared, autostart::is_enabled());
    let _ = mailbox.ask(|done| Command::Log(line, done)).await;
}

async fn run(mailbox: &Mailbox, click: Click) {
    let _ = match click {
        Click::ToggleEnabled => mailbox.ask(Command::ToggleEnabled).await,
        Click::Lock(name) => mailbox
            .ask(|done| Command::SetProfileLock(name, done))
            .await
            .map(|_| ()),
        Click::Quit => {
            // the open window would start the daemon again on seeing it gone
            bus::close_open_window(mailbox).await;
            mailbox.ask(Command::Quit).await
        }
        // needs the menu's shared state: handled by `Menu::clicked`
        Click::ToggleAutostart => Ok(()),
        Click::Open => {
            open_window();
            Ok(())
        }
    };
}

#[derive(Debug)]
pub struct Item {
    shared: SharedState,
    mailbox: Mailbox,
}

// D-Bus methods and properties take `&self` and their arguments as the interface
// declares them, whether used or not.
#[allow(
    clippy::unused_self,
    clippy::unnecessary_literal_bound,
    clippy::needless_pass_by_value
)]
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "Hardware"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "linmbc"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "LinMBC"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ICON
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmaps {
        Vec::new()
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        overlay(&snapshot(&self.shared).0).0
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Pixmaps {
        overlay(&snapshot(&self.shared).0).1
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Pixmaps {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Pixmaps, String, String) {
        let state = snapshot(&self.shared).0;
        let text = tooltip(&state, &language());
        (ICON.to_owned(), Vec::new(), "LinMBC".to_owned(), text)
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).unwrap_or_default()
    }

    /// Left click.
    async fn activate(&self, x: i32, y: i32) {
        let _ = (x, y); // where the click was: unused
        run(&self.mailbox, Click::Open).await;
    }

    /// Middle click.
    async fn secondary_activate(&self, x: i32, y: i32) {
        let _ = (x, y);
        run(&self.mailbox, Click::ToggleEnabled).await;
    }

    /// The host shows the exported menu itself.
    fn context_menu(&self, x: i32, y: i32) {
        let _ = (x, y);
    }

    fn scroll(&self, delta: i32, orientation: &str) {
        let _ = (delta, orientation);
    }

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_overlay_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[derive(Debug)]
pub struct Menu {
    shared: SharedState,
    mailbox: Mailbox,
}

impl Menu {
    async fn clicked(&self, action: Click, emitter: &SignalEmitter<'_>) {
        if action != Click::ToggleAutostart {
            run(&self.mailbox, action).await;
            return;
        }
        toggle_autostart(&self.shared, &self.mailbox).await;
        let revision = snapshot(&self.shared).2;
        let _ = Self::layout_updated(emitter, revision, ROOT).await;
    }
}

// D-Bus methods and properties take `&self` and their arguments as the interface
// declares them, whether used or not.
#[allow(
    clippy::unused_self,
    clippy::unnecessary_literal_bound,
    clippy::needless_pass_by_value
)]
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Layout)> {
        let (state, autostart, revision) = snapshot(&self.shared);
        let entries = menu(&state, autostart, &language());
        layout(&entries, parent_id, recursion_depth, &property_names)
            .map(|tree| (revision, tree))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no menu item {parent_id}")))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        let (state, autostart, _) = snapshot(&self.shared);
        let entries = menu(&state, autostart, &language());
        entries
            .iter()
            .filter(|(id, _)| ids.is_empty() || ids.contains(id))
            .map(|(id, entry)| (*id, properties(*id, entry, &property_names)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<Variant<'static>> {
        let (state, autostart, _) = snapshot(&self.shared);
        let entries = menu(&state, autostart, &language());
        let entry = entries
            .get(&id)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no menu item {id}")))?;
        properties(id, entry, std::slice::from_ref(&name))
            .remove(&name)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no property {name}")))
    }

    async fn event(
        &self,
        id: i32,
        event_id: String,
        data: OwnedVariant,
        timestamp: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let _ = (data, timestamp);
        if event_id != "clicked" {
            return;
        }
        let state = snapshot(&self.shared).0;
        if let Some(action) = click(id, &state) {
            self.clicked(action, &emitter).await;
        }
    }

    async fn event_group(
        &self,
        events: Vec<(i32, String, OwnedVariant, u32)>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> Vec<i32> {
        let state = snapshot(&self.shared).0;
        let mut unknown = Vec::new();
        for (id, event_id, _, _) in events {
            match click(id, &state) {
                Some(action) if event_id == "clicked" => self.clicked(action, &emitter).await,
                Some(_) => {}
                None => unknown.push(id),
            }
        }
        unknown
    }

    /// Opening the menu: reread "start at login" (the window may have changed it).
    async fn about_to_show(
        &self,
        id: i32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> bool {
        if id != ROOT {
            return false;
        }
        let Some(revision) = store_autostart(&self.shared, autostart::is_enabled()) else {
            return false;
        };
        let _ = Self::layout_updated(&emitter, revision, ROOT).await;
        true
    }

    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let _ = ids;
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// The main loop's handle: builds the served objects and tells hosts about changes.
#[derive(Debug, Clone)]
pub struct Tray {
    shared: SharedState,
}

impl Tray {
    pub fn new() -> Self {
        let shared = SharedState::default();
        store_autostart(&shared, autostart::is_enabled());
        Self { shared }
    }

    pub fn objects(&self, mailbox: &Mailbox) -> (Item, Menu) {
        let item = Item {
            shared: Arc::clone(&self.shared),
            mailbox: mailbox.clone(),
        };
        let menu = Menu {
            shared: Arc::clone(&self.shared),
            mailbox: mailbox.clone(),
        };
        (item, menu)
    }

    /// New state from the main loop; signals the host only when something shown changed.
    pub fn update(&self, connection: &Connection, state: TrayState) {
        let revision = {
            let mut guard = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.state == state {
                return;
            }
            guard.state = state;
            guard.revision = guard.revision.wrapping_add(1);
            guard.revision
        };
        // A lost signal (no host, bus gone) must never take the daemon down.
        let _ = zbus::block_on(async {
            if let Ok(menu) = SignalEmitter::new(connection, MENU_PATH) {
                let _ = Menu::layout_updated(&menu, revision, ROOT).await;
            }
            if let Ok(item) = SignalEmitter::new(connection, ITEM_PATH) {
                let _ = Item::new_tool_tip(&item).await;
                let _ = Item::new_overlay_icon(&item).await;
            }
            Ok::<(), zbus::Error>(())
        });
    }
}

/// Ask the desktop's `StatusNotifierWatcher` to show the icon; `Err` when there is
/// none (no tray on this desktop).
pub fn register(connection: &Connection) -> Result<(), String> {
    zbus::block_on(connection.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &(BUS_NAME,),
    ))
    .map(|_| ())
    .map_err(|error| format!("no tray on this desktop ({error}); the window has the same controls"))
}

/// Register again whenever a new watcher appears (Plasma's shell restarted).
pub fn keep_registered(connection: Connection) {
    std::thread::spawn(move || {
        zbus::block_on(async {
            use futures_util::StreamExt;
            let Ok(dbus) = zbus::fdo::DBusProxy::new(&connection).await else {
                return;
            };
            let Ok(mut owners) = dbus
                .receive_name_owner_changed_with_args(&[(0, WATCHER)])
                .await
            else {
                return;
            };
            while let Some(change) = owners.next().await {
                let has_owner = change.args().is_ok_and(|args| args.new_owner().is_some());
                if has_owner {
                    let _ = connection
                        .call_method(
                            Some(WATCHER),
                            WATCHER_PATH,
                            Some(WATCHER),
                            "RegisterStatusNotifierItem",
                            &(BUS_NAME,),
                        )
                        .await;
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> TrayState {
        TrayState {
            enabled: true,
            profiles: vec!["Default".into(), "Diablo4".into()],
            locked: "Diablo4".into(),
            active: "Diablo4".into(),
            looping: false,
        }
    }

    fn label(entries: &BTreeMap<i32, Entry>, id: i32) -> String {
        match &entries[&id] {
            Entry::Item { label, .. } => label.clone(),
            Entry::Separator => "---".into(),
        }
    }

    #[test]
    fn menu_shows_the_switch_the_profiles_and_the_lock() {
        let entries = menu(&state(), None, "en");
        assert_eq!(label(&entries, REMAPPING), "Remapping");
        assert_eq!(label(&entries, PROFILE_MENU), "Profile: Diablo4");
        assert_eq!(label(&entries, AUTOMATIC), "Automatic (by window)");
        assert_eq!(label(&entries, FIRST_PROFILE), "Default (outside games)");
        let radio = |id| match &entries[&id] {
            Entry::Item { toggle, .. } => toggle.clone(),
            Entry::Separator => None,
        };
        assert_eq!(radio(AUTOMATIC), Some(Toggle::Radio(false)));
        assert_eq!(radio(FIRST_PROFILE + 1), Some(Toggle::Radio(true)));
        assert_eq!(radio(REMAPPING), Some(Toggle::Check(true)));
        assert_eq!(
            label(&menu(&state(), None, "pt_BR"), OPEN),
            "Abrir o LinMBC"
        );
    }

    #[test]
    fn start_at_login_shows_only_when_systemd_can_tell() {
        let without = menu(&state(), None, "en");
        assert!(!without.contains_key(&AUTOSTART));
        assert_eq!(layout(&without, ROOT, -1, &[]).unwrap().children.len(), 6);
        let with = menu(&state(), Some(false), "pt_BR");
        assert_eq!(label(&with, AUTOSTART), "Iniciar com o sistema");
        assert!(matches!(
            &with[&AUTOSTART],
            Entry::Item {
                toggle: Some(Toggle::Check(false)),
                ..
            }
        ));
        assert_eq!(label(&with, AUTOSTART_SEPARATOR), "---");
        assert_eq!(layout(&with, ROOT, -1, &[]).unwrap().children.len(), 8);
        assert_eq!(click(AUTOSTART, &state()), Some(Click::ToggleAutostart));
    }

    #[test]
    fn a_new_autostart_answer_bumps_the_revision_once() {
        let shared = SharedState::default();
        let first = store_autostart(&shared, Some(true));
        assert!(first.is_some());
        assert_eq!(store_autostart(&shared, Some(true)), None);
        assert_ne!(store_autostart(&shared, Some(false)), first);
        assert_eq!(snapshot(&shared).1, Some(false));
    }

    #[test]
    fn clicks_map_to_commands_and_unknown_ids_to_nothing() {
        let s = state();
        assert_eq!(click(REMAPPING, &s), Some(Click::ToggleEnabled));
        assert_eq!(click(AUTOMATIC, &s), Some(Click::Lock(None)));
        assert_eq!(
            click(FIRST_PROFILE + 1, &s),
            Some(Click::Lock(Some("Diablo4".into())))
        );
        assert_eq!(click(FIRST_PROFILE + 2, &s), None);
        assert_eq!(click(PROFILE_MENU, &s), None);
        assert_eq!(click(-5, &s), None);
        assert_eq!(click(QUIT, &s), Some(Click::Quit));
    }

    #[test]
    fn layout_nests_children_and_honours_depth_and_property_filter() {
        let entries = menu(&state(), None, "en");
        let all = layout(&entries, ROOT, -1, &[]).unwrap();
        assert_eq!(all.children.len(), 6);
        assert_eq!(
            all.properties["children-display"],
            Variant::from("submenu".to_owned())
        );
        let shallow = layout(&entries, ROOT, 0, &[]).unwrap();
        assert_eq!(shallow.children.len(), 0);
        let labels_only = layout(&entries, REMAPPING, -1, &["label".to_owned()]).unwrap();
        assert_eq!(
            labels_only.properties.keys().collect::<Vec<_>>(),
            vec!["label"]
        );
        assert!(layout(&entries, 999, -1, &[]).is_none());
    }

    #[test]
    fn layout_has_the_dbusmenu_signature() {
        assert_eq!(Layout::SIGNATURE.to_string(), "(ia{sv}av)");
    }

    #[test]
    fn tooltip_says_on_or_off_and_the_profile() {
        let mut s = state();
        assert_eq!(tooltip(&s, "en"), "Remapping is on\nProfile: Diablo4");
        s.enabled = false;
        s.active = String::new();
        assert!(tooltip(&s, "en").starts_with("Remapping is off\n"));
    }

    #[test]
    fn a_playing_loop_shows_a_dot_and_says_so() {
        let mut s = state();
        assert_eq!(overlay(&s), ("", Vec::new()));
        s.looping = true;
        let (name, pixmaps) = overlay(&s);
        assert_eq!(name, "", "a name would win over the pixmap");
        assert_eq!(pixmaps.len(), DOT_SIZES.len());
        assert_eq!(
            tooltip(&s, "en"),
            "Remapping is on\nProfile: Diablo4\nMacro running"
        );
        s.enabled = false;
        assert_eq!(overlay(&s), (OFF_OVERLAY, Vec::new()), "off wins");
    }

    #[test]
    fn the_dot_is_a_green_disc_with_a_dark_ring_on_clear_corners() {
        let (width, height, bytes) = dot(16);
        assert_eq!((width, height, bytes.len()), (16, 16, 16 * 16 * 4));
        let pixel = |x: usize, y: usize| &bytes[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4];
        assert_eq!(pixel(8, 8), [255, DOT_FILL[0], DOT_FILL[1], DOT_FILL[2]]);
        assert_eq!(pixel(8, 0)[1..], DOT_RING, "the edge is the ring");
        assert_eq!(pixel(0, 0)[0], 0, "corners are transparent");
        assert_eq!(pixel(15, 15)[0], 0);
    }
}
