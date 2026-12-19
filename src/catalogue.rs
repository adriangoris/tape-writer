//! The catalogue (SPEC §4.2): what was written to each tape, so a tape can
//! be browsed and restores planned without reading it.
//!
//! `~/.local/share/tape-writer/<medium-serial>/meta.json` lists the tape's
//! sessions (one tape file each); `file-N.txt` is tar's `-vv` index of
//! session N.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config;
use crate::settings::Encryption;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TapeMeta {
    pub serial: String,
    pub barcode: Option<String>,
    pub media: Option<String>,
    pub sessions: Vec<Session>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Tape file number, from 1 (`mt asf file-1` positions at its start).
    pub file: u32,
    pub name: String,
    /// Full source paths of the items written.
    pub sources: Vec<String>,
    pub bytes: u64,
    pub files: u64,
    /// "2026-12-19 09:12"
    pub written: String,
    /// False if the write was cancelled or failed part-way (SPEC §7).
    pub complete: bool,
    pub encryption: Option<Encryption>,
    pub block_size_kib: u32,
    /// Listed by reading the tape rather than recorded while writing.
    pub scanned: bool,
}

pub fn tape_dir(serial: &str) -> PathBuf {
    config::data_dir().join(safe_name(serial))
}

pub fn index_path(serial: &str, file: u32) -> PathBuf {
    tape_dir(serial).join(format!("file-{file}.txt"))
}

/// Serials come from the tape; keep them to a safe file name.
fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect()
}

impl TapeMeta {
    pub fn load(serial: &str) -> Self {
        let path = tape_dir(serial).join("meta.json");
        let mut meta: TapeMeta = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        meta.serial = serial.to_string();
        meta.sessions.sort_by_key(|s| s.file);
        meta
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = tape_dir(&self.serial);
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        // Write then rename, so a crash never leaves half a catalogue.
        let tmp = dir.join("meta.json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, dir.join("meta.json"))
    }

    /// Add or replace the session with the same file number.
    pub fn record(&mut self, session: Session) {
        self.sessions.retain(|s| s.file != session.file);
        self.sessions.push(session);
        self.sessions.sort_by_key(|s| s.file);
    }

    pub fn session(&self, file: u32) -> Option<&Session> {
        self.sessions.iter().find(|s| s.file == file)
    }

    pub fn used_bytes(&self) -> u64 {
        self.sessions.iter().map(|s| s.bytes).sum()
    }

    /// Highest file number recorded.
    pub fn last_file(&self) -> u32 {
        self.sessions.iter().map(|s| s.file).max().unwrap_or(0)
    }

    /// After an erase: forget the sessions. Index files are kept, renamed,
    /// in case the erase was a mistake made before anything was written.
    pub fn erase(&mut self, stamp: &str) {
        for s in self.sessions.drain(..) {
            let from = index_path(&self.serial, s.file);
            let to = tape_dir(&self.serial).join(format!("erased-{stamp}-file-{}.txt", s.file));
            let _ = std::fs::rename(from, to);
        }
    }
}

/// Barcodes of every tape in the catalogue (duplicates, Next Free).
pub fn all_barcodes() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(config::data_dir()) else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("meta.json")).ok())
        .filter_map(|s| serde_json::from_str::<TapeMeta>(&s).ok())
        .filter_map(|m| m.barcode)
        .collect()
}

/// One line of a `tar -vv` listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Member name as stored, unescaped, without a trailing `/`.
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    /// "2026-12-19 08:58"
    pub modified: String,
}

/// Parse `drwxr-xr-x user/group 0 2026-12-19 08:58 a b/` style lines.
pub fn parse_index_line(line: &str) -> Option<IndexEntry> {
    let mut rest = line;
    let mut fields = [""; 5];
    for f in &mut fields {
        rest = rest.trim_start_matches(' ');
        let end = rest.find(' ')?;
        *f = &rest[..end];
        rest = &rest[end..];
    }
    let [perms, _owner, size, date, time] = fields;
    let kind = perms.chars().next()?;
    if !"-dlhcbps".contains(kind) || date.len() != 10 {
        return None;
    }
    let mut name = rest.strip_prefix(' ')?;
    if kind == 'l' {
        name = name.split(" -> ").next().unwrap_or(name);
    } else if kind == 'h' || name.contains(" link to ") {
        name = name.split(" link to ").next().unwrap_or(name);
    }
    let is_dir = kind == 'd';
    let path = unescape(name.trim_end_matches('/'));
    if path.is_empty() {
        return None;
    }
    Some(IndexEntry {
        path,
        size: if is_dir { 0 } else { size.parse().unwrap_or(0) },
        is_dir,
        modified: format!("{date} {time}"),
    })
}

/// Undo tar's default `escape` quoting: `\\`, `\n`, `\t`, `\ooo`.
fn unescape(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            let c = b[i + 1];
            let oct = |k: usize| b.get(i + k).filter(|d| (b'0'..=b'7').contains(d));
            match c {
                b'\\' => out.push(b'\\'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'f' => out.push(0x0c),
                b'v' => out.push(0x0b),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b'0'..=b'7' if oct(2).is_some() && oct(3).is_some() => {
                    let v = (c - b'0') as u32 * 64
                        + (b[i + 2] - b'0') as u32 * 8
                        + (b[i + 3] - b'0') as u32;
                    out.push(v as u8);
                    i += 4;
                    continue;
                }
                _ => {
                    out.push(b'\\');
                    out.push(c);
                }
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A folder or file in a session, for the Read browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    /// Member path in the archive ("Projects/raw/a.mov").
    pub path: String,
    pub is_dir: bool,
    /// For folders: everything inside.
    pub bytes: u64,
    pub files: u64,
    pub modified: String,
}

/// A session's index as a tree.
#[derive(Debug, Default)]
pub struct SessionIndex {
    nodes: HashMap<String, Node>,
    children: HashMap<String, Vec<String>>,
}

impl SessionIndex {
    pub fn load(serial: &str, file: u32) -> Option<Self> {
        let text = std::fs::read_to_string(index_path(serial, file)).ok()?;
        Some(Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        let mut idx = SessionIndex::default();
        for entry in text.lines().filter_map(parse_index_line) {
            idx.insert(entry);
        }
        for list in idx.children.values_mut() {
            list.sort();
            list.dedup();
        }
        idx
    }

    fn insert(&mut self, e: IndexEntry) {
        // Make sure every ancestor exists (an item may be a bare file).
        let mut parent = String::new();
        for (i, part) in e.path.split('/').enumerate() {
            let path = if i == 0 {
                part.to_string()
            } else {
                format!("{parent}/{part}")
            };
            let is_last = path.len() == e.path.len();
            let node = self.nodes.entry(path.clone()).or_insert_with(|| Node {
                name: part.to_string(),
                path: path.clone(),
                is_dir: !is_last || e.is_dir,
                bytes: 0,
                files: 0,
                modified: String::new(),
            });
            if is_last {
                node.is_dir = e.is_dir;
                node.modified = e.modified.clone();
                if !e.is_dir {
                    node.bytes = e.size;
                    node.files = 1;
                }
            } else if !e.is_dir {
                node.bytes += e.size;
                node.files += 1;
            }
            self.children.entry(parent.clone()).or_default().push(path.clone());
            parent = path;
        }
    }

    /// Folders first, then files, by name. `dir` "" is the session root.
    pub fn list(&self, dir: &str) -> Vec<Node> {
        let mut out: Vec<Node> = self
            .children
            .get(dir)
            .into_iter()
            .flatten()
            .filter_map(|p| self.nodes.get(p).cloned())
            .collect();
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        out
    }

    pub fn totals(&self) -> (u64, u64) {
        self.list("")
            .iter()
            .fold((0, 0), |(b, f), n| (b + n.bytes, f + n.files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real `tar cvvf … --index-file` output (GNU tar 1.35).
    const INDEX: &str = "drwxrwxr-x ubuntu/ubuntu     0 2026-12-19 08:58 a b/
-rw-rw-r-- ubuntu/ubuntu     3 2026-12-19 08:58 a b/f 1.txt
-rw-rw-r-- ubuntu/ubuntu     1 2026-12-19 08:58 we\\\\ird
drwxr-xr-x ubuntu/ubuntu     0 2026-12-01 10:00 a b/sub/
-rw-r--r-- ubuntu/ubuntu 1048576 2026-12-01 10:00 a b/sub/big.bin
lrwxrwxrwx ubuntu/ubuntu     0 2026-12-01 10:00 a b/link -> f 1.txt
";

    #[test]
    fn parses_index_lines() {
        let e = parse_index_line("-rw-rw-r-- ubuntu/ubuntu     3 2026-12-19 08:58 a b/f 1.txt")
            .unwrap();
        assert_eq!(e.path, "a b/f 1.txt");
        assert_eq!(e.size, 3);
        assert!(!e.is_dir);
        assert_eq!(e.modified, "2026-12-19 08:58");
        let d = parse_index_line("drwxrwxr-x ubuntu/ubuntu     0 2026-12-19 08:58 a b/").unwrap();
        assert!(d.is_dir && d.path == "a b");
        assert_eq!(
            parse_index_line("-rw-rw-r-- u/g 1 2026-12-19 08:58 we\\\\ird").unwrap().path,
            "we\\ird"
        );
        assert_eq!(unescape("caf\\303\\251"), "café");
        assert!(parse_index_line("tar: Removing leading `/'").is_none());
    }

    #[test]
    fn builds_tree_with_folder_totals() {
        let idx = SessionIndex::parse(INDEX);
        let root = idx.list("");
        assert_eq!(
            root.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["a b", "we\\ird"]
        );
        assert_eq!((root[0].bytes, root[0].files), (3 + 1_048_576 + 0, 3));
        let inside = idx.list("a b");
        assert_eq!(
            inside.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["sub", "f 1.txt", "link"]
        );
        assert_eq!(idx.totals(), (1_048_580, 4));
    }

    #[test]
    fn implicit_parent_folders() {
        let idx = SessionIndex::parse("-rw-r--r-- u/g 10 2026-01-01 00:00 x/y/z.txt\n");
        let x = &idx.list("")[0];
        assert!(x.is_dir && x.name == "x");
        assert_eq!(idx.list("x")[0].bytes, 10);
    }

    #[test]
    fn records_replace_by_file_number() {
        let mut m = TapeMeta::default();
        m.record(Session { file: 2, bytes: 5, ..Default::default() });
        m.record(Session { file: 1, bytes: 7, ..Default::default() });
        m.record(Session { file: 2, bytes: 9, ..Default::default() });
        assert_eq!(m.sessions.iter().map(|s| s.file).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(m.used_bytes(), 16);
        assert_eq!(m.last_file(), 2);
    }
}
