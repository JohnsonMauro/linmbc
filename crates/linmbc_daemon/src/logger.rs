//! The daemon log: a rotating file, stderr (the journal under systemd) and the
//! `Log` D-Bus signal the GUI shows. Same line format as the Python daemon.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::bus::Signals;

pub const LOG_BYTES: u64 = 1_000_000;
pub const LOG_BACKUPS: u32 = 3;

#[derive(Debug)]
pub struct Logger {
    path: PathBuf,
    file: Option<File>,
    signals: Option<Signals>,
}

impl Logger {
    pub fn new(path: &Path) -> Self {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self {
            path: path.to_owned(),
            file: open(path),
            signals: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// From here on every line is also sent as the `Log` signal.
    pub fn attach(&mut self, signals: Signals) {
        self.signals = Some(signals);
    }

    pub fn line(&mut self, message: &str) {
        let now = jiff::ZonedDateTime::now();
        let full = format!("{} {message}", now.strftime("%Y-%m-%d %H:%M:%S"));
        self.write_file(&full);
        eprintln!("{full}");
        if let Some(signals) = &self.signals {
            signals.log(&format!("{} {message}", now.strftime("%H:%M:%S")));
        }
    }

    fn write_file(&mut self, line: &str) {
        let size = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
        if size > 0 && size + line.len() as u64 + 1 > LOG_BYTES {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            // logging must never take the daemon down
            let _ = writeln!(file, "{line}");
        }
    }

    /// daemon.log -> daemon.log.1 -> ... -> daemon.log.N (dropped), like Python's
    /// `RotatingFileHandler`.
    fn rotate(&mut self) {
        self.file = None;
        let numbered = |n: u32| {
            let mut name = self.path.file_name().unwrap_or_default().to_owned();
            name.push(format!(".{n}"));
            self.path.with_file_name(name)
        };
        let _ = std::fs::remove_file(numbered(LOG_BACKUPS));
        for n in (1..LOG_BACKUPS).rev() {
            let _ = std::fs::rename(numbered(n), numbered(n + 1));
        }
        let _ = std::fs::rename(&self.path, numbered(1));
        self.file = open(&self.path);
    }
}

fn open(path: &Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_appended_with_a_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/daemon.log");
        let mut logger = Logger::new(&path);
        logger.line("remapping enabled");
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text.lines().next().unwrap();
        // "2026-12-01 20:19:46 remapping enabled"
        assert_eq!(line.len(), "2026-12-01 20:19:46 remapping enabled".len());
        assert!(line.ends_with(" remapping enabled"));
    }

    #[test]
    fn a_full_file_rotates_and_old_backups_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.log");
        let mut logger = Logger::new(&path);
        let long = "x".repeat(400_000);
        for _ in 0..12 {
            logger.line(&long);
        }
        assert!(std::fs::metadata(&path).unwrap().len() <= LOG_BYTES);
        assert!(dir.path().join("daemon.log.3").exists());
        assert!(!dir.path().join("daemon.log.4").exists());
    }
}
