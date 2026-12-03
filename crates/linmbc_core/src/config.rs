//! Daemon state that survives restarts: on/off, the profile used outside games and
//! the profile locked by hand (tray, shortcut, window).

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::tomlw::{toml_str, write_atomic};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Config {
    pub enabled: bool,
    /// Used when no game profile matches; `None` = buttons unchanged ("" in the file).
    pub default_profile: Option<String>,
    /// Used whatever window has the focus; `None` = automatic (by window).
    pub locked_profile: Option<String>,
}

/// A profile name as the file and D-Bus carry it: "" means none.
pub fn profile_name(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// `$HOME` (empty if unset).
pub fn home_dir() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

fn xdg(var: &str, fallback: &[&str]) -> PathBuf {
    match std::env::var_os(var) {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => fallback
            .iter()
            .fold(home_dir(), |path, part| path.join(part)),
    }
}

/// `$XDG_CONFIG_HOME/linmbc`.
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", &[".config"]).join("linmbc")
}

/// `$XDG_STATE_HOME/linmbc` (the log lives there).
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", &[".local", "state"]).join("linmbc")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// Any unreadable or ill-typed file yields the defaults (disabled = mouse untouched).
pub fn load_config(path: &Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::default();
    };
    let Ok(data) = text.parse::<Table>() else {
        return Config::default();
    };
    let enabled = match data.get("enabled") {
        None => false,
        Some(Value::Boolean(on)) => *on,
        Some(_) => return Config::default(),
    };
    let default_profile = match data.get("default_profile") {
        None => None,
        Some(Value::String(name)) => profile_name(name).map(str::to_owned),
        Some(_) => return Config::default(),
    };
    let locked_profile = match data.get("locked_profile") {
        None => None,
        Some(Value::String(name)) => profile_name(name).map(str::to_owned),
        Some(_) => return Config::default(),
    };
    Config {
        enabled,
        default_profile,
        locked_profile,
    }
}

pub fn save_config(config: &Config, path: &Path) -> io::Result<()> {
    let mut text = format!(
        "enabled = {}\ndefault_profile = {}\n",
        config.enabled,
        toml_str(config.default_profile.as_deref().unwrap_or_default())
    );
    if let Some(locked) = &config.locked_profile {
        let _ = writeln!(text, "locked_profile = {}", toml_str(locked));
    }
    write_atomic(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load_config(&dir.path().join("none.toml")),
            Config::default()
        );
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let config = Config {
            enabled: true,
            default_profile: Some("A \"q\"".into()),
            locked_profile: Some("Last Epoch".into()),
        };
        save_config(&config, &path).unwrap();
        assert_eq!(load_config(&path), config);
    }

    #[test]
    fn written_like_the_python_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let config = Config {
            enabled: false,
            default_profile: Some("Default".into()),
            ..Config::default()
        };
        save_config(&config, &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "enabled = false\ndefault_profile = \"Default\"\n");
    }

    #[test]
    fn an_empty_name_means_no_profile_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            &dir,
            "enabled = true\ndefault_profile = \"\"\nlocked_profile = \"\"\n",
        );
        let config = load_config(&path);
        assert_eq!(
            (config.default_profile, config.locked_profile),
            (None, None)
        );
        save_config(&Config::default(), &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "enabled = false\ndefault_profile = \"\"\n");
    }

    #[test]
    fn corrupt_file_falls_back_to_disabled_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_config(&write(&dir, "enabled = ")), Config::default());
    }

    #[test]
    fn wrong_types_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir, "enabled = \"yes\"\ndefault_profile = 3\n");
        assert_eq!(load_config(&path), Config::default());
    }

    #[test]
    fn keys_from_older_versions_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let text = "enabled = true\ndevices = [\"x\"]\nactive_profile = \"Last Epoch\"\n";
        let expected = Config {
            enabled: true,
            ..Config::default()
        };
        assert_eq!(load_config(&write(&dir, text)), expected);
    }
}
