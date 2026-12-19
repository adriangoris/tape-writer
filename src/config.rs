//! App-wide constants and environment overrides.

use std::path::PathBuf;

/// Reverse-DNS application id. Change it to a domain you control before
/// publishing; it must match the .desktop file name and resource prefix.
pub const APP_ID: &str = "io.github.agoris.TapeWriter";
pub const RESOURCE_PREFIX: &str = "/io/github/agoris/TapeWriter";

/// Non-rewinding tape device (SPEC §2). Override with `TAPE_WRITER_DEVICE`.
pub fn tape_device() -> String {
    std::env::var("TAPE_WRITER_DEVICE").unwrap_or_else(|_| "/dev/nst0".into())
}

/// How jobs are started (SPEC §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerMode {
    /// `systemd-run --user`: jobs survive closing the app. Falls back to
    /// `Direct` if no user systemd instance is reachable.
    Systemd,
    /// Plain child process of the app. For development machines and
    /// containers without a systemd user session.
    Direct,
}

/// `TAPE_WRITER_RUNNER=direct` forces direct mode; anything else means systemd.
pub fn runner_mode() -> RunnerMode {
    match std::env::var("TAPE_WRITER_RUNNER").as_deref() {
        Ok("direct") => RunnerMode::Direct,
        _ => RunnerMode::Systemd,
    }
}

/// `~/.local/share/tape-writer` (SPEC §4.2).
pub fn data_dir() -> PathBuf {
    relm4::gtk::glib::user_data_dir().join("tape-writer")
}

/// Where each job's combined output is saved (SPEC §4.2).
pub fn jobs_dir() -> PathBuf {
    data_dir().join("jobs")
}
