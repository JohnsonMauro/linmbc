<p align="center"><img src="crates/linmbc_gui/icons/linmbc.svg" width="112" alt="LinMBC logo"></p>

# LinMBC

Per-application mouse button remapping for Linux (Wayland first), inspired by
[X-Mouse Button Control](https://www.highrez.co.uk/downloads/xmousebuttoncontrol.htm)
for Windows.

LinMBC is an independent project and is not affiliated with Highrez.

> **Status:** alpha (0.1.0a5). Usable on KDE Plasma 6 (Wayland); tested on
> CachyOS with Last Epoch (Steam/Proton) and Diablo IV (Lutris). Expect rough
> edges and please [report what breaks](https://github.com/JohnsonMauro/linmbc/issues).

Website: <https://johnsonmauro.github.io/linmbc-site/>

![LinMBC main window: a game profile with the side buttons remapped](docs/screenshot.png)

<p align="center"><img src="docs/screenshot-button.png" width="474" alt="Button settings: keys, how a click sends them, and the delay"></p>

## What it does

- Remaps the buttons of any evdev mouse to keys or key combos, per game.
- Each button can **hold** the keys, press them **once**, **toggle** a loop
  (until clicked again) or **repeat** them N times, with a fixed or random
  delay.
- **Key sequences**: type `erf` and the button presses E, then R, then F, the
  delay apart. Keys pressed together are joined with `+` (`E+R`, `Ctrl+2`);
  commas mix both (`erf, Ctrl+2`).
- Switches profiles automatically when the focused window changes (KDE
  Plasma). Outside a game the `Default` profile applies.
- Or lock one profile by hand, from the window or the **tray icon** — also
  the way to switch profiles on desktops other than KDE.
- Tray menu: remapping on/off, profile, start at login, open the window
  (one window at a time: it brings the open one forward), quit. Global
  shortcuts for "on/off" and "next profile" can be set in KDE's System
  Settings → Shortcuts → LinMBC.
- "Add profile" lists your installed Steam and Lutris games and fills in the
  window match.
  It also lists the windows focused since LinMBC started: pick one and the
  match is filled in. Games that share a window class (Lutris ones are all
  `steam_app_default`) are matched by their window title, e.g. `Diablo IV`.
- Every physical mouse is used automatically (USB, Bluetooth), including
  hotplug.
- GUI in English, Português (Brasil), Español, Français, Deutsch, Русский,
  Polski, 日本語, 한국어 and 简体中文 (machine translated, review welcome).

## Supported systems

| | |
|---|---|
| **Tested** | Arch Linux / CachyOS, KDE Plasma 6 on Wayland, systemd |
| **Works, with a limit** | Other desktops: buttons are remapped, but only with the `Default` profile (the focused window is read through KWin) |
| **Not tested yet** | Other distributions (Debian/Ubuntu, Fedora, openSUSE…), Plasma on X11 |
| **Not supported** | Distributions without systemd-logind (the device permission rule relies on `uaccess`); headless systems |

Requirements: a graphical session with OpenGL (any current Mesa or NVIDIA
driver), systemd.

## Install

### Arch Linux / CachyOS

Prebuilt package from the
[releases page](https://github.com/JohnsonMauro/linmbc/releases) (alphas are
pre-releases): download the `.pkg.tar.zst` and its `.sha256`, then

```bash
sha256sum -c linmbc-*.pkg.tar.zst.sha256
sudo pacman -U linmbc-*.pkg.tar.zst
```

The package is not signed, so install it from the downloaded file
(`pacman -U <url>` requires a signature by default).

Or build it yourself:

```bash
git clone https://github.com/JohnsonMauro/linmbc.git
cd linmbc/packaging/arch
makepkg -si
```

The package installs the app, the udev rule that gives your user access to
mice (and only mice), a systemd user service, the menu entry and the icon.
pacman reloads udev for you.

Then start the daemon now and at every login:

```bash
systemctl --user enable --now linmbc.service
```

**Start at login**, in the window and in the tray menu, turns the second part
on or off later.

Open **LinMBC** from the application menu (if the daemon is not running, the
app starts it) and press **Turn on**. The daemon remembers that choice.

To update, install the new release's package (or pull and run `makepkg -si`
again), then `systemctl --user restart linmbc.service`.

### Other distributions

Not packaged or tested yet. What a package needs, from `packaging/`:

- `udev/70-linmbc.rules` → `/usr/lib/udev/rules.d/`
- `systemd/linmbc.service` → `/usr/lib/systemd/user/` (expects `/usr/bin/linmbc-daemon`)
- `linmbc.desktop` → `/usr/share/applications/`, and
  `crates/linmbc_gui/icons/linmbc.svg` → `/usr/share/icons/hicolor/scalable/apps/`
- the two programs, `linmbc` and `linmbc-daemon` (`cargo build --release`) →
  `/usr/bin/`

### Uninstall

```bash
systemctl --user disable --now linmbc.service
sudo pacman -R linmbc
```

Your profiles stay in `~/.config/linmbc/`; delete that folder to remove them.

## Files

| What | Where |
|---|---|
| Profiles (one TOML file per game) | `~/.config/linmbc/profiles/` |
| Daemon settings | `~/.config/linmbc/config.toml` |
| Daemon log | `~/.local/state/linmbc/daemon.log` |

## How it works

```
mouse ──evdev──▶ linmbc-daemon ──uinput──▶ virtual mouse + keyboard ──▶ compositor/apps
                     ▲
     KWin script ────┘ (D-Bus: focused window → profile)
                     ▲
     LinMBC (GUI) ───┘ (D-Bus: on/off, state; edits the profile files)
```

- The daemon runs as a systemd user service, so remapping keeps working after
  the GUI is closed.
- It reads **mouse devices only** and never opens a keyboard.
- If anything goes wrong it releases every mouse, so your mouse goes back to
  normal.

## A note on games

Remapping one button to another key is a 1:1 input change. Macros and turbo
send several inputs per press, which some online games forbid in their terms of
service. Check the rules of the game before using them.

## License

[MIT](LICENSE). Flag icons from [flag-icons](https://github.com/lipis/flag-icons)
(MIT). The window embeds egui's default fonts (Ubuntu Font Licence 1.0, SIL OFL
1.1, MIT); their licences are in `packaging/licenses/egui-fonts/`.
