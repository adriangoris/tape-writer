//! Starts a job and follows its output until it ends (SPEC §4.1, §8).
//!
//! Systemd mode starts the pipeline as a transient user unit whose stdout and
//! stderr are appended to `~/.local/share/tape-writer/jobs/<unit>.log`. The
//! app tails that file instead of `journalctl`, which keeps mbuffer's
//! `\r`-redrawn status line intact and lets a restarted app re-attach later.
//!
//! The pipeline is wrapped so the log ends with `[exit N]`; that survives
//! `--collect` removing the unit, which otherwise loses the exit status.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::Notify;

use super::output::{LineSplitter, Progress, Segment, exit_marker};
use super::{Job, Outcome, RunnerEvent};
use crate::config::{self, RunnerMode};

/// Runs `"$1"` with pipefail, then records its exit status in the output.
const WRAPPER: &str = r#"bash -o pipefail -c "$1"; rc=$?; printf '[exit %d]\n' "$rc"; exit "$rc""#;

const TICK: Duration = Duration::from_millis(250);

/// Cancel handle shared between the UI and a running job.
pub type CancelHandle = Arc<Notify>;

enum Process {
    Unit(String),
    Child(Child),
}

/// Run `job` to completion, sending output and the final outcome to `out`.
pub async fn run(
    job: Job,
    mode: RunnerMode,
    cancel: CancelHandle,
    out: relm4::Sender<RunnerEvent>,
) {
    let outcome = match run_inner(&job, mode, &cancel, &out).await {
        Ok(outcome) => outcome,
        Err(err) => Outcome::Failed(err),
    };
    out.emit(RunnerEvent::Finished {
        job: job.id,
        outcome,
    });
}

async fn run_inner(
    job: &Job,
    mode: RunnerMode,
    cancel: &CancelHandle,
    out: &relm4::Sender<RunnerEvent>,
) -> Result<Outcome, String> {
    let dir = config::jobs_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let log_path = dir.join(format!("{}.log", job.unit_name()));
    write_header(&log_path, &job.script)
        .map_err(|e| format!("cannot write {}: {e}", log_path.display()))?;

    let mut process = match mode {
        RunnerMode::Systemd => match start_unit(job, &log_path).await {
            Ok(unit) => Process::Unit(unit),
            Err(why) => {
                append_note(
                    &log_path,
                    &format!("# systemd-run unavailable ({why}); running directly"),
                );
                Process::Child(start_child(job, &log_path)?)
            }
        },
        RunnerMode::Direct => Process::Child(start_child(job, &log_path)?),
    };

    let mut tail = LogTail::open(&log_path)?;
    let mut exit_code = None;
    let mut cancelled = false;

    loop {
        let finished = tokio::select! {
            _ = cancel.notified(), if !cancelled => {
                cancelled = true;
                stop(&mut process).await;
                false
            }
            _ = tokio::time::sleep(TICK) => has_ended(&mut process).await,
        };

        // Drain after checking, so nothing written before the end is missed.
        let (lines, status, progress) = tail.read_new();
        if let Some(code) = lines.iter().rev().find_map(|l| exit_marker(l)) {
            exit_code = Some(code);
        }
        if !lines.is_empty() || status.is_some() {
            out.emit(RunnerEvent::Output {
                job: job.id,
                lines,
                status,
                progress,
            });
        }
        if finished {
            break;
        }
    }

    if let Some(Segment::Line(last)) = tail.splitter.finish() {
        exit_code = exit_code.or_else(|| exit_marker(&last));
        out.emit(RunnerEvent::Output {
            job: job.id,
            lines: vec![last],
            status: None,
            progress: Progress::default(),
        });
    }

    Ok(match (cancelled, exit_code, &mut process) {
        (true, _, _) => Outcome::Cancelled,
        (false, Some(code), _) => Outcome::Exited(code),
        (false, None, Process::Child(child)) => match child.try_wait() {
            Ok(Some(status)) => Outcome::Exited(status.code().unwrap_or(-1)),
            _ => Outcome::Failed("exit status unknown".into()),
        },
        (false, None, Process::Unit(_)) => {
            Outcome::Failed("job ended without an exit status (killed?)".into())
        }
    })
}

/// Console header: the command, `$` on the first line and `>` after (SPEC §8).
fn write_header(path: &Path, script: &str) -> std::io::Result<()> {
    let mut f = File::create(path)?;
    for (i, line) in script.lines().enumerate() {
        writeln!(f, "{} {line}", if i == 0 { "$" } else { ">" })?;
    }
    Ok(())
}

fn append_note(path: &Path, note: &str) {
    if let Ok(mut f) = OpenOptions::new().append(true).open(path) {
        let _ = writeln!(f, "{note}");
    }
}

async fn start_unit(job: &Job, log_path: &Path) -> Result<String, String> {
    let unit = job.unit_name();
    let log = log_path.display();
    let result = Command::new("systemd-run")
        .args(["--user", "--collect", "--quiet"])
        .arg(format!("--unit={unit}"))
        .arg(format!("--property=StandardOutput=append:{log}"))
        .arg(format!("--property=StandardError=append:{log}"))
        .args(["--", "bash", "-c", WRAPPER, "tape-writer-job"])
        .arg(&job.script)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if result.status.success() {
        Ok(unit)
    } else {
        Err(String::from_utf8_lossy(&result.stderr).trim().to_string())
    }
}

fn start_child(job: &Job, log_path: &Path) -> Result<Child, String> {
    let log = OpenOptions::new()
        .append(true)
        .open(log_path)
        .map_err(|e| e.to_string())?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new("bash")
        .args(["-c", WRAPPER, "tape-writer-job"])
        .arg(&job.script)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        // Own process group, so Cancel can signal the whole pipeline.
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start bash: {e}"))
}

async fn has_ended(process: &mut Process) -> bool {
    match process {
        Process::Child(child) => !matches!(child.try_wait(), Ok(None)),
        Process::Unit(unit) => {
            // `is-active` exits non-zero once the unit is no longer running.
            !Command::new("systemctl")
                .args(["--user", "is-active", "--quiet"])
                .arg(unit.as_str())
                .status()
                .await
                .map(|s| s.success())
                .unwrap_or(false)
        }
    }
}

/// SIGTERM the whole pipeline (SPEC §4.1: Cancel).
async fn stop(process: &mut Process) {
    match process {
        Process::Unit(unit) => {
            let _ = Command::new("systemctl")
                .args(["--user", "stop"])
                .arg(unit.as_str())
                .status()
                .await;
        }
        Process::Child(child) => {
            if let Some(pid) = child.id() {
                let _ = Command::new("kill")
                    .args(["-TERM", "--", &format!("-{pid}")])
                    .status()
                    .await;
            }
        }
    }
}

/// Follows a growing log file.
struct LogTail {
    file: File,
    offset: u64,
    splitter: LineSplitter,
    _path: PathBuf,
}

impl LogTail {
    fn open(path: &Path) -> Result<Self, String> {
        Ok(Self {
            file: File::open(path).map_err(|e| e.to_string())?,
            offset: 0,
            splitter: LineSplitter::default(),
            _path: path.to_path_buf(),
        })
    }

    /// New complete lines, the latest in-place status line if any, and the
    /// progress read from every status line since the last call.
    fn read_new(&mut self) -> (Vec<String>, Option<String>, Progress) {
        let mut buf = Vec::new();
        if self.file.seek(SeekFrom::Start(self.offset)).is_ok()
            && let Ok(n) = self.file.read_to_end(&mut buf)
        {
            self.offset += n as u64;
        }
        // Keep a trailing partial UTF-8 sequence for the next read.
        let valid = match std::str::from_utf8(&buf) {
            Ok(_) => buf.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => buf.len(),
        };
        self.offset -= (buf.len() - valid) as u64;
        let text = String::from_utf8_lossy(&buf[..valid]);

        let mut lines = Vec::new();
        let mut status = None;
        let mut progress = Progress::default();
        for seg in self.splitter.feed(&text) {
            match seg {
                Segment::Line(l) => lines.push(l),
                Segment::Transient(t) => {
                    progress.update(&t);
                    status = Some(t);
                }
            }
        }
        let partial = self.splitter.partial();
        if progress.update(partial) {
            status = Some(partial.to_string());
        }
        (lines, status, progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a real pipeline in direct mode and checks output and exit code.
    #[tokio::test(flavor = "current_thread")]
    async fn direct_mode_reports_output_and_exit_code() {
        let tmp = std::env::temp_dir().join(format!("tw-test-{}", std::process::id()));
        // SAFETY: tests in this module run on one thread before any other
        // code reads the variable.
        unsafe { std::env::set_var("XDG_DATA_HOME", &tmp) };

        let (tx, rx) = relm4::channel::<RunnerEvent>();
        let job = Job::new(
            "test",
            "printf 'one\\ntwo\\n'; printf '\\rin @ 1.0 MiB/s, out @ 1.0 MiB/s, 1.0 MiB total, buffer  5%% full'; sleep 0.6; echo; false | true; exit 3",
            super::super::JobKind::Drive(crate::drive::DriveCommand::Status),
        );
        run(job, RunnerMode::Direct, Arc::new(Notify::new()), tx).await;

        let mut lines = Vec::new();
        let mut saw_progress = false;
        let mut outcome = None;
        while let Some(ev) = rx.recv().await {
            match ev {
                RunnerEvent::Output {
                    lines: l, progress, ..
                } => {
                    lines.extend(l);
                    saw_progress |= progress.buffer_pct.is_some();
                }
                RunnerEvent::Finished { outcome: o, .. } => {
                    outcome = Some(o);
                    break;
                }
            }
        }
        assert!(lines[0].starts_with("$ printf"));
        assert!(lines.contains(&"one".to_string()));
        assert!(lines.contains(&"[exit 3]".to_string()));
        assert!(saw_progress, "mbuffer status line was not parsed");
        assert_eq!(outcome, Some(Outcome::Exited(3)));
        let _ = fs::remove_dir_all(tmp);
    }
}
