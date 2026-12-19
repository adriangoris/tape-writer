//! Local folders for the Write browser: listing and the places sidebar.

use std::path::{Path, PathBuf};

use relm4::gtk::{gio, glib};
use relm4::gtk::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Files only; folders are measured when queued.
    pub size: Option<u64>,
    pub modified: Option<i64>,
}

/// Most rows a folder listing shows; the rest are summarised.
pub const MAX_ROWS: usize = 3000;

/// List a folder: folders first, then files, by name; hidden files skipped.
/// Runs off the main thread (network mounts can be slow).
pub fn list_dir(dir: &Path) -> Result<(Vec<FsEntry>, usize), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        // A symlink to a folder is followed for browsing, but tar stores
        // the link itself, so queue it as a file.
        let is_dir = meta.is_dir();
        out.push(FsEntry {
            name,
            path: e.path(),
            is_dir,
            size: (!is_dir).then(|| meta.len()),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let total = out.len();
    out.truncate(MAX_ROWS);
    Ok((out, total))
}

/// "4 Dec 2026"
pub fn date_text(secs: i64) -> String {
    glib::DateTime::from_unix_local(secs)
        .and_then(|d| d.format("%-d %b %Y"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// "2026-12-19 08:58" (from a tar index) → "19 Dec 2026"
pub fn index_date_text(s: &str) -> String {
    let mut it = s.split(|c| c == '-' || c == ' ');
    let (Some(y), Some(m), Some(d)) = (it.next(), it.next(), it.next()) else {
        return s.to_string();
    };
    let (Ok(y), Ok(m), Ok(d)) = (y.parse(), m.parse(), d.parse()) else {
        return s.to_string();
    };
    glib::DateTime::from_local(y, m, d, 0, 0, 0.0)
        .and_then(|t| t.format("%-d %b %Y"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| s.to_string())
}

#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
    /// Starts a new group (separator above).
    pub group: bool,
}

/// Home and its standard folders, then mounted drives, then the root.
pub fn places() -> Vec<Place> {
    let mut out = vec![Place {
        name: "Home".into(),
        icon: "user-home-symbolic",
        path: glib::home_dir(),
        group: false,
    }];
    let special = [
        (glib::UserDirectory::Documents, "folder-documents-symbolic"),
        (glib::UserDirectory::Downloads, "folder-download-symbolic"),
        (glib::UserDirectory::Pictures, "folder-pictures-symbolic"),
        (glib::UserDirectory::Videos, "folder-videos-symbolic"),
        (glib::UserDirectory::Music, "folder-music-symbolic"),
    ];
    for (dir, icon) in special {
        if let Some(path) = glib::user_special_dir(dir).filter(|p| p.is_dir()) {
            out.push(Place {
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                icon,
                path,
                group: false,
            });
        }
    }

    // Mounted drives and network shares.
    let mut mounts: Vec<Place> = Vec::new();
    for m in gio::VolumeMonitor::get().mounts() {
        if let Some(path) = m.root().path() {
            mounts.push(Place {
                name: m.name().to_string(),
                icon: "drive-harddisk-symbolic",
                path,
                group: false,
            });
        }
    }
    // Plain /mnt/* and /media/$USER/* folders that GIO doesn't list.
    let user = glib::user_name().to_string_lossy().into_owned();
    for base in [PathBuf::from("/mnt"), PathBuf::from("/media").join(&user)] {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() && !mounts.iter().any(|m| m.path == path) {
                mounts.push(Place {
                    name: e.file_name().to_string_lossy().into_owned(),
                    icon: "drive-harddisk-symbolic",
                    path,
                    group: false,
                });
            }
        }
    }
    mounts.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(first) = mounts.first_mut() {
        first.group = true;
    }
    out.extend(mounts);
    out.push(Place {
        name: "Computer".into(),
        icon: "drive-harddisk-system-symbolic",
        path: "/".into(),
        group: true,
    });
    out
}
