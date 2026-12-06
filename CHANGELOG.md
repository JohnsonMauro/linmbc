# Changelog

## 0.1.0a7 — a dot in the tray while a macro plays

- The tray icon shows a small green dot while a toggle loop or a repeat is
  playing, and its tooltip says "Macro running". The dot goes away when the
  loop is clicked off, the repeat ends or the profile changes. Single taps
  and held keys do not light it.

## 0.1.0a6 — type key sequences, one window, start at login

- Key sequences are typed as they are pressed: `erf` presses E, then R, then
  F, the delay apart. `+` still joins keys pressed together (`E+R`,
  `Ctrl+2`) and commas mix both (`erf, Ctrl+2`). A key name wins over its
  letters: `end` is the End key, `e, n, d` the three letters. Profiles saved
  as `E+R+F` keep pressing the keys together.
- One window at a time: clicking the tray icon or opening LinMBC again brings
  the open window forward instead of opening another one.
- "Start at login", in the window's top bar and the tray menu, turns starting
  with the session on or off.
- Fix: "Quit" in the tray did nothing while the window was open (the window
  started the background service again at once). Quit now closes the window
  too.

## 0.1.0a5 — smaller programs, clearer key errors

- The window opens 1100 px wide: at 1000 px the button table's clear button
  was cut off in seven of the ten languages.
- Smaller programs: the window is 13.8 MB instead of 25.5 MB, the daemon
  3.0 MB instead of 4.4 MB. The window now draws with OpenGL only; Vulkan is
  no longer used.
- Clearer errors in the keys field: a missing key, an unknown name, or a key
  joined to itself with "+" (the message shows the comma form, "T, E, S, T",
  for keys one after another).

## 0.1.0a4 — rewritten in Rust

- The daemon and the window are now Rust programs (`linmbc-daemon`,
  `linmbc`); Python, PySide6, dbus-python and PyGObject are no longer needed.
  Profiles, settings, the log and the D-Bus interface are unchanged, so
  existing profiles keep working.
- New window (egui): the same profiles, buttons, dialogs and languages.
- Fix: clicking a game profile in the list now selects it, and double-clicking
  a button row opens its settings.
- A profile is picked by clicking anywhere on its row, as in the old window;
  the selected row is shown by a tinted background.
- Screen readers name the icon-only buttons (configure, clear, remove).
- A mouse that another program holds is logged once, not every 2 seconds.
- Key sequences: "1, 2, 3" in the keys field presses one key after another,
  the delay apart.
- Tray icon (KDE Plasma): remapping on/off, profile (automatic or locked to
  one), open the window, quit.
- Lock a profile by hand from the window or the tray: the profile switch for
  desktops without KWin.
- Global shortcuts (KDE): "turn remapping on or off" and "next profile",
  keys chosen in System Settings → Shortcuts → LinMBC.
- "Add profile" also lists installed Lutris games.
- Fix: extra buttons (BTN_0..BTN_9) and wheel/dial axes outside the common
  set were lost while the mouse was grabbed; such buttons can now be
  configured too.
- Fix: Bluetooth LE mice were not detected.

## 0.1.0a3 — a clearer on/off switch

- The main window shows the state ("Remapping is off") apart from the
  button, which now names the action ("Turn on" / "Turn off"). The old
  "On"/"Off" button showed the state and was easy to read as the action,
  leaving remapping off.
- Fix: clicking the switch twice while the service was starting (the first
  "on" takes 2–3 s) turned remapping back off. The button now waits for the
  service to confirm ("Turning on…").

## 0.1.0a2 — games that share a window class

- Profiles also match the focused window's title, and a title match wins
  over a class match. Lutris/umu games without a umu id all get the window
  class `steam_app_default` (their launcher too); a profile matching
  `Diablo IV` now tells that game apart. Tested with Diablo IV through
  Lutris (Battle.net, GE-Proton).
- "Add profile" lists the windows focused since LinMBC started: pick one and
  the match is filled in (the title for `steam_app_default`, else the class).
- Fix: restarting the service while a mouse button was held left that button
  stuck on the desktop (menus and panel stopped reacting until the next
  click). A mouse is now grabbed only once every button is up.

## 0.1.0a1 — first alpha

First public build. Tested on CachyOS with KDE Plasma 6 (Wayland) and Last
Epoch through Steam/Proton.

- Remaps the buttons of any evdev mouse to keys or key combos, per game.
- Four click modes: hold, once, loop until clicked again, repeat N times;
  fixed or random delay.
- Profiles switch with the focused window on KDE Plasma (a KWin script loaded
  at runtime); the `Default` profile applies outside games.
- "Add profile" lists installed Steam games and fills in the window match.
- Every mouse grabbed automatically, several at once, with hotplug.
- Fail-open: any unexpected error releases every mouse.
- GUI in 10 languages (machine translated, review welcome).
- Arch package (`packaging/arch/PKGBUILD`): app, udev rule for mice only,
  systemd user service, menu entry and icon.

Known limits: other desktops get the `Default` profile only; other
distributions are not packaged or tested yet.
