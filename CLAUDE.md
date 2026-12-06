# CLAUDE.md — LinMBC

Project-level instructions for Claude Code. Read before editing.

## What this is

Linux take on X-Mouse Button Control: per-application mouse button remapping,
Wayland first, KDE Plasma as the first target. Main use case: switching button
layouts between ARPG games (Steam/Proton) without editing config by hand.

Personal repo (`JohnsonMauro/linmbc`). Drafts, roadmap and scratch live
outside the clone in `../linmbc.local-context/` — never commit them and never
reference them from tracked code.

## Decisions (2026-10-07, updated 2026-12-01)

| Topic | Decision |
|---|---|
| Language | Rust (decided with the user 2026-12-01, branch `rust-port`). 0.1.0a1–a3 were Python (PySide6 + `python-evdev`); the Rust port kept their D-Bus API, TOML files, key names, log and KWin script, so existing profiles keep working. The Python code was removed once the egui window replaced it |
| GUI | egui/eframe (user, 2026-12-01). Drawn with glow (OpenGL), not eframe's default wgpu, and the release profile is LTO + one codegen unit + `panic = "abort"` (2026-12-03: stripped window 25.5 → 13.8 MB, daemon 4.4 → 3.0 MB; figures in the workspace `Cargo.toml`) |
| Profile switching | automatic by focused window: the daemon loads [`kwin/focus.js`](crates/linmbc_daemon/kwin/focus.js) at runtime through `org.kde.KWin /Scripting` (no package install); it calls `SetActiveWindow(class, name, title)`, again when the focused window's title changes. Profile `match` entries are compared to class, name and whole title, any case; a title match wins over a class match (2026-10-08: Lutris/umu games without a umu id all get class `steam_app_default`, Battle.net launcher included); `title:<text>` compares the title only; else the `Default` profile. "Add profile" lists the windows focused since the daemon started (in memory, never logged) and fills the match: the title for `steam_app_default`, else the class |
| Manual switch, tray (user, 2026-12-01) | the **daemon** publishes the tray icon (StatusNotifierItem over D-Bus, no GTK), so it is there whenever the daemon runs. Menu: on/off, profile "Automatic" or locked to one profile (also the profile switch for desktops without KWin), start at login, open the window, quit. Icon: a pause badge while off; a small green dot while a toggle loop or a repeat plays, and "Macro running" in the tooltip (user, 2026-12-06). Global shortcuts through KDE's kglobalaccel (user-editable in System Settings): on/off and next profile |
| Actions | per button: keys + mode `hold` / `once` / `toggle` (loop until clicked again) / `repeat` N, delay fixed or random `[min, max]` ms (decided with the user 2026-10-07) |
| Sequences (user, 2026-12-01; typed form 2026-12-06) | keys typed without "+" are one after another ("erf" = E, then R, then F; user 2026-12-06: "+" and "," were impractical), "+" joins keys pressed together, "," separates steps of either kind ("erf, Ctrl+2"). The action's delay is the gap between steps. Hold/once play the sequence once per click, toggle loops it, repeat N plays it N times. Shift layers: postponed by the user |
| Process model | daemon (systemd user service) separate from the GUI, so mappings survive the GUI closing |
| Profiles | TOML, one file per application, in `~/.config/linmbc/profiles/`. Read with the `toml` crate, written by a small own serializer (`tomlw`) in the layout the Python app wrote |
| GUI ↔ daemon | D-Bus session bus (also what the KWin script calls). zbus 6 (async only; the daemon's connection runs on zbus's helper thread, method calls reach the `poll(2)` main loop as commands and are answered through oneshots; signals go out with `zbus::block_on`). The GUI is a client on its own thread. API in [`bus.rs`](crates/linmbc_daemon/src/bus.rs) |
| Failure policy | fail-open: unexpected error → release every grab and disable, so the mouse goes back to normal; unplugged mouse → dropped, re-grabbed when it returns (2 s rescan). A mouse with a button down is not grabbed until every button is up (retried at the rescan): the press already reached the compositor, and a grabbed release would leave the desktop with that button stuck (seen 2026-10-08 restarting the service mid-click). A mouse another program holds is logged once per error, not at every rescan |
| Dependencies | crates.io, `Cargo.lock` committed, toolchain pinned in `rust-toolchain.toml` (1.100.1, the Arch `rust` of 2026-12-01), `cargo deny` with a permissive licence list (`chrono` refused: RUSTSEC-2026-0543 unmaintained, `jiff` instead) |
| Virtual output | two uinput devices: a mouse (buttons + rel axes) and a keyboard (all keys), so the compositor classifies each normally |
| Device support | any evdev mouse (relative pointer + buttons). Every physical mouse is grabbed automatically — no device picker (user: "the other macro tool just knows the mouse", 2026-10-07). Several mice and hotplug handled |
| Languages | GUI in en, pt-BR, es, fr, de, ru, pl, ja, ko, zh-CN: the set ≥4 of 7 ARPGs ship on Steam (store API, 2026-10-07). JSON catalogs in `crates/linmbc_core/locales/` (the window and the tray read them); machine-translated, native review pending. Picker shows SVG flags vendored from lipis/flag-icons v7.5.0 (MIT, `crates/linmbc_gui/flags/`); English = US flag |
| Games | "Add profile" lists installed Steam games (`libraryfolders.vdf` + `appmanifest_*.acf`); match `steam_app_<appid>` |
| Buttons sent as keyboard keys (Razer Naga keypad, firmware-programmed buttons) | opt-in per device only — see Security rules |
| License | MIT (user, 2026-10-07), declared in the workspace `Cargo.toml`. The package also ships the flag-icons licence and the licences of egui's built-in fonts (`packaging/licenses/egui-fonts/`) |
| Distribution | Target: desktop distros with a graphical session. Only Arch/CachyOS is packaged and tested (`packaging/arch/PKGBUILD`, builds the committed HEAD of the checkout). Other distros stay pending until tested in a real environment |
| Daemon start | systemd user unit `linmbc.service` (`Type=dbus`, `WantedBy=graphical-session.target`). "Start at login" in the window's top bar and the tray menu (user, 2026-12-06) runs `systemctl --user enable/disable` (no `--now`: it only decides the next login; `linmbc_core::autostart`); hidden when `is-enabled` is neither enabled nor disabled (no unit in a checkout). The GUI runs `systemctl --user --no-block start linmbc.service` and falls back to spawning the `linmbc-daemon` next to its own binary (a checkout's `target/`) |
| Why not xremap | it covers the engine, but switching layouts per game means editing YAML and restarting; the point here is a GUI + quick profile switching |

## Security rules

- By default the daemon grabs **mouse nodes only**. Never open keyboard event
  nodes by default — that is keylogger-level access.
- Device access comes from [`packaging/udev/70-linmbc.rules`](packaging/udev/70-linmbc.rules)
  (`uaccess` on `ID_INPUT_MOUSE` nodes that are not also `ID_INPUT_KEYBOARD`).
  Do not tell users to join the `input` group.
- **Exception (decided 2026-10-07), opt-in per device:** the user may enable the
  keyboard interface of the *same physical device* as a mouse (same USB parent),
  e.g. a Naga side keypad. Rules:
  - Never automatic, never a standalone keyboard. The GUI asks per device and
    names the node it will read.
  - The warning must say that on combo receivers (e.g. Logitech Unifying with a
    keyboard paired) that interface can be a real keyboard, and every key typed
    on it passes through the daemon.
  - Access is a separate generated udev rule scoped to that vendor:product,
    removable from the GUI. The base rule never grants keyboard nodes.
- Macros and turbo send several inputs per press; the GUI must warn that online
  games may forbid them (ToS). Plain 1:1 remaps carry no such warning.

## Dev machine facts (verified 2026-10-07)

- CachyOS, KDE Plasma 6.7.5 on Wayland (KWin 6.7.5), NVIDIA GPU, 32 threads,
  30 GB RAM.
- The user plays on this machine while the agent works. A full-speed
  `cargo build --release` (2026-12-01) made `systemd-oomd` kill the game's
  Lutris unit. Run every cargo/makepkg command through a capped scope (below),
  and never start the window, a screenshot or synthetic input while the user
  may be playing: it takes the game's focus.
- Steam library `~/.local/share/Steam`; Last Epoch is appid 899770.
- Mouse: WLMOUSE Mini Pro 8K receiver, USB `36a7:a868`. Not Logitech, so
  Solaar/HID++ does not apply.
  - `/dev/input/event8` is the pointer. Its key bitmap declares `BTN_LEFT`,
    `BTN_RIGHT`, `BTN_MIDDLE`, `BTN_SIDE`, `BTN_EXTRA` plus `KEY_UNKNOWN` (240),
    so udev tags it `ID_INPUT_KEY=1` as well as `ID_INPUT_MOUSE=1`. Pressing
    confirmed all five arrive on `event8` (nothing on the keyboard interface);
    `BTN_SIDE` is the rear side button, `BTN_EXTRA` the front one.
  - The Keychron K8 keyboard exposes a separate mouse node (8 buttons,
    `ID_INPUT_MOUSE=1`) on the same HID device as its full keyboard. The daemon
    grabs it (passthrough) but flags it `on_keyboard` and leaves it out of the
    GUI's mouse name and button rows. The WLMOUSE's own keyboard interface is a
    separate HID device, so it is not flagged.
  - The receiver also exposes a "Keyboard" interface (`event11`), likely used
    by on-board macros. Do not grab it; it is a keyboard.
  - Event node numbers change between boots — match devices by name/vendor/
    product, never by `eventN`.
- `/dev/uinput` already has a user ACL (write OK). Mouse event nodes are
  `root:input 660` until the udev rule above is installed.

## Commands

```bash
# Prefix for anything heavy on this machine (the user may be playing). An array:
# zsh (the login shell here) does not split a plain string variable into words.
CAP=(systemd-run --user --scope --quiet -p MemoryHigh=3G -p MemoryMax=4G -p CPUWeight=1 -p IOWeight=1 -E CARGO_BUILD_JOBS=2 nice -n 19 ionice -c3)

"${CAP[@]}" cargo fmt --all --check && "${CAP[@]}" cargo clippy --workspace --all-targets --locked -- -D warnings
"${CAP[@]}" cargo test --workspace --locked && cargo deny --locked check
"${CAP[@]}" cargo xtask gen-keys --check   # key table matches linux/input-event-codes.h
"${CAP[@]}" cargo xtask screenshots DIR     # website/README pictures, 10 languages (GPU; ask first)
cargo run --release -p linmbc_daemon   # foreground; Ctrl+C releases every mouse
cargo run -p linmbc_gui                # the window; starts linmbc.service, else target/*/linmbc-daemon
cd packaging/arch && "${CAP[@]}" makepkg -fC  # Arch package from the committed HEAD
```

With the package installed, the GUI starts the packaged daemon: stop
`linmbc.service` before running a checkout's daemon, or test the daemon on a
private bus (`dbus-run-session`, isolated `XDG_*`); the installed daemon holds
the mice, so a second one gets EBUSY. `makepkg` rewrites `pkgver=` in the
PKGBUILD; do not commit that change.

When planting a bug to prove a test fails, restore the file with `cp backup
file` (or `touch` it after): `mv` brings back an mtime older than the last build,
cargo then keeps the mutated build, and both tests and a window opened by hand run
the broken code (seen 2026-12-02).

## Layout

Workspace in `crates/` (virtual manifest):

| Crate / module | Role |
|---|---|
| `linmbc_core` | everything without device or bus I/O: `keys` (+ generated `keys_table`), `remap`, `actions` (sequences, timed modes), `profile`, `config` (+ profile lock), `tomlw`, `devices` (sysfs), `translator` (frames, SYN per device, the virtual mouse's declared buttons/axes), `service` (policy behind the `Devices`/`Grab`/`Events` traits, tested with fakes), `i18n` (`locales/` compiled in; window and tray), `settings` (gui.toml), `autostart` (`systemctl --user` enable state; window and tray), `window` (the window's bus name, which the daemon calls on quit) |
| `linmbc_daemon` | `evdev_io` (grab, uinput sink), `bus` (zbus interface, signals, KWin script, `Mailbox` to the main loop), `tray` (StatusNotifierItem + dbusmenu on zbus 6), `shortcuts` (kglobalaccel), `logger` (rotating file + stderr + `Log`), `main` (`poll(2)` loop); `kwin/focus.js` compiled in |
| `linmbc_gui` | egui/eframe 0.37 window, bin `linmbc`: `client` (zbus thread → channel → repaint), `ui/model` (on/off with the wait, status, lock, rows — tested without a window), `ui/profiles` (the list; pointer tests on a headless `egui::Context`), `ui/mapping` + `ui/game` dialogs (form state tested), `ui/icons`, plus `keynames`, `i18n` (re-exports core, `flags/` compiled in), `store`, `games` (Steam + Lutris), `capture`, `instance` (one window; tested on its own `dbus-daemon`, never the session bus) + `kwin/raise.js`; `icons/linmbc.svg` is the app icon |
| `xtask` | development tasks (`cargo xtask`, alias in `.cargo/config.toml`): `gen-keys`; `screenshots` (egui_kittest on wgpu, detached client, throwaway profiles, system fonts for CJK; fails if the button table is cut). Not packaged |

- Key names are python-evdev's, aliases included, so profiles written by the
  Python app (0.1.0a1–a3) still load. `cargo xtask gen-keys` (crate `xtask`)
  writes `keys_table.rs` from `/usr/include/linux/input-event-codes.h` with
  python-evdev's rules (every `KEY_*`/`BTN_*` define; a code's name is its first
  `BTN_*` alias in name order, else its first `KEY_*`); rustfmt skips the file,
  `--check` fails when stale. On 2026-12-02 its output matched the table
  python-evdev 2.0.0 had generated, line for line (only the comments changed).
- zbus 6 `Builder::name()` requests the name with `ALLOW_REPLACEMENT |
  REPLACE_EXISTING` by default: a second daemon took the name while the first
  kept its grabs (seen 2026-12-01). Both are turned off.
- The virtual devices use python-evdev's ids (USB 0001:0001), so KWin's
  per-device settings kept applying after the switch to Rust. Creating them
  takes under a second (log, 2026-12-01).
- The KWin script is written to `$XDG_RUNTIME_DIR/linmbc/focus.js` at start (KWin
  loads scripts from a path).
- uinput drops codes a device did not declare: the virtual mouse declares the
  `BTN_MISC` + `BTN_MOUSE` blocks and every `REL_*` up to `REL_HWHEEL_HI_RES`
  (a test ties them to the routing). Discovery skips `devices/virtual/input/`
  (uinput) only: Bluetooth LE mice live under `devices/virtual/misc/uhid/`.
- Grabs die with the daemon: every input fd is `O_CLOEXEC` (seen in
  `/proc/<pid>/fdinfo`, so the window the tray starts inherits none) and
  evdev's `.release` ungrabs (kernel `evdev.c`).
- Tray and shortcuts are tested on a private bus (`dbus-run-session`, isolated
  `XDG_*`, remapping off: no device is opened); `cargo build` first, `cargo test`
  does not rebuild `target/debug/linmbc-daemon`. kglobalaccel flags:
  `SetPresent = 2`, `IsDefault = 8` (kglobalaccel `kglobalaccel_p.h`).
- winit 0.30 ignores a window icon on Wayland: the taskbar icon comes from
  `linmbc.desktop` (matched by the app id), so a checkout run without the
  package shows a generic icon. Anything failing while loading it only turns
  automatic switching off — it must never take the daemon down.
- GUI (egui 0.37, checked 2026-12-01): panels are `egui::Panel::top/left/bottom`
  inside `App::ui(ui)`, dialogs `egui::Modal`. CJK text needs no bundled font:
  eframe's `system_fonts` fallback loads one on demand. Recording keys works
  from egui's physical keys (US positions) and modifier state only: no numpad,
  Caps Lock, right-hand modifiers or Super — the keys field takes those typed.
  `cargo deny` exceptions for the toolkit are explained in `deny.toml`.
- egui traps hit here: `Ui::dnd_drag_source` lays a drag-only area over its
  contents, so a button inside never gets a click (the profile list senses
  click+drag on the button itself); a nested `ui.horizontal` in a `Grid` row is
  laid out at the default row height and its response only senses hover.
- Catalog texts may carry a little HTML (written for Qt); `ui/mapping` strips it.
  egui needs `dialog.ok`/`dialog.cancel` (in all ten catalogs).

GUI behaviour (decided with the user, 2026-10-07 to 2026-12-01):
- Keys field (changed 2026-12-06, user: "the user just types erf and it is used
  in that sequence"): text without "+" is keys one after another ("erf" = E, R,
  F; each word a key name or its characters, "space e" = Space, E); "+" joins
  keys pressed together ("E+R", "Ctrl+er" = Ctrl+E+R); "," separates steps. A
  key name wins over its letters ("end" = End; "e, n, d" for letters). The field
  shows a run of letters/digits back as typed ("erf"), unless that would read
  differently ("E, N, D"). Profiles saved as E+R+F keep showing "E+R+F".
  The "?" next to the field explains this.
- One window at a time (user, 2026-12-06: each tray click opened another): the
  window owns `io.github.johnsonmauro.LinMBC.Window` on the session bus; a second
  launch calls its `Raise` and exits (`instance.rs`). winit 0.30's `focus_window`
  is a no-op on Wayland, so on KDE the first window loads a one-shot KWin script
  (`kwin/raise.js`, plugin `linmbc-raise`) that activates the `linmbc` window
  (not yet seen working on the live desktop, 2026-12-06).
- The tray's "Quit" (and the daemon's `Quit` method) closes the window too
  (user, 2026-12-06: "Quit does nothing" with the window open). The window
  restarts a daemon that vanishes, so the daemon first calls the window's `Quit`
  (`bus::close_window`, 2 s timeout) and stops only after the reply; the window
  sets its flag before replying, so the restart can never win (the window's name
  and its daemon client are separate connections: no ordering between them).
- One row per button of the detected mouse (no "add button"). `BTN_LEFT` can be
  configured only in game profiles, never in `Default` (outside games the
  desktop would lose its click).
- On/off: a bold label shows the state ("Remapping is off") and the button names
  the action ("Turn on"). A single "On"/"Off" button was read as the action and
  left remapping off. The button stays disabled ("Turning on…") until
  `StateChanged` confirms the value asked, or an error, or 10 s: the Python
  daemon's first enable blocked ~2–3 s and a second click queued behind it
  undid the first.
- Profile order is GUI-only (`~/.config/linmbc/gui.toml`, drag and drop);
  `Default` is pinned on top. Removing a profile asks for confirmation.

Tests and files:
- Tests never create a virtual keyboard: anything written to it would type
  into the real session. Use fakes for the sink.
- Daemon files: config `~/.config/linmbc/config.toml`, profiles
  `~/.config/linmbc/profiles/*.toml`, log `~/.local/state/linmbc/daemon.log`
  (all honour `XDG_*`, which is how to run an isolated instance).

## Skills (`.claude/skills/`)

| Change | Load |
|---|---|
| The window or the daemon's tray: state, dialogs, client thread, tests | `egui-app` |
| How the window looks: colours, contrast, spacing, icons | `egui-styling` (+ `egui-app`) |

## Phases

1. **Spike** (scripts outside the clone): udev access, button/wheel codes done.
   Grab/latency/crash-release are now tested through the first playable slice.
2. **Daemon:** profiles + the four action types, with tests. First slice
   (2026-10-07): button → key/combo only, manual profile, log file, together
   with a minimal GUI so it can be tried in a game.
3. **KWin script + D-Bus:** done (2026-10-07). Verified in Last Epoch: the
   window reports `steam_app_899770` and remapped keys reach the game.
4. **GUI + tray.** Tray, manual switch and sequences decided 2026-12-01 (above).
5. **Packaging:** Arch package done (2026-10-07): udev rule, systemd user
   service, .desktop, icon, licences. Installed with pacman and started at
   login (KWin script loaded). Other distros not packaged yet.
6. **Rust port** (branch `rust-port`, 2026-12-01): R1 daemon in Rust — done,
   packaged and verified in a game; R2 egui GUI — running, dialogs being
   checked by hand; R3 remove Python — done in the tree (package build pending).

Detailed roadmap: `../linmbc.local-context/roadmap/roadmap.md`.
