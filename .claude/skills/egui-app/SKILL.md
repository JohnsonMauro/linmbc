---
name: egui-app
description: Use before editing the LinMBC window (anything in crates/linmbc_gui — ui/mod.rs, ui/model.rs, ui/profiles.rs, ui/mapping.rs, ui/game.rs, client.rs, capture.rs, main.rs) or the daemon's tray (crates/linmbc_daemon/src/tray.rs). Covers where state lives, ids, eframe App logic vs ui, the zbus 6 client thread and repaint, panels and Modal dialogs, key recording, overlapping widgets (the drag-and-drop click trap), headless pointer tests, accessibility, per-frame cost, the StatusNotifierItem + dbusmenu tray on zbus 6, and the machine rule (the user may be playing — capped builds, never start the window or take screenshots without asking). For colours, contrast and spacing load egui-styling too.
---

# The LinMBC window (egui/eframe) and the daemon's tray

egui and eframe are pinned to `=0.37.0` in `crates/linmbc_gui/Cargo.toml`, and
egui breaks its API between minors. Everything below was read in the 0.37.0 source
(`~/.cargo/registry/src/*/egui-0.37.0/`, `eframe-0.37.0/`) and in this repo on
2026-12-01. When the pin moves, re-read the installed source before trusting a
detail here.

## Machine rule first

The user plays games on this machine while the agent works. A full-speed
`cargo build --release` made `systemd-oomd` kill the game on 2026-12-01.

- Every cargo or makepkg command runs in the capped scope:
  `systemd-run --user --scope --quiet -p MemoryHigh=3G -p MemoryMax=4G -p CPUWeight=1 -p IOWeight=1 -E CARGO_BUILD_JOBS=2 nice -n 19 ionice -c3 <cmd>`
  (the `"${CAP[@]}"` array of `CLAUDE.md` §Commands). `cargo test -p linmbc_gui --offline`
  is enough for window work: ~60 tests, no window, no bus.
- Never start the window (`cargo run -p linmbc_gui`, `linmbc`), take a screenshot
  or send synthetic input (xdotool, gdbus `Event` clicks on the tray) while the
  user may be playing: a new window takes the game's focus, and a tray click can
  turn remapping off mid-fight. Ask first. Prefer the headless tests below; they
  see clicks, drags and rects without a window.

## Situation → section

| Changing… | Read |
|---|---|
| State, a new field, where to keep it | §Where state lives |
| A new call to the daemon or a new signal | §The D-Bus client thread |
| A new panel, dialog, confirmation | §Panels and dialogs |
| The keys field or Record | §Recording keys |
| A list row, a drag, a double click | §Overlapping widgets and clicks |
| Any widget behaviour | §Tests without a window |
| An icon-only button | §Accessibility |
| Anything drawn every frame | §Per-frame cost |
| The tray menu or icon | §The tray (daemon side) |

## Where state lives

egui is immediate mode: `LinmbcApp::ui` runs every frame and lays out, paints and
reads input in one go. egui keeps only superficial widget state (scroll offset,
open collapsing header, text cursor) in its `Memory`, keyed by `Id`. Everything that
matters lives in our structs:

| What | Where |
|---|---|
| Daemon state, on/off wait, log, selected profile, requests to send | `ui::model::Model` (no egui types; unit-tested) |
| Window-only state (open dialog, the match list being typed) | `ui::LinmbcApp` in `ui/mod.rs` |
| A dialog's inputs | `MappingForm` (`ui/mapping.rs`), `GameForm` (`ui/game.rs`): plain structs, `show()` returns an `Outcome` |
| Language, profile order | `GuiSettings` in `~/.config/linmbc/gui.toml` (`linmbc_core::settings`, re-exported by `crate::settings`) |
| Profiles | TOML files through `store::ProfileStore` (the daemon reads them; `Request::ReloadProfiles` after a save) |

eframe's `persistence` feature is **off** (not in eframe's defaults, not enabled in
`Cargo.toml`): there is no `App::save`, no `cc.storage`. Persist through
`GuiSettings` + `save_settings`, which the daemon's tray also reads (it follows the
window's language).

Keep rules out of drawing code: a new behaviour goes into `Model` or a form as a
plain method with a test, and the drawing code only calls it.

## Ids

A widget with state needs an id stable across frames and unique in the window.

- Modals: `egui::Id::unique(...)` — `"remove"`, `"error"`, `"add-profile"`,
  `("mapping", self.source)` (a tuple, no `format!`).
- `ComboBox::from_id_salt`, `ScrollArea::id_salt`, `CollapsingHeader::id_salt`,
  `Grid::new(..)`: every scroll area here has its own salt (`"profiles"`,
  `"buttons"`, `"log-lines"`, `"games"`, `"seen"`); a new one needs a new salt.
- Deprecated in 0.37: `Id::new` (→ `Id::unique` or `IdSalt::new`) and `Ui::id`
  (→ `Ui::scope_id`). Clippy runs with `-D warnings` (`CLAUDE.md` §Commands), so
  a deprecated call fails the check.
- Stateful widgets inside a loop: `ui.push_id(key, |ui| …)` per item. The current
  loops (profile rows, button rows) hold only stateless buttons and labels.

## eframe `App`: `logic` vs `ui`

`impl eframe::App for LinmbcApp` (`ui/mod.rs`):

- `logic(ctx, frame)` runs before each `ui` (and alone while the window is hidden):
  drains `Client::drain()` into `Model::apply`, loads the log tail on the first
  state, runs `Model::tick` (the 10 s on/off timeout), flushes `Model::outbox` to
  the client, and asks `request_repaint_after(500 ms)` only while an on/off answer
  is pending. No painting here.
- `ui(ui, frame)` draws the panels, then the dialogs, then flushes again (clicks
  push requests during drawing).

eframe repaints only on input or on request, so the idle window uses no CPU. The
D-Bus thread wakes it with `ctx.request_repaint()` (`main.rs` hands it as the
`wake` closure of `Client::spawn`). Do not add a continuous repaint.

## The D-Bus client thread (zbus 6)

`client.rs`. zbus 6 has no blocking API, so one thread (`linmbc-dbus`) runs a
single `zbus::block_on(run(..))`:

- `select_all` over: the window's requests (`futures_channel::mpsc::unbounded`,
  sent with `Client::send` → `unbounded_send`), each daemon signal stream
  (`receive_state_changed`, `receive_log`, `receive_button`), and the bus name's
  owner (`DBusProxy::receive_name_owner_changed_with_args(&[(0, BUS_NAME)])`, plus
  one `name_has_owner` at start).
- Results go back as `Event`s over `std::sync::mpsc`, each followed by `wake()`.
- The proxy is built with `.cache_properties(CacheProperties::No)`: the daemon may
  be absent.
- A daemon error's own text is `zbus::Error::MethodError(_, Some(text), _)`
  (`message()`), shown in the log as `error.dbus`.
- `Event::Available(false)` makes `Model::apply` queue `Request::StartDaemon`
  (`systemctl --user --no-block start linmbc.service`, else the `linmbc-daemon`
  beside the binary).

Adding a daemon call: the method in `crates/linmbc_daemon/src/bus.rs`, the same
method in the `#[zbus::proxy] trait Daemon`, a `Request` variant and its arm in
`handle`, a `Model` method that pushes the request to `outbox`, and a model test
that asserts the outbox. State the daemon sends is JSON (`DaemonState`, every
field `#[serde(default)]`): a new key must not break an older window
(`missing_and_unknown_keys_are_tolerated`).

## Panels and dialogs

- Panels (0.37): `egui::Panel::top("top")`, `Panel::bottom("log")`,
  `Panel::left("profiles").resizable(false).exact_size(260.0)`, then
  `CentralPanel::default()`, all `.show(ui, …)` inside `App::ui`, in that order.
  `TopBottomPanel` and `show_inside` are the deprecated names.
- Dialogs are `egui::Modal::new(id).show(ctx, |ui| …)`, one at a time through
  `enum Dialog` in `LinmbcApp::dialog`. A form's `show` returns
  `Outcome::{Open, Cancel, Save/Add}`; `modal.should_close()` (Esc or a click on
  the backdrop) becomes `Cancel` when nothing else happened.
- A modal button that needs `&mut self` (save, remove) cannot run inside the
  closure — the form borrows `self.dialog`. Return a `Deferred`
  (`Box<dyn FnOnce(&mut LinmbcApp)>`) and run it after the match (`dialogs()`).
- `ModalResponse::should_close` consumes Esc with `consume_key` when it is called,
  after the content ran (`egui-0.37.0/src/containers/modal.rs`). So the mapping
  dialog's recorder removes every `Event::Key` in `keys_row` while recording
  (`ui.input_mut(|i| i.events.retain(..))`), and `show()` also ignores
  `should_close` while `recording.is_some()`.
- Every button text comes from the catalogs (`tr`, `tr_with`): egui translates
  nothing, so OK/Cancel are `dialog.ok`/`dialog.cancel` (all ten catalogs).
  Catalog texts may hold a little HTML written for Qt: pass them through
  `mapping::plain`.

## Recording keys

`capture.rs` + `MappingForm::keys_row`. egui reports
`Event::Key { key, physical_key, pressed, repeat, .. }`; `physical_key` is the US
position, so the recorded code is layout-independent (`evdev_code`). `egui::Key`
has no numpad, Caps Lock, Super or modifier keys: Ctrl/Shift/Alt arrive only as
`i.modifiers` (left and right not told apart), and `KeyCapture::frame` turns their
changes between frames into `KEY_LEFTCTRL`/`KEY_LEFTSHIFT`/`KEY_LEFTALT` presses.
Keys taken by global shortcuts never reach the window. The keys field still accepts
all of those typed.

## Images, fonts, app id

- Flags: `egui_extras` with `svg`, `install_image_loaders` in `main.rs`, then
  `Image::from_bytes("bytes://flag-<code>.svg", bytes).fit_to_exact_size(..)` from
  the compiled-in `i18n::FLAGS`.
- CJK needs no bundled font: eframe's default `system_fonts` feature loads a system
  font for characters egui's fonts lack (日本語/한국어/简体中文 on KDE).
- `ViewportBuilder::with_app_id("linmbc")` is the Wayland app id; it matches
  `packaging/linmbc.desktop` (`StartupWMClass=linmbc`, `Icon=linmbc`), so KDE shows
  the icon. The title is set once at start from `tr("app.title")`; a language
  switch does not retitle the window.

## Overlapping widgets and clicks

Where interactive widgets overlap, the one added last wins the input
(`hit_test.rs`). Two traps already hit here:

- `Ui::dnd_drag_source(id, payload, |ui| ui.add(button))` adds the contents, then a
  drag-only `interact` over them, so the button never gets a click (the profile
  could be dragged but not picked). `ui/profiles.rs` instead makes the whole row
  one widget (`profile_row`: `allocate_exact_size` full width, 28 pt, with
  `Sense::click_and_drag()`), paints its fill and name itself, and adds the 🗑
  button afterwards with `ui.put` so the button wins its own clicks (user,
  2026-12-02: pick a profile by clicking anywhere on its row, as in the Qt
  version). It calls `DragAndDrop::set_payload` on `drag_started()` (egui clears
  it on release), draws the dragged label in an `Area` with `Order::Tooltip` at
  `pointer_interact_pos()`, and reads drops with
  `row.pick.dnd_release_payload::<String>()` (`contains_pointer`, so it works while
  another row is dragged). A click with no motion still reports `clicked()`.
- `ui.horizontal(…).response` only senses hover: its `clicked()`/
  `double_clicked()` are never true. The button table makes the mouse icon
  (`icons::mouse_icon`, `Sense::click()`) and the name
  (`Label::new(..).sense(Sense::click())`) clickable and ORs their
  `double_clicked()`.

## Tests without a window

No `egui_kittest` in the tree. Three layers, all in `cargo test`:

1. Rules in `Model` and the forms: plain unit tests (`ui/model.rs`,
   `ui/mapping.rs`, `ui/game.rs`, `capture.rs`).
2. A widget driven on a bare `egui::Context` (`ui/profiles.rs` tests): make the
   widget a function that returns what the user did **and the rects it drew**
   (`Outcome::name_rects`) so the test can aim, then per frame
   `ctx.run_ui(RawInput { screen_rect: Some(..), events, .. }, |ui| …)` with
   `Event::PointerMoved` and `Event::PointerButton { .. }`. A click is three frames
   (move, press, release); a drag is press, several moves, release. Call
   `output.textures_delta.clear()` on every `FullOutput`, or epaint asserts
   ("unapplied deltas"). This caught the `dnd_drag_source` click no model test
   could.
3. Colours: the contrast test in `ui/icons.rs` (see egui-styling).

Model tests need no client: they read `Model::outbox`. A test that needs a `Client`
uses `Client::detached()` (requests into a channel the test reads, events from a
sender it holds). Never `Client::spawn` in a test: it connects to the real session
bus, and `Available(false)` makes the model start the daemon.

## Accessibility

eframe's default features include `accesskit` (the crate keeps the defaults), so the
window is exposed to screen readers. Text widgets carry their text as the name. The
icon-only buttons (`⚙` and `✕` in the button table, `🗑` in the profile list) call
`response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr(..)))` after
`ui.add`: it replaces the glyph the `Button` registered as its label. A new icon-only
button does the same.

Tested without a window (`ui::button_labels` in `ui/mod.rs`):
`ctx.enable_accesskit()` before `run_ui`, then the button nodes' `label()` in
`output.platform_output.accesskit_update` (tests in `ui/profiles.rs`, `ui/buttons.rs`;
seen failing with the glyphs before the fix).

## Per-frame cost

Whatever `ui` does runs on every repaint (each pointer move over the window).

- `ProfileStore::list()` is called every frame (`Model::profile_names`,
  `Model::selected_profile`). It stats the `*.toml` files (path, inode, mtime, size)
  and parses them again only when that changed; otherwise it clones the cached
  map. Hand edits and the store's own atomic saves both change the stamp.
- Build hover text that needs work with `on_hover_ui(|ui| …)` (built only while
  hovered); plain `on_hover_text(tr(..))` is a catalog lookup.
- Ids in a loop: tuples, not `format!`.

## The tray (daemon side)

The window has no tray. The **daemon** serves it on its own zbus 6 connection
(`crates/linmbc_daemon/src/tray.rs`, wired in `main.rs`), so it exists whenever the
daemon runs. `tray-icon`/`ksni` were not used: both sit on zbus 5.

- `org.kde.StatusNotifierItem` at `/StatusNotifierItem` (`Item`): `IconName`
  `linmbc`, `OverlayIconName` `media-playback-pause` while remapping is off,
  else `OverlayIconPixmap` with a drawn green dot (`dot()`, ARGB32 in network byte
  order, 16/24/32 px) while a toggle loop or a repeat plays
  (`Service::is_looping`; `main.rs` updates the tray when it flips),
  `ToolTip` `(sa(iiay)ss)`, `ItemIsMenu` false so a left click calls `Activate`
  (opens the window); `SecondaryActivate` (middle click) toggles remapping. Signals
  `NewToolTip`, `NewOverlayIcon`.
- `com.canonical.dbusmenu` at `/MenuBar` (`Menu`): the menu is plain data
  (`menu()` → `BTreeMap<i32, Entry>`, unit-tested), `layout()` builds
  `Layout { id, properties, children: Vec<Variant> }`; a test asserts
  `Layout::SIGNATURE == "(ia{sv}av)"`. Items use `label`, `type = "separator"`,
  `toggle-type` checkmark/radio + `toggle-state`, `children-display = "submenu"`.
  `Tray::update` bumps the revision and emits `LayoutUpdated` only when the state
  changed.
- zbus 6 names: `Variant`, `OwnedVariant`, `Structure`, `Type` from the crate root
  (`zbus::zvariant` is the deprecated alias).
- `#[zbus::interface]` impls carry
  `#[allow(clippy::unused_self, clippy::unnecessary_literal_bound, clippy::needless_pass_by_value)]`;
  unused D-Bus arguments keep plain names and are dropped with `let _ = (x, y);`.
- Registration: `register` calls `RegisterStatusNotifierItem(BUS_NAME)`; without a
  watcher it returns `Err` and the daemon logs that the window has the same
  controls. `keep_registered` registers again on every `NameOwnerChanged` of
  `org.kde.StatusNotifierWatcher` (Plasma's shell restarting).
- Texts come from `linmbc_core::i18n` in the window's language, re-read from
  `gui.toml` each time the menu is built.
- "Open" starts the window with `systemd-run --user --quiet --collect -- linmbc`
  (sibling binary first), so it is not in the service's cgroup and survives a
  daemon restart. A second `linmbc` does not open: it calls `Raise` on the first
  (bus name `io.github.johnsonmauro.LinMBC.Window`, `instance.rs`) and exits. The
  first un-minimises, asks for focus and attention, and on KDE runs
  `kwin/raise.js` through KWin's scripting (winit's Wayland `focus_window` is a
  no-op). `instance.rs` tests the claim on its own `dbus-daemon`, never the
  session bus (a test there would raise the user's window over the game).
- "Quit" first calls `Quit` on that window name (`bus::close_open_window`), then
  stops the daemon. Without it the window saw the daemon vanish
  (`Available(false)` → `StartDaemon`) and started the packaged one again, so
  Quit seemed to do nothing (2026-12-06). The window sets `Remote::quit` before
  its reply; `logic()` checks it before draining events and `Model::quit` drops
  any queued `StartDaemon`. zbus 6 reports a name nobody owns as
  `Error::FDO(ServiceUnknown)`, not `MethodError` (the test caught it).
- "Start at login" (`AUTOSTART`, a checkmark, only when `systemctl --user
  is-enabled linmbc.service` says enabled/disabled): the state lives in
  `Shared::autostart`, not in `TrayState` (the main loop does not own it). It is
  read at `Tray::new` and again in `AboutToShow(0)` (the window may have changed
  it), which bumps the revision and emits `LayoutUpdated`. The click runs in
  `Menu::clicked` (it needs the shared state) and logs through `Command::Log`. The
  window shows the same switch in the top bar (`Model::autostart`, reread when
  the window gains focus).
- Read-only look at a running tray: `qdbus6 org.kde.StatusNotifierWatcher
  /StatusNotifierWatcher org.kde.StatusNotifierWatcher.RegisteredStatusNotifierItems`,
  and `gdbus call --session --dest io.github.johnsonmauro.LinMBC --object-path
  /MenuBar --method com.canonical.dbusmenu.GetLayout -- 0 -1 '@as []'` (`--` before
  `-1`). The installed daemon must be a build with the tray, or the answer is
  `UnknownObject`. Never send `com.canonical.dbusmenu.Event` to the user's daemon:
  that is a real click.
