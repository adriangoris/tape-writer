//! Write/restore settings (SPEC §5.7), saved to
//! `~/.config/tape-writer/settings.json` (SPEC §4.2).
//!
//! Passphrases are never saved.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Block sizes offered, in KiB (SPEC §6.1).
pub const BLOCK_SIZES_KIB: [u32; 4] = [64, 256, 512, 1024];
/// Buffer sizes offered, in GiB; 0 = Off.
pub const BUFFER_SIZES_GIB: [u32; 7] = [0, 1, 2, 4, 8, 16, 32];
/// "Start writing when buffer is N% full" choices.
pub const START_PCTS: [u8; 5] = [50, 60, 70, 80, 90];
/// "Refill below" choices; 0 = Off.
pub const REFILL_PCTS: [u8; 5] = [0, 10, 20, 30, 50];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    /// LTO hardware encryption with `stenc` (needs a 256-bit key file).
    Drive,
    /// Encrypt the tar stream on the host.
    Tar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cipher {
    Age,
    Gpg,
    OpenSsl,
}

impl Cipher {
    pub const ALL: [Cipher; 3] = [Cipher::Age, Cipher::Gpg, Cipher::OpenSsl];

    pub fn label(self) -> &'static str {
        match self {
            Cipher::Age => "age (key file)",
            Cipher::Gpg => "GPG · AES-256",
            Cipher::OpenSsl => "OpenSSL · AES-256-CBC",
        }
    }

    /// age can't take a passphrase without a terminal; it needs a key file.
    pub fn needs_key_file(self) -> bool {
        matches!(self, Cipher::Age)
    }
}

/// How a session was encrypted, recorded in the catalogue so restores
/// know how to decrypt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encryption {
    Drive,
    Tar(Cipher),
}

impl Encryption {
    pub fn label(self) -> &'static str {
        match self {
            Encryption::Drive => "Drive (LTO hardware)",
            Encryption::Tar(Cipher::Age) => "tar + age",
            Encryption::Tar(Cipher::Gpg) => "tar + GPG",
            Encryption::Tar(Cipher::OpenSsl) => "tar + OpenSSL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub block_size_kib: u32,
    pub verify: bool,
    pub encrypt: bool,
    pub method: Method,
    pub cipher: Cipher,
    /// age identity, GPG/OpenSSL passphrase file, or drive key file.
    pub key_file: Option<PathBuf>,
    pub buffer_gib: u32,
    pub start_pct: u8,
    pub refill_pct: u8,
    pub lock_buffer: bool,
    /// Read buffer for restores; 0 = Off.
    pub restore_buffer_gib: u32,
    pub restore_to: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // The original command (SPEC §12): 1 MiB blocks, 16 GiB buffer, 80 %.
            block_size_kib: 1024,
            verify: false,
            encrypt: false,
            method: Method::Tar,
            cipher: Cipher::Gpg,
            key_file: None,
            buffer_gib: 16,
            start_pct: 80,
            refill_pct: 0,
            lock_buffer: false,
            restore_buffer_gib: 0,
            restore_to: relm4::gtk::glib::home_dir().join("Restore"),
        }
    }
}

impl Settings {
    /// What this write would be encrypted with, if anything.
    pub fn encryption(&self) -> Option<Encryption> {
        self.encrypt.then_some(match self.method {
            Method::Drive => Encryption::Drive,
            Method::Tar => Encryption::Tar(self.cipher),
        })
    }

    /// tar's `-b` (512-byte blocks per record).
    pub fn tar_blocking(&self) -> u32 {
        self.block_size_kib * 2
    }

    /// For mbuffer `-s` and dd `bs`: "1M", "256k".
    pub fn block_arg(&self) -> String {
        if self.block_size_kib % 1024 == 0 {
            format!("{}M", self.block_size_kib / 1024)
        } else {
            format!("{}k", self.block_size_kib)
        }
    }

    fn path() -> PathBuf {
        relm4::gtk::glib::user_config_dir()
            .join("tape-writer")
            .join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

pub fn block_label(kib: u32) -> String {
    if kib % 1024 == 0 {
        format!("{} MiB", kib / 1024)
    } else {
        format!("{kib} KiB")
    }
}

pub fn buffer_label(gib: u32) -> String {
    if gib == 0 {
        "Off".into()
    } else {
        format!("{gib} GiB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_arguments() {
        let mut s = Settings::default();
        assert_eq!((s.tar_blocking(), s.block_arg()), (2048, "1M".into()));
        s.block_size_kib = 256;
        assert_eq!((s.tar_blocking(), s.block_arg()), (512, "256k".into()));
    }

    #[test]
    fn old_settings_files_still_load() {
        let s: Settings = serde_json::from_str(r#"{"verify": true}"#).unwrap();
        assert!(s.verify);
        assert_eq!(s.buffer_gib, 16);
    }
}
