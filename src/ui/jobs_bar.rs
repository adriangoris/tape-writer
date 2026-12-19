//! The jobs bar under the header (SPEC §5.1) and the job queue behind it.
//!
//! Jobs run one at a time, FIFO (SPEC §4.1). Drive buttons never wait: while
//! a job runs, new jobs line up here.

use std::collections::VecDeque;
use std::sync::Arc;

use relm4::adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};
use tokio::sync::Notify;

use crate::config::RunnerMode;
use crate::jobs::output::{Progress, format_bytes, format_duration};
use crate::pipeline::phase_marker;
use crate::jobs::runner::{self, CancelHandle};
use crate::jobs::{Job, Outcome, RunnerEvent};

/// Lines kept in the console buffer (SPEC §8 asks for ~200 file lines; the
/// full log is always on disk).
const CONSOLE_MAX_LINES: i32 = 2000;

pub struct JobsBar {
    mode: RunnerMode,
    queue: VecDeque<Job>,
    current: Option<Running>,
    last_result: Option<String>,
    console: Console,
}

struct Running {
    job: Job,
    cancel: CancelHandle,
    lines: Vec<String>,
    status: Option<String>,
    progress: Progress,
    /// From `[phase …]` lines.
    phase: Option<String>,
    /// Unix seconds.
    started: i64,
}

struct Console {
    dialog: adw::Dialog,
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
}

#[derive(Debug)]
pub enum JobsInput {
    Enqueue(Job),
    CancelCurrent,
    ShowConsole,
}

#[derive(Debug)]
pub enum JobsOutput {
    /// A job ended. `lines` is its console output.
    Finished {
        job: Job,
        outcome: Outcome,
        lines: Vec<String>,
        /// Unix seconds.
        started: i64,
    },
    /// Whether a job is running.
    Busy(bool),
}

impl JobsBar {
    fn title(&self) -> String {
        match &self.current {
            Some(r) => r.job.title.clone(),
            None => "No jobs running".into(),
        }
    }

    fn detail(&self) -> String {
        let Some(r) = &self.current else {
            return self.last_result.clone().unwrap_or_default();
        };
        let mut parts = Vec::new();
        if let Some(phase) = &r.phase {
            parts.push(phase.clone());
        }
        let p = &r.progress;
        if let Some(bytes) = p.bytes {
            parts.push(match r.job.total_bytes.filter(|&t| t > 0) {
                Some(total) => format!(
                    "{} of {} ({}%)",
                    format_bytes(bytes),
                    format_bytes(total),
                    (bytes.min(total) * 100 / total)
                ),
                None => format_bytes(bytes),
            });
        }
        if let Some(rate) = p.rate.filter(|&r| r > 0.0) {
            parts.push(format!("{}/s", format_bytes(rate as u64)));
        }
        if let Some(pct) = p.buffer_pct {
            parts.push(format!("buffer {pct}%"));
        }
        if let (Some(bytes), Some(total), Some(rate)) = (p.bytes, r.job.total_bytes, p.rate)
            && rate > 0.0
            && total > bytes
        {
            parts.push(format!(
                "{} left",
                format_duration(((total - bytes) as f64 / rate) as u64)
            ));
        }
        if parts.is_empty() {
            // No progress to show: the latest output line.
            return r
                .status
                .clone()
                .or_else(|| r.lines.last().cloned())
                .unwrap_or_else(|| "Starting…".into());
        }
        parts.join(" · ")
    }

    /// 0.0–1.0 when the job's size is known.
    fn fraction(&self) -> Option<f64> {
        let r = self.current.as_ref()?;
        let total = r.job.total_bytes.filter(|&t| t > 0)?;
        Some((r.progress.bytes? as f64 / total as f64).min(1.0))
    }

    fn queued_text(&self) -> String {
        match self.queue.len() {
            0 => String::new(),
            n => format!("{n} queued"),
        }
    }

    fn start_next(&mut self, sender: &ComponentSender<Self>) {
        let Some(job) = self.queue.pop_front() else {
            let _ = sender.output(JobsOutput::Busy(false));
            return;
        };
        let cancel: CancelHandle = Arc::new(Notify::new());
        self.console.buffer.set_text("");
        self.current = Some(Running {
            job: job.clone(),
            cancel: cancel.clone(),
            lines: Vec::new(),
            status: None,
            progress: Progress::default(),
            phase: None,
            started: crate::history::now_unix(),
        });
        let mode = self.mode;
        sender.command(move |out, shutdown| {
            // Closing the app drops the follower only. In systemd mode the
            // job itself keeps running (SPEC §4.1); re-attaching is a TODO.
            shutdown
                .register(runner::run(job, mode, cancel, out))
                .drop_on_shutdown()
        });
        let _ = sender.output(JobsOutput::Busy(true));
    }

    fn append_console(&self, lines: &[String]) {
        let buffer = &self.console.buffer;
        for line in lines {
            let mut end = buffer.end_iter();
            buffer.insert(&mut end, line);
            buffer.insert(&mut end, "\n");
        }
        let excess = buffer.line_count() - CONSOLE_MAX_LINES;
        if excess > 0
            && let Some(mut cut) = buffer.iter_at_line(excess)
        {
            buffer.delete(&mut buffer.start_iter(), &mut cut);
        }
        let mut end = buffer.end_iter();
        self.console
            .view
            .scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
    }
}

#[relm4::component(pub)]
impl Component for JobsBar {
    type Init = RunnerMode;
    type Input = JobsInput;
    type Output = JobsOutput;
    type CommandOutput = RunnerEvent;

    view! {
        #[root]
        gtk::Box {
            add_css_class: "jobs-bar",
            set_spacing: 12,

            gtk::Spinner {
                #[watch]
                set_spinning: model.current.is_some(),
                #[watch]
                set_visible: model.current.is_some(),
            },
            gtk::Image {
                set_icon_name: Some("object-select-symbolic"),
                add_css_class: "dim-label",
                #[watch]
                set_visible: model.current.is_none(),
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_hexpand: true,
                set_valign: gtk::Align::Center,

                gtk::Box {
                    set_spacing: 8,
                    gtk::Label {
                        add_css_class: "heading",
                        #[watch]
                        set_label: &model.title(),
                    },
                    gtk::Label {
                        set_hexpand: true,
                        set_xalign: 0.0,
                        set_ellipsize: gtk::pango::EllipsizeMode::End,
                        add_css_class: "dim-label",
                        #[watch]
                        set_label: &model.detail(),
                    },
                    gtk::Label {
                        add_css_class: "caption",
                        #[watch]
                        set_label: &model.queued_text(),
                        #[watch]
                        set_visible: !model.queue.is_empty(),
                    },
                },
                gtk::ProgressBar {
                    set_margin_top: 4,
                    #[watch]
                    set_visible: model.fraction().is_some(),
                    #[watch]
                    set_fraction: model.fraction().unwrap_or(0.0),
                },
            },

            gtk::Button {
                set_label: "Cancel",
                set_valign: gtk::Align::Center,
                #[watch]
                set_visible: model.current.is_some(),
                connect_clicked => JobsInput::CancelCurrent,
            },
            gtk::Button {
                set_icon_name: "utilities-terminal-symbolic",
                set_tooltip_text: Some("Show Console"),
                set_valign: gtk::Align::Center,
                add_css_class: "flat",
                connect_clicked => JobsInput::ShowConsole,
            },
        }
    }

    fn init(
        mode: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = JobsBar {
            mode,
            queue: VecDeque::new(),
            current: None,
            last_result: None,
            console: build_console(),
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: JobsInput, sender: ComponentSender<Self>, root: &Self::Root) {
        match msg {
            JobsInput::Enqueue(job) => {
                self.queue.push_back(job);
                if self.current.is_none() {
                    self.start_next(&sender);
                }
            }
            JobsInput::CancelCurrent => {
                if let Some(r) = &self.current {
                    r.cancel.notify_one();
                }
            }
            JobsInput::ShowConsole => self.console.dialog.present(Some(root)),
        }
    }

    fn update_cmd(
        &mut self,
        event: RunnerEvent,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match event {
            RunnerEvent::Output {
                job,
                lines,
                status,
                progress,
            } => {
                let Some(r) = self.current.as_mut().filter(|r| r.job.id == job) else {
                    return;
                };
                if status.is_some() {
                    r.status = status;
                }
                if let Some(phase) = lines.iter().rev().find_map(|l| phase_marker(l)) {
                    // A new phase (e.g. verify) restarts the byte count.
                    r.phase = Some(phase.to_string());
                    r.progress = Progress::default();
                }
                r.progress.merge(progress);
                r.lines.extend(lines.iter().cloned());
                self.append_console(&lines);
            }
            RunnerEvent::Finished { job, outcome } => {
                let Some(r) = self.current.take().filter(|r| r.job.id == job) else {
                    return;
                };
                self.last_result = Some(format!("{} · {}", r.job.title, outcome.describe()));
                let _ = sender.output(JobsOutput::Finished {
                    job: r.job,
                    outcome,
                    lines: r.lines,
                    started: r.started,
                });
                self.start_next(&sender);
            }
        }
    }
}

fn build_console() -> Console {
    let buffer = gtk::TextBuffer::new(None);
    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .css_classes(["console"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scroller));
    let dialog = adw::Dialog::builder()
        .title("Console")
        .content_width(760)
        .content_height(480)
        .child(&toolbar)
        .build();
    Console {
        dialog,
        view,
        buffer,
    }
}
