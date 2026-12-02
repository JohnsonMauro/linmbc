//! The window's preferences, `~/.config/linmbc/gui.toml` (same file and format as
//! the Python GUI). The daemon reads only `language`, for its tray menu.

use std::io;
use std::path::{Path, PathBuf};

use crate::config::config_dir;
use crate::tomlw::{toml_str, toml_str_list, write_atomic};
use toml::{Table, Value};

use crate::i18n::AUTO;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiSettings {
    pub language: String,
    /// Names as dragged in the list; others go last.
    pub profile_order: Vec<String>,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            language: AUTO.to_owned(),
            profile_order: Vec::new(),
        }
    }
}

pub fn settings_path() -> PathBuf {
    config_dir().join("gui.toml")
}

pub fn load_settings(path: &Path) -> GuiSettings {
    let Some(data) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.parse::<Table>().ok())
    else {
        return GuiSettings::default();
    };
    let language = match data.get("language") {
        Some(Value::String(language)) => language.clone(),
        _ => AUTO.to_owned(),
    };
    let profile_order = match data.get("profile_order") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    GuiSettings {
        language,
        profile_order,
    }
}

pub fn save_settings(settings: &GuiSettings, path: &Path) -> io::Result<()> {
    let text = format!(
        "language = {}\nprofile_order = {}\n",
        toml_str(&settings.language),
        toml_str_list(&settings.profile_order)
    );
    write_atomic(path, &text)
}

/// `names` sorted by the saved order; names not in it keep their order, at the end.
pub fn ordered(names: &[String], order: &[String]) -> Vec<String> {
    let rank = |name: &String| order.iter().position(|o| o == name).unwrap_or(order.len());
    let mut sorted: Vec<(usize, usize, String)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (rank(n), i, n.clone()))
        .collect();
    sorted.sort();
    sorted.into_iter().map(|(_, _, n)| n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.toml");
        let settings = GuiSettings {
            language: "pt_BR".into(),
            profile_order: strings(&["PoE2", "Last \"Epoch\""]),
        };
        save_settings(&settings, &path).unwrap();
        assert_eq!(load_settings(&path), settings);
    }

    #[test]
    fn bad_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.toml");
        std::fs::write(&path, "language = 3\nprofile_order = \"x\"\n").unwrap();
        assert_eq!(load_settings(&path), GuiSettings::default());
    }

    #[test]
    fn reads_the_python_guis_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.toml");
        std::fs::write(
            &path,
            "language = \"auto\"\nprofile_order = [\"Diablo4\"]\n",
        )
        .unwrap();
        let expected = GuiSettings {
            language: "auto".into(),
            profile_order: strings(&["Diablo4"]),
        };
        assert_eq!(load_settings(&path), expected);
    }

    #[test]
    fn ordered_puts_unknown_names_last_in_their_order() {
        let got = ordered(
            &strings(&["A", "B", "C", "D"]),
            &strings(&["C", "A", "gone"]),
        );
        assert_eq!(got, strings(&["C", "A", "B", "D"]));
    }
}
