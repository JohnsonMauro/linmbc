//! Starting with the graphical session: whether the daemon's systemd user unit is
//! enabled. The window and the tray both read and change it through
//! `systemctl --user`, so either shows what the other set.
//!
//! Enabling or disabling never starts or stops the daemon now: it only decides
//! the next login.

use std::process::Command;

/// The daemon's systemd user unit (packaging/systemd/linmbc.service).
pub const UNIT: &str = "linmbc.service";

/// `systemctl --user is-enabled` output -> on/off; `None` when the answer is
/// neither (no unit in a source checkout, masked, static...), so there is
/// nothing to offer.
pub fn parse_is_enabled(output: &str) -> Option<bool> {
    match output.trim() {
        "enabled" | "enabled-runtime" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

/// Whether the daemon starts at login; `None` when that cannot be told or changed.
pub fn is_enabled() -> Option<bool> {
    // a disabled unit exits non-zero: read the answer, not the status
    let output = Command::new("systemctl")
        .args(["--user", "is-enabled", UNIT])
        .output()
        .ok()?;
    parse_is_enabled(&String::from_utf8_lossy(&output.stdout))
}

/// Start the daemon at the next logins, or stop doing so; `Err` holds
/// systemctl's own message.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let verb = if enabled { "enable" } else { "disable" };
    let output = Command::new("systemctl")
        .args(["--user", verb, UNIT])
        .output()
        .map_err(|error| format!("systemctl --user {verb} {UNIT}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(format!("systemctl --user {verb} {UNIT}: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_enabled_answers_map_to_on_off_or_nothing() {
        assert_eq!(parse_is_enabled("enabled\n"), Some(true));
        assert_eq!(parse_is_enabled("enabled-runtime"), Some(true));
        assert_eq!(parse_is_enabled("disabled\n"), Some(false));
        for other in ["not-found", "masked", "static", "linked", ""] {
            assert_eq!(parse_is_enabled(other), None, "{other}");
        }
    }
}
