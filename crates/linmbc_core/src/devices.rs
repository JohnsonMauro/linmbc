//! Find physical mouse event nodes from sysfs, without opening any device node.
//!
//! Classification reads sysfs capability bitmaps only, so keyboard nodes are never
//! opened. A node is a mouse when it has `BTN_LEFT` + `REL_X`/`REL_Y` and declares no
//! keyboard keys (codes below `BTN_MISC` other than `KEY_UNKNOWN`). uinput devices
//! (including `LinMBC`'s own output) are skipped; Bluetooth LE mice (uhid) are not.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::keys::Code;
use crate::keys::code::{BTN_LEFT, BTN_MISC, KEY_A, KEY_Q, KEY_SPACE, KEY_UNKNOWN};

pub const SYSFS_ROOT: &str = "/sys";
const KEY_Z: Code = 44;
const KEYBOARD_LETTERS: [Code; 4] = [KEY_Q, KEY_A, KEY_Z, KEY_SPACE];
const REL_X: Code = 0;
const REL_Y: Code = 1;

/// A mouse's identity, stable across boots and replugs (eventN numbers are not):
/// "vendor:product:name".
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceKey(String);

impl DeviceKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MouseNode {
    pub path: String,
    pub keys: BTreeSet<Code>,
    /// The mouse function of a keyboard (shares its HID device with a full keyboard,
    /// e.g. Keychron K8). Still grabbed, but not "the mouse" the user configures.
    pub on_keyboard: bool,
    // the identity: private, so `key` always matches it
    name: String,
    vendor: String,
    product: String,
    key: DeviceKey,
}

impl MouseNode {
    pub fn new(path: String, name: String, vendor: String, product: String) -> Self {
        let key = DeviceKey(format!("{vendor}:{product}:{name}"));
        Self {
            path,
            keys: BTreeSet::new(),
            on_keyboard: false,
            name,
            vendor,
            product,
            key,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn usb_id(&self) -> String {
        format!("{}:{}", self.vendor, self.product)
    }

    /// Computed once, when the node is found: read for every button event.
    pub fn key(&self) -> &DeviceKey {
        &self.key
    }
}

/// Decode a sysfs capability bitmap (64-bit words, most significant first).
fn bits(text: &str) -> BTreeSet<Code> {
    let words: Vec<u64> = text
        .split_whitespace()
        .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
        .collect();
    let mut set = BTreeSet::new();
    for (index, word) in words.iter().rev().enumerate() {
        for bit in 0..64 {
            if word >> bit & 1 == 1
                && let Ok(code) = Code::try_from(index * 64 + bit)
            {
                set.insert(code);
            }
        }
    }
    set
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).map_or_default(|s| s.trim().to_owned())
}

fn classify(event_dir: &Path) -> Option<MouseNode> {
    let dev = event_dir.join("device");
    let resolved = dev.canonicalize().unwrap_or_else(|_| dev.clone());
    // uinput devices (ours, other remappers) hang under devices/virtual/input. Not
    // all of /virtual/: BlueZ creates Bluetooth LE mice through uhid, under
    // devices/virtual/misc/uhid/ (kernel uhid.c sets the uhid misc device as parent).
    if resolved
        .to_string_lossy()
        .contains("/devices/virtual/input/")
    {
        return None;
    }
    let keys = bits(&read(&dev.join("capabilities/key")));
    let rels = bits(&read(&dev.join("capabilities/rel")));
    if !keys.contains(&BTN_LEFT) || !rels.contains(&REL_X) || !rels.contains(&REL_Y) {
        return None;
    }
    if keys
        .iter()
        .any(|&code| code < BTN_MISC && code != KEY_UNKNOWN)
    {
        return None;
    }
    let event = event_dir.file_name()?.to_string_lossy().into_owned();
    Some(MouseNode {
        keys,
        on_keyboard: shares_hid_with_keyboard(&resolved),
        ..MouseNode::new(
            format!("/dev/input/{event}"),
            read(&dev.join("name")),
            read(&dev.join("id/vendor")),
            read(&dev.join("id/product")),
        )
    })
}

/// True when another input of the same HID device has letter keys (a real keyboard).
///
/// Heuristic verified on a Keychron K8 (mouse keys live next to the keyboard) and a
/// WLMOUSE receiver (its macro keyboard is a separate HID device) — 2026-10-07.
fn shares_hid_with_keyboard(input_dir: &Path) -> bool {
    let Some(parent) = input_dir.parent() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return false;
    };
    entries.flatten().map(|e| e.path()).any(|sibling| {
        let is_input = sibling
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("input"));
        is_input && sibling != input_dir && {
            let keys = bits(&read(&sibling.join("capabilities/key")));
            KEYBOARD_LETTERS.iter().all(|k| keys.contains(k))
        }
    })
}

/// Physical mice, optionally filtered by "vvvv:pppp" or a name substring.
pub fn find_mice(filter: Option<&str>, sysfs_root: &Path) -> Vec<MouseNode> {
    let mut event_dirs: Vec<PathBuf> = std::fs::read_dir(sysfs_root.join("class/input"))
        .map_or_default(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("event"))
                })
                .collect()
        });
    event_dirs.sort();
    let mice = event_dirs.iter().filter_map(|dir| classify(dir));
    match filter {
        None => mice.collect(),
        Some(filter) => {
            let needle = filter.to_lowercase();
            mice.filter(|m| needle == m.usb_id() || m.name().to_lowercase().contains(&needle))
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUSE_KEYS: &str = "1f0000 1000000000000 0 0 0"; // BTN_LEFT..BTN_EXTRA + KEY_UNKNOWN
    const KEYBOARD_KEYS: &str = "1000000000007 ff980000000007ff febeffdfffefffff fffffffffffffffe";
    const POINTER_REL: &str = "1943"; // X, Y, HWHEEL, WHEEL, WHEEL_HI_RES, HWHEEL_HI_RES

    struct Node<'a> {
        event: &'a str,
        name: &'a str,
        keys: &'a str,
        rel: &'a str,
        vendor: &'a str,
        product: &'a str,
        virtual_: bool,
        /// Bluetooth LE (HID over GATT): `BlueZ` creates it through uhid.
        uhid: bool,
        hid: Option<&'a str>,
    }

    impl<'a> Node<'a> {
        fn new(event: &'a str, name: &'a str, keys: &'a str) -> Self {
            Self {
                event,
                name,
                keys,
                rel: "0",
                vendor: "36a7",
                product: "a868",
                virtual_: false,
                uhid: false,
                hid: None,
            }
        }

        fn pointer(mut self) -> Self {
            self.rel = POINTER_REL;
            self
        }

        /// Fake /sys/class/input/<event>; nodes with the same `hid` share one HID device.
        fn add(&self, root: &Path) {
            let parent = if self.virtual_ {
                "virtual/input".to_owned()
            } else if self.uhid {
                format!("virtual/misc/uhid/0005:046D:B023.0007/{}/input", self.event)
            } else {
                format!(
                    "pci0000:00/usb1/1-1/{}/input",
                    self.hid.unwrap_or(self.event)
                )
            };
            let dev = root
                .join("devices")
                .join(parent)
                .join(format!("input_{}", self.event));
            std::fs::create_dir_all(dev.join("capabilities")).unwrap();
            std::fs::create_dir_all(dev.join("id")).unwrap();
            for (file, text) in [
                ("name", self.name),
                ("capabilities/key", self.keys),
                ("capabilities/rel", self.rel),
                ("id/vendor", self.vendor),
                ("id/product", self.product),
            ] {
                std::fs::write(dev.join(file), format!("{text}\n")).unwrap();
            }
            let node = root.join("class/input").join(self.event);
            std::fs::create_dir_all(&node).unwrap();
            std::os::unix::fs::symlink(&dev, node.join("device")).unwrap();
        }
    }

    fn paths(mice: &[MouseNode]) -> Vec<&str> {
        mice.iter().map(|m| m.path.as_str()).collect()
    }

    #[test]
    fn finds_mouse_and_skips_keyboard_and_virtual() {
        let root = tempfile::tempdir().unwrap();
        Node::new("event8", "WL MOUSE", MOUSE_KEYS)
            .pointer()
            .add(root.path());
        Node::new("event11", "WL MOUSE Keyboard", KEYBOARD_KEYS).add(root.path());
        let mut virtual_mouse = Node::new("event30", "LinMBC virtual mouse", MOUSE_KEYS).pointer();
        virtual_mouse.virtual_ = true;
        virtual_mouse.add(root.path());

        let mice = find_mice(None, root.path());

        assert_eq!(paths(&mice), vec!["/dev/input/event8"]);
        assert_eq!(mice[0].usb_id(), "36a7:a868");
        assert_eq!(mice[0].name, "WL MOUSE");
        assert!(mice[0].keys.contains(&BTN_LEFT) && mice[0].keys.contains(&KEY_UNKNOWN));
    }

    #[test]
    fn a_bluetooth_le_mouse_under_uhid_is_a_mouse_but_uinput_devices_are_not() {
        let root = tempfile::tempdir().unwrap();
        let mut ble = Node::new("event40", "MX Anywhere 3 Mouse", MOUSE_KEYS).pointer();
        ble.uhid = true;
        ble.add(root.path());
        let mut ours = Node::new("event30", "LinMBC virtual mouse", MOUSE_KEYS).pointer();
        ours.virtual_ = true;
        ours.add(root.path());
        assert_eq!(
            paths(&find_mice(None, root.path())),
            vec!["/dev/input/event40"]
        );
    }

    #[test]
    fn node_with_pointer_and_keyboard_keys_is_refused() {
        let root = tempfile::tempdir().unwrap();
        Node::new("event4", "Combo receiver", "1f0000 0 0 0 fffffffffffffffe")
            .pointer()
            .add(root.path());
        assert_eq!(find_mice(None, root.path()), vec![]);
    }

    #[test]
    fn buttons_without_pointer_axes_are_not_a_mouse() {
        let root = tempfile::tempdir().unwrap();
        Node::new("event5", "Buttons only", MOUSE_KEYS).add(root.path());
        assert_eq!(find_mice(None, root.path()), vec![]);
    }

    #[test]
    fn match_by_usb_id_or_name_substring() {
        let root = tempfile::tempdir().unwrap();
        let mut keychron = Node::new("event3", "Keychron Mouse", MOUSE_KEYS).pointer();
        keychron.vendor = "3434";
        keychron.product = "0d80";
        keychron.add(root.path());
        Node::new("event8", "WL MOUSE", MOUSE_KEYS)
            .pointer()
            .add(root.path());

        assert_eq!(
            paths(&find_mice(Some("3434:0d80"), root.path())),
            vec!["/dev/input/event3"]
        );
        assert_eq!(
            paths(&find_mice(Some("wl mouse"), root.path())),
            vec!["/dev/input/event8"]
        );
    }

    #[test]
    fn device_key_is_stable_across_event_numbers() {
        let root = tempfile::tempdir().unwrap();
        Node::new("event8", "WL MOUSE", MOUSE_KEYS)
            .pointer()
            .add(root.path());
        assert_eq!(
            find_mice(None, root.path())[0].key().as_str(),
            "36a7:a868:WL MOUSE"
        );
    }

    #[test]
    fn mouse_function_of_a_keyboard_is_flagged() {
        let root = tempfile::tempdir().unwrap();
        // Keychron K8: the "Mouse" node shares its HID device with the full keyboard.
        let mut k8_mouse = Node::new("event3", "K8 Mouse", "ff0000 0 0 0 0").pointer();
        k8_mouse.hid = Some("kc");
        k8_mouse.add(root.path());
        let mut k8_keyboard = Node::new("event6", "K8 Keyboard", KEYBOARD_KEYS);
        k8_keyboard.hid = Some("kc");
        k8_keyboard.add(root.path());
        // WLMOUSE: its keyboard interface is a different HID device.
        let mut wl = Node::new("event8", "WL MOUSE", MOUSE_KEYS).pointer();
        wl.hid = Some("wl0");
        wl.add(root.path());
        let mut wl_keyboard = Node::new("event11", "WL MOUSE Keyboard", KEYBOARD_KEYS);
        wl_keyboard.hid = Some("wl1");
        wl_keyboard.add(root.path());

        let flags: Vec<(String, bool)> = find_mice(None, root.path())
            .into_iter()
            .map(|m| (m.name, m.on_keyboard))
            .collect();
        assert_eq!(
            flags,
            vec![("K8 Mouse".into(), true), ("WL MOUSE".into(), false)]
        );
    }

    #[test]
    fn bitmaps_read_most_significant_word_first() {
        assert_eq!(bits("1 0"), BTreeSet::from([64]));
        assert_eq!(bits("1943"), BTreeSet::from([0, 1, 6, 8, 11, 12]));
    }
}
