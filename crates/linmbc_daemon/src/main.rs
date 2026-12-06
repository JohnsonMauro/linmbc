//! linmbc-daemon: the `Service` on the session D-Bus, driven by a `poll(2)` loop.
//!
//! Runs as the systemd user unit `linmbc.service`, or from a terminal. On KDE it
//! loads a small `KWin` script that reports the focused window, for automatic
//! profile switching, and it shows a tray icon (`StatusNotifierItem`). Ctrl+C (or
//! SIGTERM/SIGHUP) releases every mouse.

mod bus;
mod evdev_io;
mod logger;
mod shortcuts;
mod tray;

use std::cell::RefCell;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{OnceLock, mpsc};
use std::time::Instant;

use linmbc_core::config::{config_path, state_dir};
use linmbc_core::i18n::{resolve, system_locale};
use linmbc_core::profile::profiles_dir;
use linmbc_core::service::{Events, Service};
use linmbc_core::settings::{load_settings, settings_path};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::bus::{BUS_NAME, Command, Daemon, KWIN_SCRIPT, Mailbox, OBJECT_PATH, Signals};
use crate::evdev_io::EvdevDevices;
use crate::logger::Logger;
use crate::tray::{ITEM_PATH, MENU_PATH, Tray, TrayState};

const RESCAN_SECONDS: f64 = 2.0;

/// Seconds since the daemon started: the clock of timed actions.
fn monotonic() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Evdev stamps events with REALTIME or MONOTONIC; the right clock is the close one.
fn latency_seconds(kernel_time: f64) -> f64 {
    let real = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let mono = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    #[allow(clippy::cast_precision_loss)]
    let mono = mono.tv_sec as f64 + mono.tv_nsec as f64 / 1e9;
    let (by_real, by_mono) = (real - kernel_time, mono - kernel_time);
    if by_real.abs() <= by_mono.abs() {
        by_real
    } else {
        by_mono
    }
}

struct DaemonEvents {
    logger: Rc<RefCell<Logger>>,
    signals: Signals,
}

impl Events for DaemonEvents {
    fn log(&mut self, line: &str) {
        self.logger.borrow_mut().line(line);
    }

    fn button(&mut self, device_key: &str, button: &str, value: i32) {
        self.signals.button(device_key, button, value);
    }

    fn latency_seconds(&self, kernel_time: f64) -> f64 {
        latency_seconds(kernel_time)
    }
}

type DaemonService = Service<EvdevDevices, DaemonEvents>;

struct Daemonized {
    service: DaemonService,
    logger: Rc<RefCell<Logger>>,
    signals: Signals,
    log_path: String,
    tray: Tray,
    /// What the tray last showed for a playing loop (its dot).
    looping: bool,
    connection: zbus::Connection,
}

impl Daemonized {
    fn log(&self, line: &str) {
        self.logger.borrow_mut().line(line);
    }

    fn state_json(&self) -> String {
        let mut state = serde_json::to_value(self.service.state()).unwrap_or_default();
        if let Some(map) = state.as_object_mut() {
            map.insert("log_path".into(), self.log_path.clone().into());
        }
        state.to_string()
    }

    fn notify(&mut self) {
        let changed = self.service.take_changed();
        if changed {
            self.signals.state_changed(&self.state_json());
        }
        let looping = self.service.is_looping();
        if changed || looping != self.looping {
            self.looping = looping;
            let state = self.service.state();
            let shown = TrayState {
                enabled: state.enabled,
                profiles: state.profiles.into_iter().map(|p| p.name).collect(),
                locked: state.locked_profile,
                active: state.active_profile,
                looping,
            };
            self.tray.update(&self.connection, shown);
        }
    }

    /// `KWin` focus script, tray icon, global shortcuts: each one only logs when
    /// the desktop lacks it. True when the `KWin` script is loaded (to unload).
    fn join_desktop(&mut self, shortcut_mailbox: Mailbox) -> bool {
        let connection = self.connection.clone();
        let kwin = write_kwin_script()
            .map_err(|e| {
                format!("could not write the KWin script ({e}): automatic switching is off")
            })
            .and_then(|path| bus::load_kwin_script(&connection, &path));
        let kwin_loaded = match kwin {
            Ok(()) => {
                self.log("KWin focus script loaded: profiles follow the focused window");
                true
            }
            Err(message) => {
                self.log(&message);
                false
            }
        };
        self.notify(); // the tray's first state, before the icon is shown
        match tray::register(&connection) {
            Ok(()) => self.log("tray icon shown"),
            Err(message) => self.log(&message),
        }
        tray::keep_registered(connection.clone());
        let language = resolve(&load_settings(&settings_path()).language, &system_locale());
        match shortcuts::start(connection, shortcut_mailbox, &language) {
            Ok(()) => {
                self.log(
                    "global shortcuts registered (keys: System Settings > Shortcuts > LinMBC)",
                );
            }
            Err(message) => self.log(&message),
        }
        kwin_loaded
    }

    /// Runs one D-Bus call; true when it asked the daemon to quit.
    fn handle(&mut self, command: Command) -> bool {
        match command {
            Command::GetState(done) => {
                let _ = done.send(self.state_json());
            }
            Command::SetEnabled(enabled, done) => {
                self.service.set_enabled(enabled);
                self.notify();
                let _ = done.send(());
            }
            Command::SetDefaultProfile(name, done) => {
                let result = self.service.set_default_profile(name.as_deref());
                self.notify();
                let _ = done.send(result);
            }
            Command::SetProfileLock(name, done) => {
                let result = self.service.set_locked_profile(name.as_deref());
                self.notify();
                let _ = done.send(result);
            }
            Command::NextProfile(done) => {
                self.service.next_profile();
                self.notify();
                let _ = done.send(());
            }
            Command::ToggleEnabled(done) => {
                let enabled = self.service.state().enabled;
                self.service.set_enabled(!enabled);
                self.notify();
                let _ = done.send(());
            }
            Command::SetActiveWindow {
                class,
                name,
                title,
                done,
            } => {
                self.service.set_active_window(&class, &name, &title);
                self.notify();
                let _ = done.send(());
            }
            Command::ReloadProfiles(done) => {
                self.service.reload_profiles();
                self.notify();
                let _ = done.send(());
            }
            Command::Log(line, done) => {
                self.log(&line);
                let _ = done.send(());
            }
            Command::Quit(done) => {
                self.log("quit requested over D-Bus");
                let _ = done.send(());
                return true;
            }
        }
        false
    }

    /// The main loop: D-Bus commands, mouse fds, timed taps, rescans, signals.
    fn run(
        &mut self,
        commands: &mpsc::Receiver<Command>,
        wake: &UnixStream,
        stop: &UnixStream,
    ) -> io::Result<()> {
        let mut next_rescan = monotonic() + RESCAN_SECONDS;
        loop {
            self.notify();
            let deadline = self
                .service
                .next_deadline()
                .map_or(next_rescan, |d| d.min(next_rescan));
            let (stopped, ready) = {
                let device_fds = self.service.fds();
                let mut poll_fds = vec![
                    PollFd::new(&stop, PollFlags::IN),
                    PollFd::new(&wake, PollFlags::IN),
                ];
                poll_fds.extend(
                    device_fds
                        .iter()
                        .map(|(_, fd)| PollFd::from_borrowed_fd(*fd, PollFlags::IN)),
                );
                match poll(&mut poll_fds, Some(&timespec(deadline - monotonic()))) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(e) => return Err(e.into()),
                }
                let ready: Vec<i32> = poll_fds[2..]
                    .iter()
                    .zip(&device_fds)
                    .filter(|(p, _)| !p.revents().is_empty())
                    .map(|(_, (fd, _))| *fd)
                    .collect();
                (!poll_fds[0].revents().is_empty(), ready)
            };
            if stopped {
                self.log("signal received, stopping");
                return Ok(());
            }
            drain(wake);
            while let Ok(command) = commands.try_recv() {
                if self.handle(command) {
                    return Ok(());
                }
            }
            for fd in ready {
                self.service.on_ready(fd);
            }
            let now = monotonic();
            if self.service.next_deadline().is_some_and(|d| d <= now) {
                self.service.tick();
            }
            if now >= next_rescan {
                self.service.rescan();
                next_rescan = now + RESCAN_SECONDS;
            }
        }
    }
}

fn drain(socket: &UnixStream) {
    let mut buf = [0u8; 64];
    while matches!((&*socket).read(&mut buf), Ok(n) if n > 0) {}
}

fn timespec(seconds: f64) -> Timespec {
    let seconds = seconds.max(0.0);
    #[allow(clippy::cast_possible_truncation)]
    let whole = seconds.trunc() as i64;
    #[allow(clippy::cast_possible_truncation)]
    let nanos = ((seconds.fract() * 1e9).ceil() as i64).min(999_999_999);
    Timespec {
        tv_sec: whole,
        tv_nsec: nanos,
    }
}

/// `KWin` loads scripts from a file: write ours where only this user can reach it.
fn write_kwin_script() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(state_dir, |d| PathBuf::from(d).join("linmbc"));
    std::fs::create_dir_all(&base)?;
    let path = base.join("focus.js");
    linmbc_core::tomlw::write_atomic(&path, KWIN_SCRIPT)?;
    Ok(path)
}

/// Signals become a readable socket, so the poll loop stops cleanly.
fn stop_socket() -> io::Result<UnixStream> {
    let (read, write) = UnixStream::pair()?;
    read.set_nonblocking(true)?;
    write.set_nonblocking(true)?;
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        signal_hook::low_level::pipe::register(signal, write.try_clone()?)?;
    }
    Ok(read)
}

fn main() -> ExitCode {
    let logger = Rc::new(RefCell::new(Logger::new(&state_dir().join("daemon.log"))));
    let log = |line: &str| logger.borrow_mut().line(line);

    let sockets = (|| -> io::Result<_> {
        let (wake_rx, wake_tx) = UnixStream::pair()?;
        wake_rx.set_nonblocking(true)?;
        wake_tx.set_nonblocking(true)?;
        Ok((wake_rx, wake_tx, stop_socket()?))
    })();
    let (wake_rx, wake_tx, stop) = match sockets {
        Ok(sockets) => sockets,
        Err(e) => {
            log(&format!("cannot set up the main loop: {e}"));
            return ExitCode::FAILURE;
        }
    };

    let (command_tx, command_rx) = mpsc::channel();
    let mailbox = Mailbox::new(command_tx, wake_tx);
    let shortcut_mailbox = mailbox.clone();
    let tray = Tray::new();
    let (tray_item, tray_menu) = tray.objects(&mailbox);
    let built = zbus::block_on(
        zbus::connection::Builder::session()
            .name(BUS_NAME)
            // zbus's defaults let a second daemon take the name over while the first
            // keeps its grabs; refuse instead, like the Python daemon
            .allow_name_replacements(false)
            .replace_existing_names(false)
            .serve_at(OBJECT_PATH, Daemon::new(mailbox))
            .serve_at(ITEM_PATH, tray_item)
            .serve_at(MENU_PATH, tray_menu)
            .build(),
    );
    let connection = match built {
        Ok(connection) => connection,
        Err(zbus::Error::NameTaken) => {
            log("another linmbc-daemon is already running");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            log(&format!("cannot use the session D-Bus: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let signals = Signals::new(connection.clone());
    logger.borrow_mut().attach(signals.clone());

    let events = DaemonEvents {
        logger: Rc::clone(&logger),
        signals: signals.clone(),
    };
    let service = Service::new(
        config_path(),
        profiles_dir(),
        EvdevDevices::new(monotonic),
        events,
    );
    let log_path = logger.borrow().path().to_string_lossy().into_owned();
    let mut daemon = Daemonized {
        service,
        logger: Rc::clone(&logger),
        signals,
        log_path,
        tray,
        looping: false,
        connection: connection.clone(),
    };

    daemon.log(&format!("linmbc-daemon started (log: {})", daemon.log_path));
    daemon.service.start();
    let kwin_loaded = daemon.join_desktop(shortcut_mailbox);

    let outcome = daemon.run(&command_rx, &wake_rx, &stop);

    if kwin_loaded && let Err(message) = bus::unload_kwin_script(&connection) {
        daemon.log(&message);
    }
    daemon.service.shutdown();
    daemon.log("linmbc-daemon stopped; every mouse released");
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            daemon.log(&format!("main loop failed: {e}"));
            ExitCode::FAILURE
        }
    }
}
