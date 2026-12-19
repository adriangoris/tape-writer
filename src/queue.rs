//! Write and restore queues with the de-duplication rules of SPEC §7:
//! adding an item already queued (or inside a queued folder) is ignored;
//! adding a parent removes queued children.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteItem {
    pub path: PathBuf,
    pub is_dir: bool,
    /// (bytes, files) once counted.
    pub size: Option<(u64, u64)>,
}

/// A restore source: a member of session `file`. `path` "" means the
/// whole session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreItem {
    pub file: u32,
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    Yes { replaced: usize },
    AlreadyQueued,
}

pub fn add_write(queue: &mut Vec<WriteItem>, path: PathBuf, is_dir: bool) -> Added {
    if queue.iter().any(|q| path.starts_with(&q.path)) {
        return Added::AlreadyQueued;
    }
    let before = queue.len();
    queue.retain(|q| !q.path.starts_with(&path));
    let replaced = before - queue.len();
    queue.push(WriteItem {
        path,
        is_dir,
        size: None,
    });
    Added::Yes { replaced }
}

/// "a/b" is inside "a" (and "" is the whole session).
fn member_within(path: &str, parent: &str) -> bool {
    parent.is_empty()
        || path == parent
        || (path.starts_with(parent) && path.as_bytes().get(parent.len()) == Some(&b'/'))
}

pub fn add_restore(queue: &mut Vec<RestoreItem>, item: RestoreItem) -> Added {
    if queue
        .iter()
        .any(|q| q.file == item.file && member_within(&item.path, &q.path))
    {
        return Added::AlreadyQueued;
    }
    let before = queue.len();
    queue.retain(|q| !(q.file == item.file && member_within(&q.path, &item.path)));
    let replaced = before - queue.len();
    queue.push(item);
    Added::Yes { replaced }
}

/// How a browser row relates to the write queue, for its tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    None,
    Queued,
    /// A queued folder contains this item.
    InsideQueued,
    /// This folder contains N queued items.
    Contains(usize),
}

pub fn write_tag(queue: &[WriteItem], path: &Path) -> Tag {
    if queue.iter().any(|q| q.path == path) {
        Tag::Queued
    } else if queue.iter().any(|q| path.starts_with(&q.path)) {
        Tag::InsideQueued
    } else {
        match queue.iter().filter(|q| q.path.starts_with(path)).count() {
            0 => Tag::None,
            n => Tag::Contains(n),
        }
    }
}

pub fn restore_tag(queue: &[RestoreItem], file: u32, path: &str) -> Tag {
    let same = || queue.iter().filter(|q| q.file == file);
    if same().any(|q| q.path == path) {
        Tag::Queued
    } else if same().any(|q| member_within(path, &q.path)) {
        Tag::InsideQueued
    } else {
        match same().filter(|q| member_within(&q.path, path)).count() {
            0 => Tag::None,
            n => Tag::Contains(n),
        }
    }
}

/// Total (bytes, files) of everything counted so far, and whether all
/// items have been counted.
pub fn write_totals(queue: &[WriteItem]) -> (u64, u64, bool) {
    queue.iter().fold((0, 0, true), |(b, f, all), q| match q.size {
        Some((qb, qf)) => (b + qb, f + qf, all),
        None => (b, f, false),
    })
}

/// Walk a file or folder without following symlinks, as tar does.
pub fn measure(path: &Path) -> (u64, u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if !meta.is_dir() {
        return (meta.len(), 1);
    }
    let mut total = (0, 0);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else {
                total.0 += m.len();
                total.1 += 1;
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(q: &[WriteItem]) -> Vec<&str> {
        q.iter().map(|i| i.path.to_str().unwrap()).collect()
    }

    #[test]
    fn write_queue_dedup() {
        let mut q = Vec::new();
        assert_eq!(add_write(&mut q, "/a/b/c.mov".into(), false), Added::Yes { replaced: 0 });
        assert_eq!(add_write(&mut q, "/a/x".into(), true), Added::Yes { replaced: 0 });
        assert_eq!(add_write(&mut q, "/a/x".into(), true), Added::AlreadyQueued);
        assert_eq!(add_write(&mut q, "/a/x/inner".into(), true), Added::AlreadyQueued);
        // "/a/bb" is not inside "/a/b".
        assert_eq!(add_write(&mut q, "/a/bb".into(), true), Added::Yes { replaced: 0 });
        assert_eq!(add_write(&mut q, "/a/b".into(), true), Added::Yes { replaced: 1 });
        assert_eq!(paths(&q), ["/a/x", "/a/bb", "/a/b"]);
        assert_eq!(write_tag(&q, Path::new("/a/b")), Tag::Queued);
        assert_eq!(write_tag(&q, Path::new("/a/b/c.mov")), Tag::InsideQueued);
        assert_eq!(write_tag(&q, Path::new("/a")), Tag::Contains(3));
        assert_eq!(write_tag(&q, Path::new("/z")), Tag::None);
    }

    fn item(file: u32, path: &str) -> RestoreItem {
        RestoreItem {
            file,
            path: path.into(),
            name: path.into(),
            is_dir: true,
            bytes: 1,
            files: 1,
        }
    }

    #[test]
    fn restore_queue_dedup() {
        let mut q = Vec::new();
        assert_eq!(add_restore(&mut q, item(1, "P/raw/a.mov")), Added::Yes { replaced: 0 });
        assert_eq!(add_restore(&mut q, item(2, "P")), Added::Yes { replaced: 0 });
        // Same path in another session is a different item.
        assert_eq!(add_restore(&mut q, item(1, "P/raw")), Added::Yes { replaced: 1 });
        assert_eq!(add_restore(&mut q, item(1, "P/raw/b.mov")), Added::AlreadyQueued);
        assert_eq!(restore_tag(&q, 1, "P"), Tag::Contains(1));
        assert_eq!(restore_tag(&q, 2, "P/x"), Tag::InsideQueued);
        // The whole session replaces everything queued from it.
        assert_eq!(add_restore(&mut q, item(1, "")), Added::Yes { replaced: 1 });
        assert_eq!(q.len(), 2);
    }

    #[test]
    fn measures_files_and_folders() {
        let root = std::env::temp_dir().join(format!("tw-q-{}", std::process::id()));
        std::fs::create_dir_all(root.join("d/e")).unwrap();
        std::fs::write(root.join("d/one"), "12345").unwrap();
        std::fs::write(root.join("d/e/two"), "123").unwrap();
        assert_eq!(measure(&root.join("d")), (8, 2));
        assert_eq!(measure(&root.join("d/one")), (5, 1));
        let _ = std::fs::remove_dir_all(root);
    }
}
