//! The GUI's side of D-Bus: a thread that talks to linmbc-daemon and hands
//! results to the window through a channel (then asks egui to repaint).
//!
//! zbus 6 is async only: the thread runs one `zbus::block_on` with a loop over
//! the window's requests, the daemon's signals and the bus name's owner.

use std::sync::mpsc;

use futures_channel::mpsc as async_mpsc;
use futures_util::stream::{BoxStream, StreamExt, select_all};
use linmbc_core::autostart;
use serde::Deserialize;
use zbus::Connection;
use zbus::proxy::CacheProperties;

pub const BUS_NAME: &str = "io.github.johnsonmauro.LinMBC";
pub const SYSTEMD_UNIT: &str = linmbc_core::autostart::UNIT;

#[zbus::proxy(
    interface = "io.github.johnsonmauro.LinMBC.Daemon",
    default_service = "io.github.johnsonmauro.LinMBC",
    default_path = "/io/github/johnsonmauro/LinMBC"
)]
trait Daemon {
    fn get_state(&self) -> zbus::Result<String>;
    fn set_enabled(&self, enabled: bool) -> zbus::Result<()>;
    fn set_default_profile(&self, name: &str) -> zbus::Result<()>;
    fn set_profile_lock(&self, name: &str) -> zbus::Result<()>;
    fn reload_profiles(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn state_changed(&self, state: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn log(&self, line: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn button(&self, device_key: String, button: String, value: i32) -> zbus::Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct RecentWindow {
    pub class: String,
    pub name: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct ProfileSummary {
    pub name: String,
    #[serde(rename = "match")]
    pub matches: Vec<String>,
}

/// `GetState` / `StateChanged`, as the daemon sends it (missing keys default).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct DaemonState {
    pub enabled: bool,
    pub default_profile: String,
    /// "" = automatic (by window).
    pub locked_profile: String,
    pub active_profile: String,
    pub window_class: String,
    pub window_title: String,
    pub recent_windows: Vec<RecentWindow>,
    pub profiles: Vec<ProfileSummary>,
    pub mice: Vec<String>,
    pub buttons: Vec<String>,
    pub log_path: String,
}

impl DaemonState {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }
}

/// What the window asks of the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Refresh,
    SetEnabled(bool),
    SetDefaultProfile(String),
    /// "" = automatic (by window).
    SetProfileLock(String),
    ReloadProfiles,
    StartDaemon,
    /// Whether the daemon starts at login (answered with `Event::Autostart`).
    ReadAutostart,
    SetAutostart(bool),
}

/// What the window hears back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    State(DaemonState),
    Log(String),
    Button {
        device: String,
        button: String,
        value: i32,
    },
    /// The daemon's bus name has an owner (true) or lost it.
    Available(bool),
    /// The daemon starts at login; `None`: cannot be told (no systemd unit).
    Autostart(Option<bool>),
    Error(String),
}

/// Handle kept by the window.
#[derive(Debug)]
pub struct Client {
    requests: async_mpsc::UnboundedSender<Request>,
    events: mpsc::Receiver<Event>,
}

impl Client {
    /// Start the D-Bus thread; `wake` is called after each event (egui repaint).
    pub fn spawn(wake: impl Fn() + Send + 'static) -> Self {
        let (requests, request_rx) = async_mpsc::unbounded();
        let (event_tx, events) = mpsc::channel();
        let send = move |event: Event| {
            let _ = event_tx.send(event);
            wake();
        };
        std::thread::Builder::new()
            .name("linmbc-dbus".into())
            .spawn(move || {
                if let Err(error) = zbus::block_on(run(request_rx, &send)) {
                    send(Event::Error(error.to_string()));
                    send(Event::Available(false));
                }
            })
            .ok();
        Self { requests, events }
    }

    /// A client whose requests go nowhere (tests).
    pub fn detached() -> (
        Self,
        async_mpsc::UnboundedReceiver<Request>,
        mpsc::Sender<Event>,
    ) {
        let (requests, request_rx) = async_mpsc::unbounded();
        let (event_tx, events) = mpsc::channel();
        (Self { requests, events }, request_rx, event_tx)
    }

    pub fn send(&self, request: Request) {
        let _ = self.requests.unbounded_send(request);
    }

    pub fn drain(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

enum Incoming {
    Request(Request),
    State(String),
    Log(String),
    Button(String, String, i32),
    Owner(bool),
}

async fn run(
    requests: async_mpsc::UnboundedReceiver<Request>,
    send: &impl Fn(Event),
) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let daemon = DaemonProxy::builder(&connection)
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let bus = zbus::fdo::DBusProxy::new(&connection).await?;

    let states = daemon
        .receive_state_changed()
        .await?
        .filter_map(|s| async move { s.args().ok().map(|a| Incoming::State(a.state)) });
    let logs = daemon
        .receive_log()
        .await?
        .filter_map(|s| async move { s.args().ok().map(|a| Incoming::Log(a.line)) });
    let buttons = daemon.receive_button().await?.filter_map(|s| async move {
        s.args()
            .ok()
            .map(|a| Incoming::Button(a.device_key, a.button, a.value))
    });
    let owners = bus
        .receive_name_owner_changed_with_args(&[(0, BUS_NAME)])
        .await?
        .filter_map(|s| async move {
            s.args()
                .ok()
                .map(|a| Incoming::Owner(a.new_owner().is_some()))
        });
    let streams: Vec<BoxStream<'static, Incoming>> = vec![
        requests.map(Incoming::Request).boxed(),
        states.boxed(),
        logs.boxed(),
        buttons.boxed(),
        owners.boxed(),
    ];
    let mut incoming = select_all(streams);

    let name = zbus::names::BusName::try_from(BUS_NAME)?;
    let available = bus.name_has_owner(name).await.unwrap_or(false);
    send(Event::Available(available));
    if available {
        refresh(&daemon, send).await;
    }

    while let Some(item) = incoming.next().await {
        match item {
            Incoming::Request(request) => handle(&daemon, request, send).await,
            Incoming::State(json) => match DaemonState::parse(&json) {
                Ok(state) => send(Event::State(state)),
                Err(error) => send(Event::Error(error)),
            },
            Incoming::Log(line) => send(Event::Log(line)),
            Incoming::Button(device, button, value) => {
                send(Event::Button {
                    device,
                    button,
                    value,
                });
            }
            Incoming::Owner(up) => {
                send(Event::Available(up));
                if up {
                    refresh(&daemon, send).await;
                }
            }
        }
    }
    Ok(())
}

async fn refresh(daemon: &DaemonProxy<'_>, send: &impl Fn(Event)) {
    match daemon.get_state().await {
        Ok(json) => match DaemonState::parse(&json) {
            Ok(state) => send(Event::State(state)),
            Err(error) => send(Event::Error(error)),
        },
        Err(error) => send(Event::Error(message(&error))),
    }
}

async fn handle(daemon: &DaemonProxy<'_>, request: Request, send: &impl Fn(Event)) {
    let result = match request {
        Request::Refresh => {
            refresh(daemon, send).await;
            Ok(())
        }
        Request::SetEnabled(enabled) => daemon.set_enabled(enabled).await,
        Request::SetDefaultProfile(name) => daemon.set_default_profile(&name).await,
        Request::SetProfileLock(name) => daemon.set_profile_lock(&name).await,
        Request::ReloadProfiles => daemon.reload_profiles().await,
        Request::StartDaemon => {
            if !start_daemon() {
                send(Event::Error("could not start linmbc-daemon".into()));
            }
            Ok(())
        }
        Request::ReadAutostart => {
            send(Event::Autostart(autostart::is_enabled()));
            Ok(())
        }
        Request::SetAutostart(enabled) => {
            if let Err(error) = autostart::set_enabled(enabled) {
                send(Event::Error(error));
            }
            send(Event::Autostart(autostart::is_enabled()));
            Ok(())
        }
    };
    if let Err(error) = result {
        send(Event::Error(message(&error)));
    }
}

/// The daemon's own text for its errors ("unknown profile: 'nope'").
fn message(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(text), _) => text.clone(),
        other => other.to_string(),
    }
}

/// Start the daemon through its systemd user unit; without one (a source
/// checkout), spawn the `linmbc-daemon` built next to this program.
pub fn start_daemon() -> bool {
    // --no-block: the unit is Type=dbus, so a blocking start would wait for the bus name.
    let systemd = std::process::Command::new("systemctl")
        .args(["--user", "--no-block", "start", SYSTEMD_UNIT])
        .status()
        .is_ok_and(|s| s.success());
    if systemd {
        return true;
    }
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("linmbc-daemon")))
        .filter(|path| path.is_file());
    sibling.is_some_and(|path| std::process::Command::new(path).spawn().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_json_from_the_daemon_is_read() {
        let json = r#"{"enabled": true, "default_profile": "Default", "active_profile": "Diablo4",
            "window_class": "diablo iv.exe", "window_title": "Diablo IV",
            "recent_windows": [{"class": "linmbc", "name": "linmbc", "title": "LinMBC"}],
            "profiles": [{"name": "Diablo4", "match": ["title:Diablo IV"]}],
            "mice": ["WL WLMOUSE MINI PRO 8K RECEIVER"], "buttons": ["BTN_LEFT", "BTN_SIDE"],
            "log_path": "/tmp/daemon.log"}"#;
        let state = DaemonState::parse(json).unwrap();
        assert!(state.enabled);
        assert_eq!(state.active_profile, "Diablo4");
        assert_eq!(state.recent_windows[0].title, "LinMBC");
        assert_eq!(state.profiles[0].matches, vec!["title:Diablo IV"]);
        assert_eq!(state.buttons, vec!["BTN_LEFT", "BTN_SIDE"]);
    }

    #[test]
    fn missing_and_unknown_keys_are_tolerated() {
        let state = DaemonState::parse(r#"{"enabled": false, "future_key": 1}"#).unwrap();
        assert_eq!(state, DaemonState::default());
        assert!(DaemonState::parse("not json").is_err());
    }

    #[test]
    fn detached_client_queues_requests_and_drains_events() {
        let (client, mut requests, events) = Client::detached();
        client.send(Request::SetEnabled(true));
        events.send(Event::Log("x".into())).unwrap();
        assert_eq!(requests.try_recv().ok(), Some(Request::SetEnabled(true)));
        assert_eq!(client.drain(), vec![Event::Log("x".into())]);
    }
}
