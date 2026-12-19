//! Read & Write page (SPEC §5): drive panel, what's on the tape, the
//! Read/Write browser, queue, settings, action button and command panel.
//!
//! The model and its rules live here; `view` builds and refreshes widgets,
//! `dialogs` has Tape Info, barcode and erase.

mod dialogs;
mod fs;
pub mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use relm4::gtk::glib;
use relm4::{Component, ComponentParts, ComponentSender};

use crate::catalogue::{self, Node, Session, SessionIndex, TapeMeta};
use crate::drive::{self, DriveCommand, DriveStatus};
use crate::jobs::output::format_bytes;
use crate::jobs::{Job, JobKind, Outcome, WriteJob};
use crate::pipeline::{self, RestorePart, Secret, WritePlan, WriteSource};
use crate::queue::{self, Added, RestoreItem, Tag, WriteItem};
use crate::settings::{Cipher, Encryption, Method, Settings};
use crate::tape_info::{self, TapeInfo};

use fs::FsEntry;
pub use view::Widgets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Read,
    Write,
}

/// A place in the Read browser: tape root (`None`) or a folder in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapeLoc {
    pub file: u32,
    pub dir: String,
}

#[derive(Debug, Default)]
struct FsState {
    dir: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<FsEntry>,
    /// Entries in the folder (more than shown when over `fs::MAX_ROWS`).
    total: usize,
    error: Option<String>,
    loading: bool,
}

#[derive(Debug, Default)]
struct TapeState {
    loc: Option<TapeLoc>,
    back: Vec<Option<TapeLoc>>,
    forward: Vec<Option<TapeLoc>>,
}

/// Generation counters: a list is rebuilt when its counter moves.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Gens {
    on_tape: u64,
    fs: u64,
    tape: u64,
    queue: u64,
    mode: u64,
}

pub struct ReadWritePage {
    device: String,
    sg: Option<String>,
    status: Option<DriveStatus>,
    info: Option<TapeInfo>,
    busy: bool,
    /// Catalogue of the loaded tape.
    meta: Option<TapeMeta>,
    /// Tape files counted at end of data (`mt status` file number at EOD).
    eod_files: Option<u32>,
    mode: Mode,
    settings: Settings,
    passphrase: String,
    writes: Vec<WriteItem>,
    restores: Vec<RestoreItem>,
    fs: FsState,
    tape: TapeState,
    indexes: HashMap<u32, Arc<SessionIndex>>,
    loading_index: Option<u32>,
    show_command: bool,
    gens: Gens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChange {
    BlockSize(u32),
    Verify(bool),
    Encrypt(bool),
    Method(Method),
    Cipher(Cipher),
    Buffer(u32),
    StartPct(u8),
    RefillPct(u8),
    Lock(bool),
}

#[derive(Debug)]
pub enum RwInput {
    // From the window.
    SetStatus(Option<DriveStatus>),
    SetTapeInfo(Option<TapeInfo>),
    SetBusy(bool),
    JobFinished {
        job: Job,
        outcome: Outcome,
        lines: Vec<String>,
    },
    // Drive panel.
    Drive(DriveCommand),
    Compression(bool),
    ShowTapeInfo,
    RefreshTapeInfo,
    EditBarcode,
    SetBarcode { barcode: String, label: String },
    Erase { secure: bool },
    AskErase,
    // On This Tape.
    OpenSession(u32),
    ScanSession(u32),
    SetMode(Mode),
    // Write browser.
    FsGo(PathBuf),
    FsBack,
    FsForward,
    FsUp,
    FsActivate(usize),
    FsAddSelected(Vec<usize>),
    AddPaths(Vec<PathBuf>),
    // Read browser.
    TapeBack,
    TapeForward,
    TapeUp,
    TapeActivate(usize),
    TapeAddSelected(Vec<usize>),
    // Queue.
    RemoveWrite(usize),
    RemoveRestore(usize),
    ClearQueue,
    ChooseRestoreDir,
    SetRestoreDir(PathBuf),
    // Settings.
    Setting(SettingChange),
    Passphrase(String),
    ChooseKeyFile,
    SetKeyFile(Option<PathBuf>),
    // Action and command panel.
    Start,
    ToggleCommand,
    CopyCommand,
}

#[derive(Debug)]
pub enum RwOutput {
    Run(Job),
    /// A drive command; the window re-reads the drive after it.
    RunDrive(DriveCommand),
    Toast(String),
}

#[derive(Debug)]
pub enum RwCmd {
    Listed(PathBuf, Result<(Vec<FsEntry>, usize), String>),
    Measured(PathBuf, (u64, u64)),
    IndexLoaded(String, u32, Option<SessionIndex>),
}

/// A row in the Read browser.
#[derive(Debug, Clone)]
pub struct TapeRow {
    pub name: String,
    pub is_dir: bool,
    pub bytes: Option<u64>,
    pub modified: String,
    pub tag: Tag,
    /// Session root rows: no catalogue yet, so it can't be opened.
    pub note: Option<String>,
    pub target: TapeTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TapeTarget {
    Session(u32),
    Node { file: u32, node: Node },
}

/// A line of "On This Tape".
#[derive(Debug, Clone)]
pub enum TapeFile {
    Known(Session),
    /// On the tape (seen at end of data) but not in the catalogue.
    Unknown(u32),
}

impl ReadWritePage {
    fn serial(&self) -> Option<&str> {
        self.info.as_ref()?.serial.as_deref()
    }

    fn loaded(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.online)
    }

    /// Tape files in order: catalogued sessions and unknown ones up to EOD.
    fn tape_files(&self) -> Vec<TapeFile> {
        let Some(meta) = &self.meta else {
            return Vec::new();
        };
        let last = meta.last_file().max(self.eod_files.unwrap_or(0));
        (1..=last)
            .map(|n| match meta.session(n) {
                Some(s) => TapeFile::Known(s.clone()),
                None => TapeFile::Unknown(n),
            })
            .collect()
    }

    fn capacity(&self) -> Option<u64> {
        let info = self.info.as_ref()?;
        info.capacity_bytes()
            .or_else(|| drive::native_capacity(info.density_code?))
    }

    /// Bytes used, and whether there are tape files of unknown size.
    fn used(&self) -> (u64, bool) {
        let files = self.tape_files();
        let unknown = files.iter().any(|f| matches!(f, TapeFile::Unknown(_)));
        (self.meta.as_ref().map_or(0, TapeMeta::used_bytes), unknown)
    }

    /// Whether the files on the tape are known (catalogued or counted).
    fn contents_known(&self) -> bool {
        self.meta
            .as_ref()
            .is_some_and(|m| !m.sessions.is_empty() || self.eod_files.is_some())
    }

    /// Free bytes after the queued write, if it can be worked out.
    fn free_after_write(&self) -> Option<i128> {
        let (used, unknown) = self.used();
        if unknown || !self.contents_known() {
            return None;
        }
        let (bytes, _, _) = queue::write_totals(&self.writes);
        Some(self.capacity()? as i128 - used as i128 - bytes as i128)
    }

    /// A secret for the current settings: the key file, or the typed
    /// passphrase in a private temporary file (`create` writes it).
    fn secret(&self, create: bool) -> Result<Option<Secret>, String> {
        if let Some(file) = &self.settings.key_file {
            return Ok(Some(Secret {
                file: file.clone(),
                temporary: false,
            }));
        }
        if self.passphrase.is_empty() {
            return Ok(None);
        }
        let dir = glib::user_runtime_dir().join("tape-writer");
        let file = dir.join(if create {
            format!("passphrase-{}", glib::monotonic_time())
        } else {
            "passphrase-<job>".into()
        });
        if create {
            write_private(&dir, &file, &self.passphrase)
                .map_err(|e| format!("Couldn't store the passphrase: {e}"))?;
        }
        Ok(Some(Secret {
            file,
            temporary: true,
        }))
    }

    /// Why the encryption settings can't be used yet, if they can't.
    fn encryption_problem(&self, enc: Option<Encryption>) -> Option<&'static str> {
        let has_key = self.settings.key_file.is_some();
        match enc? {
            Encryption::Drive if !has_key => Some("Choose the drive's 256-bit key file"),
            Encryption::Tar(Cipher::Age) if !has_key => Some("Choose an age identity file"),
            Encryption::Tar(_) if !has_key && self.passphrase.is_empty() => {
                Some("Enter a passphrase or choose a key file")
            }
            _ => None,
        }
    }

    /// The write that Write to Tape would run, or why it can't.
    fn write_job(&self, create_secret: bool) -> Result<Job, String> {
        if self.sg.is_none() {
            return Err("Drive not found".into());
        }
        if !self.loaded() {
            return Err("No tape in the drive".into());
        }
        let serial = self
            .serial()
            .ok_or("Reading the cartridge…")?
            .to_string();
        if self.status.as_ref().is_some_and(|s| s.write_protected) {
            return Err("The tape is write-protected".into());
        }
        if self.writes.is_empty() {
            return Err("Add files or folders to write".into());
        }
        let (bytes, files, counted) = queue::write_totals(&self.writes);
        if !counted {
            return Err("Counting files…".into());
        }
        let enc = self.settings.encryption();
        if let Some(problem) = self.encryption_problem(enc) {
            return Err(problem.into());
        }
        if let Some(free) = self.free_after_write()
            && free < 0
        {
            return Err(format!(
                "Doesn't fit: {} too much",
                format_bytes((-free) as u64)
            ));
        }
        let secret = if enc.is_some() {
            self.secret(create_secret)?
        } else {
            None
        };
        let sources: Vec<WriteSource> = self
            .writes
            .iter()
            .map(|w| WriteSource {
                path: w.path.clone(),
            })
            .collect();
        let cat = catalogue::tape_dir(&serial);
        let script = pipeline::write_script(&WritePlan {
            device: &self.device,
            settings: &self.settings,
            sources: &sources,
            catalogue_dir: &cat,
            compression: self.compression_on(),
            secret: secret.as_ref(),
        });
        let name = session_name(&self.writes);
        let mut job = Job::new(
            format!("Write {name}"),
            script,
            JobKind::Write(Box::new(WriteJob {
                serial,
                name,
                sources: self.writes.iter().map(|w| w.path.clone()).collect(),
                bytes,
                files,
                encryption: enc,
                block_size_kib: self.settings.block_size_kib,
            })),
        );
        job.total_bytes = Some(bytes);
        Ok(job)
    }

    fn restore_job(&self, create_secret: bool) -> Result<Job, String> {
        if !self.loaded() {
            return Err("No tape in the drive".into());
        }
        let meta = self.meta.as_ref().ok_or("Reading the cartridge…")?;
        if self.restores.is_empty() {
            return Err("Add files from the tape to restore".into());
        }
        let mut parts: Vec<RestorePart> = Vec::new();
        for r in &self.restores {
            let session = meta.session(r.file).ok_or("Session not in the catalogue")?;
            if let Some(problem) = self.encryption_problem(session.encryption) {
                return Err(format!("Tape file {} is encrypted: {problem}", r.file));
            }
            match parts.iter_mut().find(|p| p.file == r.file) {
                Some(p) => {
                    if !r.path.is_empty() {
                        p.members.push(r.path.clone());
                    }
                }
                None => parts.push(RestorePart {
                    file: r.file,
                    members: if r.path.is_empty() {
                        vec![]
                    } else {
                        vec![r.path.clone()]
                    },
                    encryption: session.encryption,
                    block_size_kib: if session.block_size_kib > 0 {
                        session.block_size_kib
                    } else {
                        self.settings.block_size_kib
                    },
                }),
            }
        }
        // A whole-session item wins over members of the same session.
        for p in &mut parts {
            if self.restores.iter().any(|r| r.file == p.file && r.path.is_empty()) {
                p.members.clear();
            }
        }
        let secret = if parts.iter().any(|p| p.encryption.is_some()) {
            self.secret(create_secret)?
        } else {
            None
        };
        let script = pipeline::restore_script(
            &self.device,
            &self.settings,
            &parts,
            &self.settings.restore_to,
            secret.as_ref(),
        );
        let n = self.restores.len();
        let mut job = Job::new(
            format!("Restore {}", plural(n, "item", "items")),
            script,
            JobKind::Restore { items: n },
        );
        // dd reads whole tape files, so progress is against their size.
        job.total_bytes = Some(
            parts
                .iter()
                .filter_map(|p| meta.session(p.file))
                .map(|s| s.bytes)
                .sum(),
        );
        Ok(job)
    }

    /// The command panel's text.
    fn command_text(&self) -> String {
        let job = match self.mode {
            Mode::Write => self.write_job(false),
            Mode::Read => self.restore_job(false),
        };
        match job {
            Ok(job) => job.script,
            Err(why) => format!("# {why}"),
        }
    }

    fn compression_on(&self) -> bool {
        self.info
            .as_ref()
            .and_then(|i| i.compression)
            .unwrap_or(true)
    }

    fn rows_for_tape(&self) -> Vec<TapeRow> {
        if self.meta.is_none() {
            return Vec::new();
        }
        match &self.tape.loc {
            None => self
                .tape_files()
                .into_iter()
                .map(|f| match f {
                    TapeFile::Known(s) => TapeRow {
                        name: s.name.clone(),
                        is_dir: true,
                        bytes: Some(s.bytes),
                        modified: fs::index_date_text(&s.written),
                        tag: queue::restore_tag(&self.restores, s.file, ""),
                        note: (!s.complete).then(|| "Incomplete".to_string()),
                        target: TapeTarget::Session(s.file),
                    },
                    TapeFile::Unknown(n) => TapeRow {
                        name: format!("Tape file {n}"),
                        is_dir: true,
                        bytes: None,
                        modified: String::new(),
                        tag: Tag::None,
                        note: Some("No catalogue".into()),
                        target: TapeTarget::Session(n),
                    },
                })
                .collect(),
            Some(loc) => {
                let Some(idx) = self.indexes.get(&loc.file) else {
                    return Vec::new();
                };
                idx.list(&loc.dir)
                    .into_iter()
                    .map(|node| TapeRow {
                        name: node.name.clone(),
                        is_dir: node.is_dir,
                        bytes: Some(node.bytes),
                        modified: fs::index_date_text(&node.modified),
                        tag: queue::restore_tag(&self.restores, loc.file, &node.path),
                        note: None,
                        target: TapeTarget::Node {
                            file: loc.file,
                            node,
                        },
                    })
                    .collect()
            }
        }
    }

    fn go_fs(&mut self, dir: PathBuf, sender: &ComponentSender<Self>, push: bool) {
        if push && self.fs.dir != dir && !self.fs.dir.as_os_str().is_empty() {
            self.fs.back.push(std::mem::replace(&mut self.fs.dir, dir.clone()));
            self.fs.forward.clear();
        } else {
            self.fs.dir = dir.clone();
        }
        self.fs.loading = true;
        self.fs.error = None;
        self.gens.fs += 1;
        sender.spawn_oneshot_command(move || {
            let result = fs::list_dir(&dir);
            RwCmd::Listed(dir, result)
        });
    }

    fn go_tape(&mut self, loc: Option<TapeLoc>, sender: &ComponentSender<Self>, push: bool) {
        if self.tape.loc == loc {
            return;
        }
        if push {
            let old = std::mem::replace(&mut self.tape.loc, loc.clone());
            self.tape.back.push(old);
            self.tape.forward.clear();
        } else {
            self.tape.loc = loc.clone();
        }
        if let Some(loc) = loc {
            self.ensure_index(loc.file, sender);
        }
        self.gens.tape += 1;
    }

    fn ensure_index(&mut self, file: u32, sender: &ComponentSender<Self>) {
        if self.indexes.contains_key(&file) || self.loading_index == Some(file) {
            return;
        }
        let Some(serial) = self.serial().map(str::to_string) else {
            return;
        };
        self.loading_index = Some(file);
        sender.spawn_oneshot_command(move || {
            let idx = SessionIndex::load(&serial, file);
            RwCmd::IndexLoaded(serial, file, idx)
        });
    }

    fn add_writes(&mut self, items: Vec<(PathBuf, bool)>, sender: &ComponentSender<Self>) {
        let mut skipped = 0;
        for (path, is_dir) in items {
            match queue::add_write(&mut self.writes, path.clone(), is_dir) {
                Added::Yes { .. } => {
                    sender.spawn_oneshot_command(move || {
                        let size = queue::measure(&path);
                        RwCmd::Measured(path, size)
                    });
                }
                Added::AlreadyQueued => skipped += 1,
            }
        }
        if skipped > 0 {
            let _ = sender.output(RwOutput::Toast(format!(
                "{} already in the queue",
                plural(skipped, "item is", "items are")
            )));
        }
        self.gens.queue += 1;
        self.gens.fs += 1;
    }

    fn add_restores(&mut self, rows: Vec<TapeRow>, sender: &ComponentSender<Self>) {
        let Some(meta) = &self.meta else { return };
        let mut skipped = 0;
        for row in rows {
            let item = match row.target {
                TapeTarget::Session(file) => {
                    let Some(s) = meta.session(file) else { continue };
                    RestoreItem {
                        file,
                        path: String::new(),
                        name: s.name.clone(),
                        is_dir: true,
                        bytes: s.bytes,
                        files: s.files,
                    }
                }
                TapeTarget::Node { file, node } => RestoreItem {
                    file,
                    path: node.path.clone(),
                    name: node.name.clone(),
                    is_dir: node.is_dir,
                    bytes: node.bytes,
                    files: node.files,
                },
            };
            if queue::add_restore(&mut self.restores, item) == Added::AlreadyQueued {
                skipped += 1;
            }
        }
        if skipped > 0 {
            let _ = sender.output(RwOutput::Toast(format!(
                "{} already in the queue",
                plural(skipped, "item is", "items are")
            )));
        }
        self.gens.queue += 1;
        self.gens.tape += 1;
    }

    fn set_tape_info(&mut self, info: Option<TapeInfo>) {
        let old_serial = self.serial().map(str::to_string);
        self.info = info;
        let new_serial = self.serial().map(str::to_string);
        if old_serial != new_serial {
            self.meta = new_serial.as_deref().map(TapeMeta::load);
            self.restores.clear();
            self.indexes.clear();
            self.tape = TapeState::default();
            if !self.status.as_ref().is_some_and(|s| s.at_eod) {
                self.eod_files = None;
            }
        }
        // Keep the catalogue's barcode and media in step with the cartridge.
        if let (Some(meta), Some(info)) = (&mut self.meta, &self.info) {
            let media = info.media_name().map(str::to_string);
            if meta.barcode != info.barcode || (media.is_some() && meta.media != media) {
                meta.barcode = info.barcode.clone();
                meta.media = media.or(meta.media.take());
                if !meta.sessions.is_empty() {
                    let _ = meta.save();
                }
            }
        }
        self.gens.on_tape += 1;
        self.gens.tape += 1;
        self.gens.queue += 1;
    }

    fn save_meta(&self, sender: &ComponentSender<Self>) {
        if let Some(meta) = &self.meta
            && let Err(e) = meta.save()
        {
            let _ = sender.output(RwOutput::Toast(format!("Couldn't save the catalogue: {e}")));
        }
    }

    fn job_finished(
        &mut self,
        job: Job,
        outcome: Outcome,
        lines: Vec<String>,
        sender: &ComponentSender<Self>,
    ) {
        match job.kind {
            JobKind::Write(w) => {
                let file = lines.iter().rev().find_map(|l| pipeline::tape_file_marker(l));
                if let Some(file) = file
                    && self.serial() == Some(w.serial.as_str())
                    && let Some(meta) = &mut self.meta
                {
                    meta.record(Session {
                        file,
                        name: w.name.clone(),
                        sources: w
                            .sources
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect(),
                        bytes: w.bytes,
                        files: w.files,
                        written: now_text(),
                        complete: outcome.success(),
                        encryption: w.encryption,
                        block_size_kib: w.block_size_kib,
                        scanned: false,
                    });
                    self.eod_files = Some(file);
                    self.save_meta(sender);
                    self.indexes.remove(&file);
                }
                if outcome.success() {
                    let _ = sender.output(RwOutput::Toast(format!(
                        "Wrote {} to tape file {}",
                        w.name,
                        file.map_or("?".into(), |f| f.to_string())
                    )));
                } else {
                    // SPEC §7: a cancelled or failed write's items go back.
                    let items = w.sources.iter().map(|p| (p.clone(), p.is_dir())).collect();
                    self.add_writes(items, sender);
                }
                self.gens.on_tape += 1;
                self.gens.tape += 1;
            }
            JobKind::Restore { items } => {
                if outcome.success() {
                    let _ = sender.output(RwOutput::Toast(format!(
                        "Restored {} to {}",
                        plural(items, "item", "items"),
                        self.settings.restore_to.display()
                    )));
                }
            }
            JobKind::Scan {
                serial,
                file,
                encryption,
                block_size_kib,
            } => {
                if outcome.success()
                    && self.serial() == Some(serial.as_str())
                    && let Some(idx) = SessionIndex::load(&serial, file)
                    && let Some(meta) = &mut self.meta
                {
                    let (bytes, files) = idx.totals();
                    let name = idx
                        .list("")
                        .first()
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| format!("Tape file {file}"));
                    meta.record(Session {
                        file,
                        name,
                        sources: Vec::new(),
                        bytes,
                        files,
                        written: String::new(),
                        complete: true,
                        encryption,
                        block_size_kib,
                        scanned: true,
                    });
                    self.indexes.insert(file, Arc::new(idx));
                    self.save_meta(sender);
                    self.gens.on_tape += 1;
                    self.gens.tape += 1;
                }
            }
            JobKind::Erase { serial } => {
                if outcome.success()
                    && self.serial() == Some(serial.as_str())
                    && let Some(meta) = &mut self.meta
                {
                    meta.erase(&now_text().replace([' ', ':'], "-"));
                    self.save_meta(sender);
                    self.eod_files = Some(0);
                    self.indexes.clear();
                    self.restores.clear();
                    self.tape = TapeState::default();
                    self.gens.on_tape += 1;
                    self.gens.tape += 1;
                    self.gens.queue += 1;
                }
            }
            JobKind::Barcode { .. } => {
                if let Some(sg) = &self.sg {
                    let _ = sender.output(RwOutput::Run(tape_info_job(sg)));
                }
            }
            JobKind::Drive(_) | JobKind::Health | JobKind::TapeInfo => {}
        }
    }
}

pub fn tape_info_job(sg: &str) -> Job {
    Job::new("Read cartridge memory", tape_info::script(sg), JobKind::TapeInfo)
}

impl Component for ReadWritePage {
    /// (tape device, SCSI generic device)
    type Init = (String, Option<String>);
    type Input = RwInput;
    type Output = RwOutput;
    type CommandOutput = RwCmd;
    type Root = relm4::adw::BreakpointBin;
    type Widgets = Widgets;

    fn init_root() -> Self::Root {
        // Outside the scrolled window, so breakpoints see the visible size.
        relm4::adw::BreakpointBin::builder()
            .width_request(360)
            .height_request(300)
            .build()
    }

    fn init(
        (device, sg): Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let settings = Settings::load();
        let mut model = ReadWritePage {
            device,
            sg,
            status: None,
            info: None,
            busy: false,
            meta: None,
            eod_files: None,
            mode: Mode::Write,
            settings,
            passphrase: String::new(),
            writes: Vec::new(),
            restores: Vec::new(),
            fs: FsState::default(),
            tape: TapeState::default(),
            indexes: HashMap::new(),
            loading_index: None,
            show_command: true,
            gens: Gens::default(),
        };
        let widgets = view::build(&root, &model, &sender);
        model.go_fs(glib::home_dir(), &sender, false);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: RwInput, sender: ComponentSender<Self>, root: &Self::Root) {
        match msg {
            RwInput::SetStatus(status) => {
                if let Some(s) = &status
                    && s.online
                    && s.at_eod
                    && let Some(n) = s.file_number.filter(|&n| n >= 0)
                {
                    self.eod_files = Some(n as u32);
                }
                if !status.as_ref().is_some_and(|s| s.online) {
                    self.eod_files = None;
                }
                self.status = status;
                self.gens.on_tape += 1;
            }
            RwInput::SetTapeInfo(info) => self.set_tape_info(info),
            RwInput::SetBusy(busy) => self.busy = busy,
            RwInput::JobFinished { job, outcome, lines } => {
                self.job_finished(job, outcome, lines, &sender)
            }

            RwInput::Drive(cmd) => {
                let _ = sender.output(RwOutput::RunDrive(cmd));
            }
            RwInput::Compression(on) => {
                // Ignore the switch following the drive's own state.
                if self.info.as_ref().and_then(|i| i.compression) != Some(on) {
                    let _ = sender.output(RwOutput::RunDrive(DriveCommand::Compression(on)));
                    if let Some(info) = &mut self.info {
                        info.compression = Some(on);
                    }
                }
            }
            RwInput::ShowTapeInfo => {
                if let Some(info) = &self.info {
                    dialogs::tape_info(root, info, &sender);
                }
            }
            RwInput::RefreshTapeInfo => {
                if let Some(sg) = &self.sg {
                    let _ = sender.output(RwOutput::Run(tape_info_job(sg)));
                }
            }
            RwInput::EditBarcode => {
                if let Some(info) = &self.info {
                    let existing: Vec<String> = catalogue::all_barcodes()
                        .into_iter()
                        .filter(|b| Some(b) != info.barcode.as_ref())
                        .collect();
                    dialogs::barcode(root, info, existing, &sender);
                }
            }
            RwInput::SetBarcode { barcode, label } => {
                if let (Some(sg), Some(serial)) = (&self.sg, self.serial()) {
                    let job = Job::new(
                        if barcode.is_empty() {
                            "Clear barcode".to_string()
                        } else {
                            format!("Set barcode {barcode}")
                        },
                        tape_info::barcode_script(sg, &barcode, &label),
                        JobKind::Barcode {
                            serial: serial.to_string(),
                            barcode,
                        },
                    );
                    let _ = sender.output(RwOutput::Run(job));
                }
            }
            RwInput::AskErase => dialogs::erase(root, &sender),
            RwInput::Erase { secure } => {
                let Some(serial) = self.serial() else {
                    return;
                };
                let Some(sg) = &self.sg else {
                    let _ = sender.output(RwOutput::Toast(
                        "Can't erase: the drive's SCSI generic device wasn't found".into(),
                    ));
                    return;
                };
                let job = Job::new(
                    if secure { "Secure erase" } else { "Erase tape" },
                    drive::erase_script(&self.device, sg, secure),
                    JobKind::Erase {
                        serial: serial.to_string(),
                    },
                );
                let _ = sender.output(RwOutput::Run(job));
                let _ = sender.output(RwOutput::RunDrive(DriveCommand::Status));
            }

            RwInput::OpenSession(file) => {
                self.mode = Mode::Read;
                self.gens.mode += 1;
                let known = self.meta.as_ref().and_then(|m| m.session(file)).is_some();
                if known {
                    self.go_tape(
                        Some(TapeLoc {
                            file,
                            dir: String::new(),
                        }),
                        &sender,
                        true,
                    );
                }
            }
            RwInput::ScanSession(file) => {
                if let Some(serial) = self.serial().map(str::to_string) {
                    let enc = self.settings.encryption();
                    let secret = match enc.map(|_| self.secret(true)) {
                        Some(Ok(s)) => s,
                        Some(Err(e)) => {
                            let _ = sender.output(RwOutput::Toast(e));
                            return;
                        }
                        None => None,
                    };
                    let script = pipeline::scan_script(
                        &self.device,
                        &self.settings,
                        file,
                        &catalogue::tape_dir(&serial),
                        enc,
                        secret.as_ref(),
                    );
                    let job = Job::new(
                        format!("Scan tape file {file}"),
                        script,
                        JobKind::Scan {
                            serial,
                            file,
                            encryption: enc,
                            block_size_kib: self.settings.block_size_kib,
                        },
                    );
                    let _ = sender.output(RwOutput::Run(job));
                }
            }
            RwInput::SetMode(mode) => {
                if self.mode != mode {
                    self.mode = mode;
                    self.gens.mode += 1;
                    self.gens.queue += 1;
                }
            }

            RwInput::FsGo(dir) => self.go_fs(dir, &sender, true),
            RwInput::FsBack => {
                if let Some(dir) = self.fs.back.pop() {
                    let cur = std::mem::take(&mut self.fs.dir);
                    self.fs.forward.push(cur);
                    self.go_fs(dir, &sender, false);
                }
            }
            RwInput::FsForward => {
                if let Some(dir) = self.fs.forward.pop() {
                    let cur = std::mem::take(&mut self.fs.dir);
                    self.fs.back.push(cur);
                    self.go_fs(dir, &sender, false);
                }
            }
            RwInput::FsUp => {
                if let Some(parent) = self.fs.dir.parent().map(PathBuf::from) {
                    self.go_fs(parent, &sender, true);
                }
            }
            RwInput::FsActivate(i) => {
                if let Some(e) = self.fs.entries.get(i).cloned() {
                    if e.is_dir {
                        self.go_fs(e.path, &sender, true);
                    } else {
                        self.add_writes(vec![(e.path, false)], &sender);
                    }
                }
            }
            RwInput::FsAddSelected(rows) => {
                let items = rows
                    .iter()
                    .filter_map(|&i| self.fs.entries.get(i))
                    .map(|e| (e.path.clone(), e.is_dir))
                    .collect();
                self.add_writes(items, &sender);
            }
            RwInput::AddPaths(paths) => {
                self.mode = Mode::Write;
                self.gens.mode += 1;
                let items = paths
                    .into_iter()
                    .map(|p| {
                        let dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
                        (p, dir)
                    })
                    .collect();
                self.add_writes(items, &sender);
            }

            RwInput::TapeBack => {
                if let Some(loc) = self.tape.back.pop() {
                    let cur = self.tape.loc.clone();
                    self.tape.forward.push(cur);
                    self.go_tape(loc, &sender, false);
                }
            }
            RwInput::TapeForward => {
                if let Some(loc) = self.tape.forward.pop() {
                    let cur = self.tape.loc.clone();
                    self.tape.back.push(cur);
                    self.go_tape(loc, &sender, false);
                }
            }
            RwInput::TapeUp => {
                let up = match &self.tape.loc {
                    None => return,
                    Some(l) if l.dir.is_empty() => None,
                    Some(l) => Some(TapeLoc {
                        file: l.file,
                        dir: l.dir.rsplit_once('/').map_or("", |(p, _)| p).to_string(),
                    }),
                };
                self.go_tape(up, &sender, true);
            }
            RwInput::TapeActivate(i) => {
                let Some(row) = self.rows_for_tape().into_iter().nth(i) else {
                    return;
                };
                match &row.target {
                    TapeTarget::Session(file) => {
                        if row.note.as_deref() == Some("No catalogue") {
                            let _ = sender.output(RwOutput::Toast(format!(
                                "Tape file {file} has no catalogue. Scan it from On This Tape."
                            )));
                        } else {
                            self.go_tape(
                                Some(TapeLoc {
                                    file: *file,
                                    dir: String::new(),
                                }),
                                &sender,
                                true,
                            );
                        }
                    }
                    TapeTarget::Node { file, node } if node.is_dir => {
                        self.go_tape(
                            Some(TapeLoc {
                                file: *file,
                                dir: node.path.clone(),
                            }),
                            &sender,
                            true,
                        );
                    }
                    TapeTarget::Node { .. } => self.add_restores(vec![row], &sender),
                }
            }
            RwInput::TapeAddSelected(rows) => {
                let all = self.rows_for_tape();
                let picked = rows
                    .iter()
                    .filter_map(|&i| all.get(i).cloned())
                    .filter(|r| r.note.as_deref() != Some("No catalogue"))
                    .collect();
                self.add_restores(picked, &sender);
            }

            RwInput::RemoveWrite(i) => {
                if i < self.writes.len() {
                    self.writes.remove(i);
                    self.gens.queue += 1;
                    self.gens.fs += 1;
                }
            }
            RwInput::RemoveRestore(i) => {
                if i < self.restores.len() {
                    self.restores.remove(i);
                    self.gens.queue += 1;
                    self.gens.tape += 1;
                }
            }
            RwInput::ClearQueue => {
                match self.mode {
                    Mode::Write => self.writes.clear(),
                    Mode::Read => self.restores.clear(),
                }
                self.gens.queue += 1;
                self.gens.fs += 1;
                self.gens.tape += 1;
            }
            RwInput::ChooseRestoreDir => dialogs::choose_folder(root, &self.settings.restore_to, &sender),
            RwInput::SetRestoreDir(dir) => {
                self.settings.restore_to = dir;
                self.settings.save();
            }

            RwInput::Setting(change) => {
                let s = &mut self.settings;
                let before = s.clone();
                match change {
                    SettingChange::BlockSize(v) => s.block_size_kib = v,
                    SettingChange::Verify(v) => s.verify = v,
                    SettingChange::Encrypt(v) => s.encrypt = v,
                    SettingChange::Method(v) => s.method = v,
                    SettingChange::Cipher(v) => s.cipher = v,
                    SettingChange::Buffer(v) => match self.mode {
                        Mode::Write => s.buffer_gib = v,
                        Mode::Read => s.restore_buffer_gib = v,
                    },
                    SettingChange::StartPct(v) => s.start_pct = v,
                    SettingChange::RefillPct(v) => s.refill_pct = v,
                    SettingChange::Lock(v) => s.lock_buffer = v,
                }
                if *s != before {
                    s.save();
                }
            }
            RwInput::Passphrase(p) => self.passphrase = p,
            RwInput::ChooseKeyFile => dialogs::choose_key_file(root, &sender),
            RwInput::SetKeyFile(path) => {
                self.settings.key_file = path;
                self.settings.save();
            }

            RwInput::Start => {
                let job = match self.mode {
                    Mode::Write => self.write_job(true),
                    Mode::Read => self.restore_job(true),
                };
                match job {
                    Ok(job) => {
                        match self.mode {
                            // Items come back if the write fails (SPEC §7).
                            Mode::Write => self.writes.clear(),
                            Mode::Read => self.restores.clear(),
                        }
                        self.gens.queue += 1;
                        self.gens.fs += 1;
                        self.gens.tape += 1;
                        let _ = sender.output(RwOutput::Run(job));
                    }
                    Err(why) => {
                        let _ = sender.output(RwOutput::Toast(why));
                    }
                }
            }
            RwInput::ToggleCommand => self.show_command = !self.show_command,
            RwInput::CopyCommand => {
                use relm4::gtk::prelude::*;
                root.clipboard().set_text(&self.command_text());
                let _ = sender.output(RwOutput::Toast("Command copied".into()));
            }
        }
    }

    fn update_cmd(&mut self, msg: RwCmd, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            RwCmd::Listed(dir, result) => {
                if dir != self.fs.dir {
                    return;
                }
                self.fs.loading = false;
                match result {
                    Ok((entries, total)) => {
                        self.fs.entries = entries;
                        self.fs.total = total;
                    }
                    Err(e) => {
                        self.fs.entries.clear();
                        self.fs.total = 0;
                        self.fs.error = Some(e);
                    }
                }
                self.gens.fs += 1;
            }
            RwCmd::Measured(path, size) => {
                if let Some(w) = self.writes.iter_mut().find(|w| w.path == path) {
                    w.size = Some(size);
                    self.gens.queue += 1;
                }
            }
            RwCmd::IndexLoaded(serial, file, idx) => {
                if self.loading_index == Some(file) {
                    self.loading_index = None;
                }
                if self.serial() == Some(serial.as_str()) {
                    self.indexes
                        .insert(file, Arc::new(idx.unwrap_or_default()));
                    self.gens.tape += 1;
                }
            }
        }
    }

    fn update_view(&self, widgets: &mut Widgets, sender: ComponentSender<Self>) {
        view::refresh(self, widgets, &sender);
    }
}

/// "Projects_2026" or "Projects_2026 + 2 more"
fn session_name(items: &[WriteItem]) -> String {
    let first = items
        .first()
        .and_then(|i| i.path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".into());
    match items.len() {
        0 | 1 => first,
        n => format!("{first} + {} more", n - 1),
    }
}

fn now_text() -> String {
    glib::DateTime::now_local()
        .and_then(|t| t.format("%Y-%m-%d %H:%M"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Write `text` to a file only the user can read.
fn write_private(dir: &std::path::Path, file: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?;
    f.write_all(text.as_bytes())
}
