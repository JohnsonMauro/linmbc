//! The session D-Bus side: the `io.github.johnsonmauro.LinMBC.Daemon` interface
//! (same names and signatures as the Python daemon, so the GUI and the `KWin`
//! script talk to either), its signals, and loading the `KWin` focus script.
//!
//! zbus runs the connection on its own helper thread. Method calls are handed to
//! the main loop as `Command`s (a channel plus a byte on the wake socket) and
//! answered through a oneshot, so no zbus thread ever waits on the main loop.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use futures_channel::oneshot;
use linmbc_core::config::profile_name;
use linmbc_core::window;
use zbus::Connection;
use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;

pub const BUS_NAME: &str = "io.github.johnsonmauro.LinMBC";
pub const OBJECT_PATH: &str = "/io/github/johnsonmauro/LinMBC";
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the #[interface] attribute needs a literal; a test ties them"
    )
)]
pub const INTERFACE: &str = "io.github.johnsonmauro.LinMBC.Daemon";

const KWIN_SERVICE: &str = "org.kde.KWin";
const KWIN_PATH: &str = "/Scripting";
const KWIN_INTERFACE: &str = "org.kde.kwin.Scripting";
pub const KWIN_PLUGIN: &str = "linmbc-focus";
/// Reports the focused window by calling `SetActiveWindow`.
pub const KWIN_SCRIPT: &str = include_str!("../kwin/focus.js");
/// How long quitting waits for the open window to take the request.
const WINDOW_QUIT_TIMEOUT: Duration = Duration::from_secs(2);

/// A method call for the main loop, with where to send the answer.
#[derive(Debug)]
pub enum Command {
    GetState(oneshot::Sender<String>),
    SetEnabled(bool, oneshot::Sender<()>),
    /// `None` = buttons unchanged outside games.
    SetDefaultProfile(Option<String>, oneshot::Sender<Result<(), String>>),
    /// `None` = automatic (by window).
    SetProfileLock(Option<String>, oneshot::Sender<Result<(), String>>),
    NextProfile(oneshot::Sender<()>),
    ToggleEnabled(oneshot::Sender<()>),
    SetActiveWindow {
        class: String,
        name: String,
        title: String,
        done: oneshot::Sender<()>,
    },
    ReloadProfiles(oneshot::Sender<()>),
    /// A line for the daemon's log (from the tray, which has no logger of its own).
    Log(String, oneshot::Sender<()>),
    Quit(oneshot::Sender<()>),
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "io.github.johnsonmauro.LinMBC.Error")]
pub enum DaemonError {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// A bad argument, e.g. an unknown profile name.
    Invalid(String),
    /// The daemon is shutting down.
    Stopping(String),
}

/// Hands commands to the main loop from zbus's thread (the D-Bus interface, the
/// tray, the shortcuts) and waits for the answer without blocking that thread.
#[derive(Debug, Clone)]
pub struct Mailbox {
    commands: mpsc::Sender<Command>,
    wake: Arc<UnixStream>,
}

impl Mailbox {
    pub fn new(commands: mpsc::Sender<Command>, wake: UnixStream) -> Self {
        Self {
            commands,
            wake: Arc::new(wake),
        }
    }

    pub async fn ask<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, DaemonError> {
        let (done, answer) = oneshot::channel();
        let stopping = || DaemonError::Stopping("linmbc-daemon is stopping".into());
        self.commands.send(make(done)).map_err(|_| stopping())?;
        // a full socket already holds a wake-up byte; nothing else can fail here
        let _ = (&*self.wake).write(&[1]);
        answer.await.map_err(|_| stopping())
    }
}

/// The served object: forwards each call to the main loop.
#[derive(Debug)]
pub struct Daemon {
    mailbox: Mailbox,
}

impl Daemon {
    pub fn new(mailbox: Mailbox) -> Self {
        Self { mailbox }
    }

    async fn ask<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, DaemonError> {
        self.mailbox.ask(make).await
    }
}

#[zbus::interface(name = "io.github.johnsonmauro.LinMBC.Daemon")]
impl Daemon {
    /// JSON: enabled, profiles, focused window, mice, buttons, `log_path`...
    async fn get_state(&self) -> Result<String, DaemonError> {
        self.ask(Command::GetState).await
    }

    async fn set_enabled(&self, enabled: bool) -> Result<(), DaemonError> {
        self.ask(|done| Command::SetEnabled(enabled, done)).await
    }

    /// Profile used outside games; "" = buttons unchanged.
    async fn set_default_profile(&self, name: String) -> Result<(), DaemonError> {
        let name = profile_name(&name).is_some().then_some(name);
        self.ask(|done| Command::SetDefaultProfile(name, done))
            .await?
            .map_err(DaemonError::Invalid)
    }

    /// Use one profile whatever window has the focus; "" = automatic (by window).
    async fn set_profile_lock(&self, name: String) -> Result<(), DaemonError> {
        let name = profile_name(&name).is_some().then_some(name);
        self.ask(|done| Command::SetProfileLock(name, done))
            .await?
            .map_err(DaemonError::Invalid)
    }

    /// Lock the next profile; after the last one, back to automatic.
    async fn next_profile(&self) -> Result<(), DaemonError> {
        self.ask(Command::NextProfile).await
    }

    /// Called by the `KWin` script: window class, resource name, title.
    async fn set_active_window(
        &self,
        window_class: String,
        resource_name: String,
        title: String,
    ) -> Result<(), DaemonError> {
        self.ask(|done| Command::SetActiveWindow {
            class: window_class,
            name: resource_name,
            title,
            done,
        })
        .await
    }

    async fn reload_profiles(&self) -> Result<(), DaemonError> {
        self.ask(Command::ReloadProfiles).await
    }

    /// Stop the daemon, and close the open window first: it would start the
    /// daemon again on seeing it gone.
    async fn quit(&self) -> Result<(), DaemonError> {
        close_open_window(&self.mailbox).await;
        self.ask(Command::Quit).await
    }

    /// Same JSON as `GetState`.
    #[zbus(signal)]
    async fn state_changed(emitter: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;

    /// One formatted log line.
    #[zbus(signal)]
    async fn log(emitter: &SignalEmitter<'_>, line: &str) -> zbus::Result<()>;

    /// Every physical press/release.
    #[zbus(signal)]
    async fn button(
        emitter: &SignalEmitter<'_>,
        device_key: &str,
        button: &str,
        value: i32,
    ) -> zbus::Result<()>;
}

/// Sends the interface's signals from the main loop.
#[derive(Debug, Clone)]
pub struct Signals {
    connection: Connection,
}

impl Signals {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    fn emit<F, Fut>(&self, send: F)
    where
        F: FnOnce(SignalEmitter<'static>) -> Fut,
        Fut: Future<Output = zbus::Result<()>>,
    {
        let Ok(emitter) = SignalEmitter::new(&self.connection, OBJECT_PATH) else {
            return;
        };
        // A lost signal (bus gone) must never take the daemon down.
        let _ = zbus::block_on(send(emitter.into_owned()));
    }

    pub fn state_changed(&self, state: &str) {
        self.emit(|e| async move { Daemon::state_changed(&e, state).await });
    }

    pub fn log(&self, line: &str) {
        self.emit(|e| async move { Daemon::log(&e, line).await });
    }

    pub fn button(&self, device_key: &str, button: &str, value: i32) {
        self.emit(|e| async move { Daemon::button(&e, device_key, button, value).await });
    }
}

/// Ask the open window (`linmbc_gui::instance`) to close and to leave the daemon
/// stopped; `Ok(false)` when no window is open. Returns once the window took
/// the request, so the daemon can stop right after. `bus` builds the session
/// connection (a private bus in tests).
pub async fn close_window(bus: Builder<'static>) -> zbus::Result<bool> {
    let connection = bus.method_timeout(WINDOW_QUIT_TIMEOUT).build().await?;
    let answer = connection
        .call_method(
            Some(window::NAME),
            window::PATH,
            Some(window::INTERFACE),
            "Quit",
            &(),
        )
        .await;
    match answer {
        Ok(_) => Ok(true),
        // nobody owns the name (zbus turns the bus's error into an fdo one)
        Err(zbus::Error::FDO(error)) if matches!(*error, zbus::fdo::Error::ServiceUnknown(_)) => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// `close_window` on the session bus before quitting; a failure is logged and
/// the daemon stops anyway.
pub async fn close_open_window(mailbox: &Mailbox) {
    let line = match close_window(Builder::session()).await {
        Ok(true) => "quit: the open window was asked to close".to_owned(),
        Ok(false) => return,
        Err(error) => format!("quit: cannot ask the open window to close: {error}"),
    };
    let _ = mailbox.ask(|done| Command::Log(line, done)).await;
}

/// Load the focus reporter into `KWin`; `Err` (to log) when it could not.
pub fn load_kwin_script(connection: &Connection, script: &Path) -> Result<(), String> {
    zbus::block_on(async {
        let call = |method: &'static str| async move {
            connection
                .call_method(
                    Some(KWIN_SERVICE),
                    KWIN_PATH,
                    Some(KWIN_INTERFACE),
                    method,
                    &(),
                )
                .await
        };
        // unloadScript fails only when KWin is not there at all
        connection
            .call_method(
                Some(KWIN_SERVICE),
                KWIN_PATH,
                Some(KWIN_INTERFACE),
                "unloadScript",
                &(KWIN_PLUGIN,),
            )
            .await
            .map_err(|_| {
                "KWin not found on the session bus: automatic profile switching is off".to_owned()
            })?;
        // loadScript is overloaded (s) / (ss); the (ss) one takes the plugin name
        let path = script.to_string_lossy().into_owned();
        let load = connection
            .call_method(
                Some(KWIN_SERVICE),
                KWIN_PATH,
                Some(KWIN_INTERFACE),
                "loadScript",
                &(path.as_str(), KWIN_PLUGIN),
            )
            .await;
        let started = match load {
            Ok(_) => call("start").await.map(|_| ()),
            Err(error) => Err(error),
        };
        started.map_err(|error| {
            format!("could not load the KWin script ({error}): automatic switching is off")
        })
    })
}

pub fn unload_kwin_script(connection: &Connection) -> Result<(), String> {
    zbus::block_on(connection.call_method(
        Some(KWIN_SERVICE),
        KWIN_PATH,
        Some(KWIN_INTERFACE),
        "unloadScript",
        &(KWIN_PLUGIN,),
    ))
    .map(|_| ())
    .map_err(|error| format!("could not unload the KWin script: {error}"))
}

#[cfg(test)]
mod tests {
    use zbus::object_server::Interface;

    use super::*;

    #[test]
    fn interface_name_matches_the_python_daemon() {
        assert_eq!(Daemon::name().as_str(), INTERFACE);
    }

    /// A bus of our own: never the user's session bus, where the test would
    /// close the real window.
    struct PrivateBus {
        daemon: std::process::Child,
        address: String,
        _dir: tempfile::TempDir,
    }

    impl PrivateBus {
        fn start() -> Option<Self> {
            use std::io::{BufRead, BufReader};
            let dir = tempfile::tempdir().ok()?;
            let socket = dir.path().join("bus");
            let mut daemon = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .arg(format!("--address=unix:path={}", socket.display()))
                .stdout(std::process::Stdio::piped())
                .spawn()
                .ok()?;
            let mut line = String::new();
            BufReader::new(daemon.stdout.as_mut()?)
                .read_line(&mut line)
                .ok()?;
            Some(Self {
                daemon,
                address: line.trim().to_owned(),
                _dir: dir,
            })
        }

        fn builder(&self) -> Builder<'static> {
            Builder::address(self.address.as_str())
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// Stands in for the window's object (`linmbc_gui::instance`).
    struct FakeWindow(Arc<std::sync::atomic::AtomicBool>);

    #[zbus::interface(name = "io.github.johnsonmauro.LinMBC.Window")]
    impl FakeWindow {
        fn quit(&self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn quitting_closes_the_open_window_first() {
        let Some(bus) = PrivateBus::start() else {
            eprintln!("dbus-daemon not available: skipped");
            return;
        };
        assert_eq!(FakeWindow::name().as_str(), window::INTERFACE);
        assert!(
            !zbus::block_on(close_window(bus.builder())).unwrap(),
            "no window open"
        );

        let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _window = zbus::block_on(
            bus.builder()
                .name(window::NAME)
                .serve_at(window::PATH, FakeWindow(Arc::clone(&asked)))
                .build(),
        )
        .unwrap();
        assert!(zbus::block_on(close_window(bus.builder())).unwrap());
        assert!(asked.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn kwin_script_calls_set_active_window_on_our_name() {
        for needle in [BUS_NAME, OBJECT_PATH, INTERFACE, "SetActiveWindow"] {
            assert!(KWIN_SCRIPT.contains(needle), "{needle}");
        }
    }
}
