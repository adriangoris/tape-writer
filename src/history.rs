//! Finished jobs (SPEC §4.2, §8): one entry per job, saved to
//! `~/.local/share/tape-writer/history.json`. Each entry points at the job's
//! log in `jobs/`, which keeps its full console output.
//!
//! Plain Rust apart from date formatting, so it can be unit-tested.

use relm4::gtk::glib;
use serde::{Deserialize, Serialize};

use crate::config;
use crate::drive::DriveCommand;
use crate::jobs::output::{LineSplitter, Segment, exit_marker, format_bytes, format_duration};
use crate::jobs::{Job, JobKind, Outcome};
use crate::pipeline::{phase_marker, tape_file_marker};

/// Oldest entries are dropped past this many.
const MAX_ENTRIES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Write,
    /// Restores and scans: jobs that read from tape.
    Read,
    /// Everything else: drive commands, erase, barcode, health.
    Drive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub category: Category,
    pub status: Status,
    /// Unix seconds.
    pub started: i64,
    pub finished: i64,
    /// Barcode or serial of the tape the job worked on.
    #[serde(default)]
    pub tape: Option<String>,
    /// Bytes moved, for writes and restores that finished.
    #[serde(default)]
    pub bytes: Option<u64>,
    /// One line: what happened, or why it failed.
    pub result: String,
    /// Log file name in `config::jobs_dir()`.
    pub log: String,
}

impl Entry {
    /// An entry for a finished job, or `None` for the jobs the app runs on
    /// its own to keep its view of the drive current.
    pub fn from_job(
        job: &Job,
        outcome: &Outcome,
        lines: &[String],
        tape: Option<String>,
        started: i64,
        finished: i64,
    ) -> Option<Self> {
        let category = match &job.kind {
            JobKind::Drive(DriveCommand::Status) | JobKind::TapeInfo => return None,
            JobKind::Write(_) => Category::Write,
            JobKind::Restore { .. } | JobKind::Scan { .. } => Category::Read,
            _ => Category::Drive,
        };
        let status = match outcome {
            Outcome::Exited(0) => Status::Done,
            Outcome::Cancelled => Status::Cancelled,
            _ => Status::Failed,
        };
        let tape = tape.or_else(|| match &job.kind {
            JobKind::Write(w) => Some(w.serial.clone()),
            JobKind::Scan { serial, .. }
            | JobKind::Erase { serial }
            | JobKind::Barcode { serial, .. } => Some(serial.clone()),
            _ => None,
        });
        let bytes = match &job.kind {
            JobKind::Write(w) if status == Status::Done => Some(w.bytes),
            JobKind::Restore { .. } if status == Status::Done => job.total_bytes,
            _ => None,
        };
        Some(Entry {
            id: job.id,
            title: job.title.clone(),
            category,
            status,
            started,
            finished: finished.max(started),
            tape,
            bytes,
            result: result_text(job, outcome, lines),
            log: format!("{}.log", job.unit_name()),
        })
    }

    pub fn ok(&self) -> bool {
        self.status == Status::Done
    }

    pub fn size_text(&self) -> String {
        self.bytes.map_or_else(|| "—".into(), format_bytes)
    }

    pub fn took_text(&self) -> String {
        format_duration((self.finished - self.started).max(0) as u64)
    }

    pub fn tape_text(&self) -> &str {
        self.tape.as_deref().unwrap_or("—")
    }

    pub fn log_path(&self) -> std::path::PathBuf {
        config::jobs_dir().join(&self.log)
    }

    pub fn matches(&self, filter: Filter, query: &str) -> bool {
        let shown = match filter {
            Filter::All => true,
            Filter::Writes => self.category == Category::Write,
            Filter::Reads => self.category == Category::Read,
            Filter::Drive => self.category == Category::Drive,
            Filter::Problems => !self.ok(),
        };
        let query = query.trim().to_lowercase();
        shown
            && (query.is_empty()
                || format!("{} {} {}", self.title, self.tape_text(), self.result)
                    .to_lowercase()
                    .contains(&query))
    }
}

/// The filter buttons over the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Writes,
    Reads,
    Drive,
    Problems,
}

impl Filter {
    pub const ALL: [Filter; 5] = [
        Filter::All,
        Filter::Writes,
        Filter::Reads,
        Filter::Drive,
        Filter::Problems,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Writes => "Writes",
            Filter::Reads => "Restores & Scans",
            Filter::Drive => "Drive",
            Filter::Problems => "Problems",
        }
    }
}

/// What the job did, in one line.
fn result_text(job: &Job, outcome: &Outcome, lines: &[String]) -> String {
    match outcome {
        Outcome::Cancelled => return "Cancelled".into(),
        Outcome::Failed(why) => return why.clone(),
        Outcome::Exited(0) => {}
        Outcome::Exited(_) => {
            // The error is usually the last thing the pipeline printed.
            return lines
                .iter()
                .rev()
                .map(|l| l.trim())
                .find(|l| {
                    !l.is_empty()
                        && exit_marker(l).is_none()
                        && phase_marker(l).is_none()
                        && tape_file_marker(l).is_none()
                })
                .map(str::to_string)
                .unwrap_or_else(|| outcome.describe());
        }
    }
    match &job.kind {
        JobKind::Write(w) => {
            let file = lines.iter().rev().find_map(|l| tape_file_marker(l));
            match file {
                Some(f) => format!("Wrote {} as tape file {f}", format_bytes(w.bytes)),
                None => format!("Wrote {}", format_bytes(w.bytes)),
            }
        }
        JobKind::Restore { items } => {
            format!("Restored {items} {}", if *items == 1 { "item" } else { "items" })
        }
        JobKind::Scan { file, .. } => format!("Catalogued tape file {file}"),
        JobKind::Erase { .. } => "Tape erased".into(),
        JobKind::Barcode { barcode, .. } if barcode.is_empty() => "Barcode cleared".into(),
        JobKind::Barcode { barcode, .. } => format!("Barcode set to {barcode}"),
        JobKind::Health => "Drive statistics and TapeAlert flags read".into(),
        JobKind::TapeInfo => "Cartridge memory read".into(),
        JobKind::Drive(cmd) => match cmd {
            DriveCommand::Load => "Tape loaded",
            DriveCommand::Rewind => "Rewound to beginning of tape",
            DriveCommand::Eject => "Tape ejected",
            DriveCommand::SeekToEnd => "At end of data",
            DriveCommand::Status => "Drive status read",
            DriveCommand::Compression(true) => "Hardware compression on",
            DriveCommand::Compression(false) => "Hardware compression off",
        }
        .into(),
    }
}

/// All finished jobs, newest first.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct History {
    pub entries: Vec<Entry>,
}

impl History {
    fn path() -> std::path::PathBuf {
        config::data_dir().join("history.json")
    }

    pub fn load() -> Self {
        let mut h: History = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        h.entries.sort_by(|a, b| b.finished.cmp(&a.finished));
        h
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        // Write then rename, so a crash never leaves half a file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)
    }

    pub fn add(&mut self, entry: Entry) {
        self.entries.retain(|e| e.id != entry.id);
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_ENTRIES);
    }

    pub fn problems(&self) -> usize {
        self.entries.iter().filter(|e| !e.ok()).count()
    }
}

/// "Today 14:32", "Yesterday 09:05", "11 Dec 21:21", "11 Dec 2025".
pub fn when_text(unix: i64, now: &glib::DateTime) -> String {
    let Ok(t) = glib::DateTime::from_unix_local(unix) else {
        return "—".into();
    };
    let fmt = |f: &str| t.format(f).map(|s| s.to_string()).unwrap_or_default();
    let day = |d: &glib::DateTime| (d.year(), d.day_of_year());
    if day(&t) == day(now) {
        return format!("Today {}", fmt("%H:%M"));
    }
    if let Ok(y) = now.add_days(-1)
        && day(&t) == day(&y)
    {
        return format!("Yesterday {}", fmt("%H:%M"));
    }
    if t.year() == now.year() {
        fmt("%-d %b %H:%M")
    } else {
        fmt("%-d %b %Y")
    }
}

/// Console lines from a job log: mbuffer's in-place status lines are
/// dropped, as in the live console. Keeps the last `max`; also returns how
/// many lines there were in all.
pub fn console_lines(text: &str, max: usize) -> (Vec<String>, usize) {
    let mut splitter = LineSplitter::default();
    let mut lines: Vec<String> = splitter
        .feed(text)
        .into_iter()
        .chain(splitter.finish())
        .filter_map(|seg| match seg {
            Segment::Line(l) => Some(l),
            Segment::Transient(_) => None,
        })
        .collect();
    let total = lines.len();
    if total > max {
        lines.drain(..total - max);
    }
    (lines, total)
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::WriteJob;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn write_job() -> Job {
        Job::new(
            "Write archive",
            "tar …",
            JobKind::Write(Box::new(WriteJob {
                serial: "10WT012345".into(),
                name: "archive".into(),
                sources: Vec::new(),
                bytes: 1_180_000_000_000,
                files: 10,
                encryption: None,
                block_size_kib: 1024,
            })),
        )
    }

    #[test]
    fn skips_background_reads() {
        let job = Job::drive(DriveCommand::Status, "/dev/nst0");
        assert!(Entry::from_job(&job, &Outcome::Exited(0), &[], None, 0, 1).is_none());
    }

    #[test]
    fn records_a_write() {
        let job = write_job();
        let out = lines(&["[phase Writing]", "[tape-file 2]", "[exit 0]"]);
        let e = Entry::from_job(&job, &Outcome::Exited(0), &out, Some("MDL001L6".into()), 100, 7000)
            .unwrap();
        assert_eq!(e.category, Category::Write);
        assert_eq!(e.status, Status::Done);
        assert_eq!(e.result, "Wrote 1.2 TB as tape file 2");
        assert_eq!(e.tape_text(), "MDL001L6");
        assert_eq!(e.size_text(), "1.2 TB");
        assert_eq!(e.took_text(), "1 h 55 m");
        assert!(e.log.starts_with("tape-writer-"));
    }

    #[test]
    fn failure_shows_last_error_line() {
        let job = write_job();
        let out = lines(&[
            "[phase Writing]",
            "dd: error writing '/dev/nst0': No space left on device",
            "",
            "[exit 1]",
        ]);
        let e = Entry::from_job(&job, &Outcome::Exited(1), &out, None, 0, 5).unwrap();
        assert_eq!(e.status, Status::Failed);
        assert_eq!(e.result, "dd: error writing '/dev/nst0': No space left on device");
        // Falls back to the job's own serial, and a failed write has no size.
        assert_eq!(e.tape_text(), "10WT012345");
        assert_eq!(e.size_text(), "—");
    }

    #[test]
    fn filters_and_searches() {
        let job = write_job();
        let ok = Entry::from_job(&job, &Outcome::Exited(0), &[], None, 0, 1).unwrap();
        let cancelled = Entry::from_job(&job, &Outcome::Cancelled, &[], None, 0, 1).unwrap();
        assert!(ok.matches(Filter::Writes, ""));
        assert!(!ok.matches(Filter::Drive, ""));
        assert!(!ok.matches(Filter::Problems, ""));
        assert!(cancelled.matches(Filter::Problems, ""));
        assert!(ok.matches(Filter::All, "  ARCHIVE "));
        assert!(ok.matches(Filter::All, "10wt"));
        assert!(!ok.matches(Filter::All, "pictures"));
    }

    #[test]
    fn adds_newest_first_and_round_trips() {
        let mut h = History::default();
        let job = write_job();
        h.add(Entry::from_job(&job, &Outcome::Exited(0), &[], None, 0, 1).unwrap());
        let job2 = Job::drive(DriveCommand::Rewind, "/dev/nst0");
        h.add(Entry::from_job(&job2, &Outcome::Exited(2), &[], None, 2, 3).unwrap());
        assert_eq!(h.entries[0].title, "Rewind");
        assert_eq!(h.problems(), 1);
        let json = serde_json::to_string(&h).unwrap();
        let back: History = serde_json::from_str(&json).unwrap();
        assert_eq!(back.entries, h.entries);
    }

    #[test]
    fn console_drops_status_lines_and_keeps_the_tail() {
        let log = "$ tar cf - x\nin @ 1 MiB/s\rin @ 2 MiB/s\rsummary: done\n[exit 0]\n";
        let (lines, total) = console_lines(log, 2);
        assert_eq!(total, 3);
        assert_eq!(lines, ["summary: done", "[exit 0]"]);
    }

    #[test]
    fn formats_when() {
        let now = glib::DateTime::from_local(2026, 12, 19, 15, 0, 0.0).unwrap();
        let at = |d: i32, h: i32| {
            glib::DateTime::from_local(2026, 12, d, h, 5, 0.0)
                .unwrap()
                .to_unix()
        };
        assert_eq!(when_text(at(19, 9), &now), "Today 09:05");
        assert_eq!(when_text(at(18, 21), &now), "Yesterday 21:05");
        assert_eq!(when_text(at(11, 21), &now), "11 Dec 21:05");
        let old = glib::DateTime::from_local(2025, 3, 2, 8, 0, 0.0).unwrap().to_unix();
        assert_eq!(when_text(old, &now), "2 Mar 2025");
    }
}
