//! One window at a time. The first `linmbc` owns a name on the session bus; a
//! later launch (the tray's "Open", the applications menu) asks that window to
//! come forward and exits instead of opening a second one. The tray's "Quit"
//! asks the window to close over the same name before the daemon stops.
//!
//! Coming forward: the window un-minimises and asks for the focus, which Wayland
//! refuses to a window that asks for itself (winit 0.30's `focus_window` does
//! nothing there). On KDE, a one-shot `KWin` script activates it instead.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use zbus::Connection;
use zbus::connection::Builder;

pub use linmbc_core::window::{
    INTERFACE as WINDOW_INTERFACE, NAME as WINDOW_NAME, PATH as WINDOW_PATH,
};

/// The window's Wayland app id: `KWin` reports it as the resource class, and it
/// matches packaging/linmbc.desktop, so the taskbar shows the icon.
pub const APP_ID: &str = "linmbc";
const KWIN_SERVICE: &str = "org.kde.KWin";
const KWIN_PATH: &str = "/Scripting";
const KWIN_INTERFACE: &str = "org.kde.kwin.Scripting";
const RAISE_PLUGIN: &str = "linmbc-raise";
pub const RAISE_SCRIPT: &str = include_str!("../kwin/raise.js");

type Wake = Box<dyn Fn() + Send + Sync>;

/// What other programs asked of this window over the bus.
#[derive(Default)]
pub struct Remote {
    raise: AtomicBool,
    quit: AtomicBool,
    /// Repaints the window so it sees the request (egui sleeps otherwise).
    wake: OnceLock<Wake>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("raise", &self.raise)
            .field("quit", &self.quit)
            .finish_non_exhaustive()
    }
}

impl Remote {
    /// Called once the window exists.
    pub fn attach(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.wake.set(Box::new(wake));
    }

    /// True once per request to come forward.
    pub fn take_raise(&self) -> bool {
        self.raise.swap(false, Ordering::AcqRel)
    }

    /// True from the moment the tray's "Quit" asked the window to close.
    pub fn quit_asked(&self) -> bool {
        self.quit.load(Ordering::Acquire)
    }

    fn ask(&self, flag: &AtomicBool) {
        flag.store(true, Ordering::Release);
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }
}

struct Window {
    remote: Arc<Remote>,
}

#[zbus::interface(name = "io.github.johnsonmauro.LinMBC.Window")]
impl Window {
    /// Another launch wants this window in front.
    async fn raise(&self, #[zbus(connection)] connection: &Connection) {
        self.remote.ask(&self.remote.raise);
        if let Err(error) = activate_in_kwin(connection).await {
            eprintln!("linmbc: cannot bring the window forward through KWin: {error}");
        }
    }

    /// The daemon is about to stop on request (the tray's "Quit"): close, and do
    /// not start it again. The flag is set before the reply, and the daemon stops
    /// only after the reply, so the window never sees it gone first.
    fn quit(&self) {
        self.remote.ask(&self.remote.quit);
    }
}

/// What starting the window found.
#[derive(Debug)]
pub enum Claim {
    /// This is the only window: keep the instance alive while it runs.
    First(Instance),
    /// A window was already open and was asked to come forward.
    Running,
}

/// The bus connection that holds the name; dropping it frees the name.
#[derive(Debug)]
pub struct Instance {
    _connection: Connection,
    pub remote: Arc<Remote>,
}

/// Take the window's bus name, or raise the window that has it. `bus` makes a
/// connection builder (the session bus; a private one in tests).
pub async fn claim(bus: impl Fn() -> Builder<'static>) -> zbus::Result<Claim> {
    let remote = Arc::new(Remote::default());
    let window = Window {
        remote: Arc::clone(&remote),
    };
    let built = bus()
        .name(WINDOW_NAME)
        // zbus's defaults let a later launch take the name over: refuse instead
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(WINDOW_PATH, window)
        .build()
        .await;
    match built {
        Ok(connection) => Ok(Claim::First(Instance {
            _connection: connection,
            remote,
        })),
        Err(zbus::Error::NameTaken) => {
            let connection = bus().build().await?;
            connection
                .call_method(
                    Some(WINDOW_NAME),
                    WINDOW_PATH,
                    Some(WINDOW_INTERFACE),
                    "Raise",
                    &(),
                )
                .await?;
            Ok(Claim::Running)
        }
        Err(error) => Err(error),
    }
}

/// Run the raise script in `KWin`; `Err` without `KWin` (another desktop).
async fn activate_in_kwin(connection: &Connection) -> zbus::Result<()> {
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
    // the last raise stays loaded; unloading it also tells whether KWin is there,
    // before anything is written to disk
    connection
        .call_method(
            Some(KWIN_SERVICE),
            KWIN_PATH,
            Some(KWIN_INTERFACE),
            "unloadScript",
            &(RAISE_PLUGIN,),
        )
        .await?;
    let path = write_script().map_err(|error| zbus::Error::Failure(error.to_string()))?;
    let path = path.to_string_lossy().into_owned();
    // loadScript is overloaded (s) / (ss); the (ss) one takes the plugin name
    connection
        .call_method(
            Some(KWIN_SERVICE),
            KWIN_PATH,
            Some(KWIN_INTERFACE),
            "loadScript",
            &(path.as_str(), RAISE_PLUGIN),
        )
        .await?;
    call("start").await.map(|_| ())
}

/// `KWin` loads scripts from a file: next to the daemon's, only this user's.
fn write_script() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(|dir| PathBuf::from(dir).join("linmbc"))
        .ok_or_else(|| std::io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    std::fs::create_dir_all(&base)?;
    let path = base.join("raise.js");
    linmbc_core::tomlw::write_atomic(&path, RAISE_SCRIPT)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// A bus of our own: never the user's session bus, where a test would raise
    /// (and focus) the real window.
    struct PrivateBus {
        daemon: Child,
        address: String,
        _dir: tempfile::TempDir,
    }

    impl PrivateBus {
        fn start() -> Option<Self> {
            let dir = tempfile::tempdir().ok()?;
            let socket = dir.path().join("bus");
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .arg(format!("--address=unix:path={}", socket.display()))
                .stdout(Stdio::piped())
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
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    #[test]
    fn a_second_launch_raises_the_first_window_instead_of_opening() {
        let Some(bus) = PrivateBus::start() else {
            eprintln!("dbus-daemon not available: skipped");
            return;
        };
        let address = bus.address.clone();
        let builder = move || Builder::address(address.as_str());
        let Claim::First(first) = zbus::block_on(claim(&builder)).unwrap() else {
            panic!("the first launch must own the name");
        };
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        first.remote.attach(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!first.remote.take_raise());

        let second = zbus::block_on(claim(&builder)).unwrap();
        assert!(matches!(second, Claim::Running), "{second:?}");
        assert!(
            first.remote.take_raise(),
            "the first window was asked to come forward"
        );
        assert!(!first.remote.take_raise(), "once per request");
        assert!(!first.remote.quit_asked(), "raising is not quitting");
        assert_eq!(woken.load(Ordering::SeqCst), 1);

        // the name is free again once the first window is gone
        drop(first);
        assert!(matches!(
            zbus::block_on(claim(&builder)).unwrap(),
            Claim::First(_)
        ));
    }

    #[test]
    fn quit_is_set_by_the_time_the_call_returns() {
        let Some(bus) = PrivateBus::start() else {
            eprintln!("dbus-daemon not available: skipped");
            return;
        };
        let address = bus.address.clone();
        let builder = move || Builder::address(address.as_str());
        let Claim::First(window) = zbus::block_on(claim(&builder)).unwrap() else {
            panic!("the first launch must own the name");
        };
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        window.remote.attach(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });

        // what the daemon sends before it stops (linmbc_daemon::bus::close_window)
        zbus::block_on(async {
            let daemon = builder().build().await.unwrap();
            daemon
                .call_method(
                    Some(WINDOW_NAME),
                    WINDOW_PATH,
                    Some(WINDOW_INTERFACE),
                    "Quit",
                    &(),
                )
                .await
                .unwrap();
        });
        assert!(window.remote.quit_asked());
        assert!(
            window.remote.quit_asked(),
            "stays asked: the window is closing"
        );
        assert!(!window.remote.take_raise());
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn raise_script_activates_this_app_id() {
        assert!(RAISE_SCRIPT.contains(&format!("resourceClass === \"{APP_ID}\"")));
        assert!(RAISE_SCRIPT.contains("workspace.activeWindow = window"));
    }
}
