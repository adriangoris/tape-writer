//! Background jobs (SPEC §4.1): every drive operation is a job, run one at a
//! time from a FIFO queue. The queue itself lives in `ui::jobs_bar`; this
//! module has the data types, the output parser and the process runner.

pub mod output;
pub mod runner;

use std::sync::atomic::{AtomicU64, Ordering};

use std::path::PathBuf;

use crate::drive::DriveCommand;
use crate::settings::Encryption;

pub type JobId = u64;

/// What a job does, so the app can react when it finishes
/// (e.g. parse `mt status`, re-read the drive after a rewind).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobKind {
    Drive(DriveCommand),
    /// Read drive statistics and TapeAlert flags (`health::script`).
    Health,
    /// Read cartridge memory and drive state (`tape_info::script`).
    TapeInfo,
    /// Write the queued items as one new session (SPEC §6.1).
    Write(Box<WriteJob>),
    /// Restore items from one or more sessions (SPEC §6.2).
    Restore { items: usize },
    /// List a session with no catalogue by reading it.
    Scan {
        serial: String,
        file: u32,
        encryption: Option<Encryption>,
        block_size_kib: u32,
    },
    /// Quick (`weof`) or secure (`erase`) erase.
    Erase { serial: String },
    /// Write the barcode to cartridge memory.
    Barcode { serial: String, barcode: String },
}

/// What the catalogue needs to record a write once it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteJob {
    pub serial: String,
    pub name: String,
    pub sources: Vec<PathBuf>,
    pub bytes: u64,
    pub files: u64,
    pub encryption: Option<Encryption>,
    pub block_size_kib: u32,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: JobId,
    pub title: String,
    /// The bash pipeline to run, exactly as shown in the command panel.
    pub script: String,
    pub kind: JobKind,
    /// Bytes the job will move, for % and time left.
    pub total_bytes: Option<u64>,
}

impl Job {
    pub fn new(title: impl Into<String>, script: impl Into<String>, kind: JobKind) -> Self {
        Self {
            id: next_id(),
            title: title.into(),
            script: script.into(),
            kind,
            total_bytes: None,
        }
    }

    pub fn drive(cmd: DriveCommand, device: &str) -> Self {
        Self::new(cmd.title(), cmd.script(device), JobKind::Drive(cmd))
    }

    pub fn health(sg_device: &str) -> Self {
        Self::new(
            "Check drive health",
            crate::health::script(sg_device),
            JobKind::Health,
        )
    }

    /// systemd unit name; also the log file name.
    pub fn unit_name(&self) -> String {
        format!("tape-writer-{}", self.id)
    }
}

/// Ids are unique across app restarts so units and logs never collide.
fn next_id() -> JobId {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let _ = NEXT.compare_exchange(
        0,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1),
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    NEXT.fetch_add(1, Ordering::SeqCst)
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    Cancelled,
    /// The job could not be started or its exit status was lost.
    Failed(String),
}

impl Outcome {
    pub fn success(&self) -> bool {
        matches!(self, Outcome::Exited(0))
    }

    pub fn describe(&self) -> String {
        match self {
            Outcome::Exited(0) => "Finished".into(),
            Outcome::Exited(code) => format!("Failed (exit {code})"),
            Outcome::Cancelled => "Cancelled".into(),
            Outcome::Failed(why) => format!("Failed: {why}"),
        }
    }
}

/// Messages from a running job back to the UI.
#[derive(Debug)]
pub enum RunnerEvent {
    /// New output since the last tick. `lines` are complete lines for the
    /// console; `status` is the latest in-place status line (mbuffer redraws
    /// with `\r`), shown in the jobs bar but not appended to the console.
    Output {
        job: JobId,
        lines: Vec<String>,
        status: Option<String>,
        progress: output::Progress,
    },
    Finished {
        job: JobId,
        outcome: Outcome,
    },
}
