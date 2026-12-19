//! Main window: GNOME Settings-style sidebar + content (SPEC §5).

use relm4::actions::{RelmAction, RelmActionGroup};
use relm4::adw::prelude::*;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, SimpleComponent,
    adw, gtk,
};

use crate::config;
use crate::drive::{DriveCommand, DriveStatus, parse_mt_status};
use crate::health;
use crate::history;
use crate::jobs::{Job, JobId, JobKind, Outcome};
use crate::tape_info::{self, TapeInfo};
use crate::ui::read_write::{ReadWritePage, RwInput, RwOutput, tape_info_job};
use crate::ui::health_page::{HealthInput, HealthOutput, HealthPage};
use crate::ui::history_page::{HistoryInput, HistoryOutput, HistoryPage};
use crate::ui::jobs_bar::{JobsBar, JobsInput, JobsOutput};
use crate::ui::pages::{self, Page};

pub struct App {
    device: String,
    page: Page,
    drive: Option<DriveStatus>,
    /// Cartridge memory of the loaded tape.
    tape: Option<TapeInfo>,
    busy: bool,
    drive_page: Controller<ReadWritePage>,
    /// SCSI generic device for the drive (`/dev/sgN`), for sg3-utils.
    sg_device: Option<String>,
    health_page: Controller<HealthPage>,
    /// Whether a health check has been queued since startup.
    health_requested: bool,
    history_page: Controller<HistoryPage>,
    /// The tape in the drive when each queued job was submitted, for History.
    job_tapes: std::collections::HashMap<JobId, String>,
    jobs: Controller<JobsBar>,
    toasts: adw::ToastOverlay,
}

#[derive(Debug)]
pub enum Msg {
    Navigate(Page),
    RunDrive(DriveCommand),
    Run(Job),
    Toast(String),
    CheckHealth,
    JobFinished {
        job: Job,
        outcome: Outcome,
        lines: Vec<String>,
        started: i64,
    },
    Busy(bool),
}

relm4::new_action_group!(WindowActions, "win");
relm4::new_stateless_action!(AboutAction, WindowActions, "about");

impl App {
    fn drive_title(&self) -> String {
        match &self.drive {
            Some(s) if s.online => self
                .tape
                .as_ref()
                .and_then(|t| t.name())
                .or(s.media_name())
                .unwrap_or("Tape")
                .to_string(),
            Some(_) => "No tape".into(),
            None => "Drive".into(),
        }
    }

    fn drive_subtitle(&self) -> &'static str {
        match (&self.drive, self.busy) {
            (_, true) => "Busy",
            (Some(s), _) if s.online => "In drive",
            (Some(_), _) => "Drive is empty",
            (None, _) => "Status unknown",
        }
    }

    fn drive_icon_class(&self) -> &'static str {
        match (&self.drive, self.busy) {
            (_, true) => "busy",
            (Some(s), _) if s.online => "loaded",
            _ => "empty",
        }
    }

    fn set_tape(&mut self, info: Option<TapeInfo>) {
        self.tape = info.clone();
        self.drive_page.emit(RwInput::SetTapeInfo(info));
    }

    /// Barcode or serial of the tape in the drive.
    fn tape_label(&self) -> Option<String> {
        self.tape.as_ref().and_then(|t| t.name()).map(str::to_string)
    }

    /// Queue a job, noting which tape it was for.
    fn submit(&mut self, job: Job, tape: Option<String>) {
        if let Some(tape) = tape {
            self.job_tapes.insert(job.id, tape);
        }
        self.jobs.emit(JobsInput::Enqueue(job));
    }

    fn check_health(&mut self) {
        let Some(sg) = self.sg_device.clone() else { return };
        self.health_requested = true;
        self.submit(Job::health(&sg), None);
        self.health_page.emit(HealthInput::Checking);
    }

    fn enqueue(&mut self, cmd: DriveCommand, tape: Option<String>) {
        let job = Job::drive(cmd, &self.device);
        self.submit(job, tape);
    }
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = ();
    type Input = Msg;
    type Output = ();

    view! {
        #[root]
        main_window = adw::ApplicationWindow {
            set_title: Some("Tape Writer"),
            // Width is set in init(), from the text scale.
            set_height_request: MIN_HEIGHT,

            #[name(split_view)]
            adw::NavigationSplitView {
                set_min_sidebar_width: 200.0,
                set_max_sidebar_width: 260.0,

                #[wrap(Some)]
                set_sidebar = &adw::NavigationPage {
                    set_title: "Tape Writer",

                    #[wrap(Some)]
                    set_child = &adw::ToolbarView {
                        add_top_bar = &adw::HeaderBar {
                            pack_end = &gtk::MenuButton {
                                set_icon_name: "open-menu-symbolic",
                                set_tooltip_text: Some("Main Menu"),
                                set_primary: true,
                                set_menu_model: Some(&main_menu),
                            },
                        },

                        #[wrap(Some)]
                        set_content = &gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,

                            // Tape in the drive, like the device row at the top of Settings.
                            gtk::Box {
                                add_css_class: "drive-status",
                                set_spacing: 12,

                                gtk::Image {
                                    set_icon_name: Some("tape-cartridge-symbolic"),
                                    set_pixel_size: 32,
                                    #[watch]
                                    set_css_classes: &[model.drive_icon_class()],
                                },
                                gtk::Box {
                                    set_orientation: gtk::Orientation::Vertical,
                                    set_valign: gtk::Align::Center,
                                    gtk::Label {
                                        add_css_class: "title",
                                        set_xalign: 0.0,
                                        set_ellipsize: gtk::pango::EllipsizeMode::End,
                                        #[watch]
                                        set_label: &model.drive_title(),
                                    },
                                    gtk::Label {
                                        add_css_class: "caption",
                                        add_css_class: "dim-label",
                                        set_xalign: 0.0,
                                        #[watch]
                                        set_label: model.drive_subtitle(),
                                    },
                                },
                            },

                            gtk::ScrolledWindow {
                                set_vexpand: true,
                                set_hscrollbar_policy: gtk::PolicyType::Never,

                                #[name(sidebar_list)]
                                gtk::ListBox {
                                    add_css_class: "navigation-sidebar",
                                    connect_row_selected[sender] => move |_, row| {
                                        if let Some(page) = row.and_then(|r| Page::from_index(r.index())) {
                                            sender.input(Msg::Navigate(page));
                                        }
                                    },
                                },
                            },
                        },
                    },
                },

                #[wrap(Some)]
                set_content = &adw::NavigationPage {
                    #[watch]
                    set_title: model.page.title(),

                    #[wrap(Some)]
                    set_child = &adw::ToolbarView {
                        add_top_bar = &adw::HeaderBar {
                            #[wrap(Some)]
                            set_title_widget = &adw::WindowTitle {
                                #[watch]
                                set_title: model.page.title(),
                                set_subtitle: &model.device,
                            },
                        },
                        add_top_bar: model.jobs.widget(),

                        #[wrap(Some)]
                        set_content = &model.toasts.clone() -> adw::ToastOverlay {
                            #[wrap(Some)]
                            #[local_ref]
                            set_child = stack -> gtk::Stack {
                                set_transition_type: gtk::StackTransitionType::Crossfade,
                                #[watch]
                                set_visible_child_name: model.page.name(),
                            },
                        },
                    },
                },
            },

            add_breakpoint = with_collapse(
                adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                    adw::BreakpointConditionLengthType::MaxWidth,
                    600.0,
                    adw::LengthUnit::Sp,
                )),
                &split_view,
            ),
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let device = config::tape_device();

        let sg_device = health::sg_device(&device);
        let drive_page = ReadWritePage::builder()
            .launch((device.clone(), sg_device.clone()))
            .forward(sender.input_sender(), |out| match out {
                RwOutput::RunDrive(cmd) => Msg::RunDrive(cmd),
                RwOutput::Run(job) => Msg::Run(job),
                RwOutput::Toast(text) => Msg::Toast(text),
            });
        let health_page = HealthPage::builder()
            .launch((device.clone(), sg_device.clone()))
            .forward(sender.input_sender(), |out| match out {
                HealthOutput::Check => Msg::CheckHealth,
            });
        let jobs = JobsBar::builder().launch(config::runner_mode()).forward(
            sender.input_sender(),
            |out| match out {
                JobsOutput::Finished {
                    job,
                    outcome,
                    lines,
                    started,
                } => Msg::JobFinished {
                    job,
                    outcome,
                    lines,
                    started,
                },
                JobsOutput::Busy(busy) => Msg::Busy(busy),
            },
        );

        let history_page = HistoryPage::builder().launch(()).forward(
            sender.input_sender(),
            |out| match out {
                HistoryOutput::Toast(text) => Msg::Toast(text),
            },
        );

        // Pages. Added before the view is built so the stack can switch to them.
        let stack = &gtk::Stack::new();
        stack.add_named(drive_page.widget(), Some(Page::ReadWrite.name()));
        stack.add_named(health_page.widget(), Some(Page::DriveHealth.name()));
        stack.add_named(history_page.widget(), Some(Page::History.name()));
        for page in Page::ALL
            .into_iter()
            .filter(|p| !matches!(p, Page::ReadWrite | Page::DriveHealth | Page::History))
        {
            stack.add_named(&pages::placeholder(page), Some(page.name()));
        }

        let main_menu = gtk::gio::Menu::new();
        main_menu.append(Some("About Tape Writer"), Some("win.about"));

        let model = App {
            device,
            page: Page::ReadWrite,
            drive: None,
            tape: None,
            busy: false,
            drive_page,
            sg_device,
            health_page,
            health_requested: false,
            history_page,
            job_tapes: Default::default(),
            jobs,
            toasts: adw::ToastOverlay::new(),
        };
        let widgets = view_output!();
        let (min_width, default_width) = window_widths();
        widgets.main_window.set_width_request(min_width);
        widgets.main_window.set_default_size(default_width, DEFAULT_HEIGHT);

        // Sidebar rows, grouped by separators.
        for page in Page::ALL {
            widgets.sidebar_list.append(&sidebar_row(page));
        }
        widgets.sidebar_list.set_header_func(|row, _before| {
            let starts = Page::from_index(row.index()).is_some_and(Page::starts_group);
            row.set_header(
                starts
                    .then(|| gtk::Separator::new(gtk::Orientation::Horizontal))
                    .as_ref(),
            );
        });
        widgets
            .sidebar_list
            .select_row(widgets.sidebar_list.row_at_index(0).as_ref());
        // On narrow windows the split view collapses; a click opens the page.
        let split_view = widgets.split_view.clone();
        widgets
            .sidebar_list
            .connect_row_activated(move |_, _| split_view.set_show_content(true));

        // Main menu actions.
        let window = widgets.main_window.clone();
        let about: RelmAction<AboutAction> = RelmAction::new_stateless(move |_| {
            adw::AboutDialog::builder()
                .application_name("Tape Writer")
                .application_icon("tape-cartridge-symbolic")
                .version(env!("CARGO_PKG_VERSION"))
                .comments("Write directories to LTO tape and restore them.")
                .build()
                .present(Some(&window));
        });
        let mut group = RelmActionGroup::<WindowActions>::new();
        group.add_action(about);
        group.register_for_widget(&widgets.main_window);

        if let Some(dir) = std::env::var_os("TAPE_WRITER_SCREENSHOTS") {
            crate::ui::screenshots::run(
                dir.into(),
                widgets.main_window.clone(),
                widgets.sidebar_list.clone(),
                model.drive_page.sender().clone(),
            );
        }

        // Read the drive once at startup.
        let mut model = model;
        model.enqueue(DriveCommand::Status, None);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Msg, _sender: ComponentSender<Self>) {
        match msg {
            Msg::Navigate(page) => {
                self.page = page;
                // Check the drive the first time its page is opened.
                if page == Page::DriveHealth && !self.health_requested {
                    self.check_health();
                }
            }
            Msg::CheckHealth => self.check_health(),
            Msg::RunDrive(cmd) => {
                let tape = self.tape_label();
                if matches!(cmd, DriveCommand::Load | DriveCommand::Eject) {
                    self.set_tape(None);
                }
                self.enqueue(cmd, tape);
                if cmd.changes_position() {
                    self.enqueue(DriveCommand::Status, None);
                }
            }
            Msg::Run(job) => {
                let tape = self.tape_label();
                self.submit(job, tape);
            }
            Msg::Toast(text) => self.toasts.add_toast(adw::Toast::new(&text)),
            Msg::JobFinished {
                job,
                outcome,
                lines,
                started,
            } => {
                let tape = self.job_tapes.remove(&job.id);
                if let Some(entry) = history::Entry::from_job(
                    &job,
                    &outcome,
                    &lines,
                    tape,
                    started,
                    history::now_unix(),
                ) {
                    self.history_page.emit(HistoryInput::Add(entry));
                }
                match &job.kind {
                    JobKind::Drive(DriveCommand::Status) => {
                        self.drive = outcome
                            .success()
                            .then(|| parse_mt_status(&lines.join("\n")));
                        self.drive_page
                            .emit(RwInput::SetStatus(self.drive.clone()));
                        let online = self.drive.as_ref().is_some_and(|d| d.online);
                        if !online {
                            self.set_tape(None);
                        } else if self.tape.is_none()
                            && let Some(sg) = &self.sg_device
                        {
                            // A tape we haven't read yet: read its cartridge memory.
                            self.jobs.emit(JobsInput::Enqueue(tape_info_job(sg)));
                        }
                    }
                    JobKind::Drive(_) => {}
                    JobKind::Health => {
                        let result = health_result(&outcome, &lines);
                        self.health_page.emit(HealthInput::Finished(result));
                    }
                    JobKind::TapeInfo => {
                        let info = tape_info::parse(&lines.join("\n"));
                        if outcome.success() || info.serial.is_some() {
                            self.set_tape(Some(info));
                        }
                    }
                    _ => {
                        self.drive_page.emit(RwInput::JobFinished {
                            job: job.clone(),
                            outcome: outcome.clone(),
                            lines,
                        });
                    }
                }
                if !outcome.success() && outcome != Outcome::Cancelled {
                    let toast = adw::Toast::builder()
                        .title(format!("{}: {}", job.title, outcome.describe()))
                        .button_label("Console")
                        .build();
                    let jobs = self.jobs.sender().clone();
                    toast.connect_button_clicked(move |_| jobs.emit(JobsInput::ShowConsole));
                    self.toasts.add_toast(toast);
                }
            }
            Msg::Busy(busy) => {
                self.busy = busy;
                self.drive_page.emit(RwInput::SetBusy(busy));
            }
        }
    }
}

/// The report from a finished health check, or why there is none.
fn health_result(outcome: &Outcome, lines: &[String]) -> Result<health::HealthReport, String> {
    if *outcome == Outcome::Cancelled {
        return Err("The check was cancelled.".into());
    }
    let report = health::parse(&lines.join("\n"));
    if !report.is_empty() {
        return Ok(report);
    }
    Err(match (outcome, &report.error) {
        (Outcome::Exited(127), _) => {
            "sg3-utils isn't installed. Install it with: sudo apt install sg3-utils".into()
        }
        (_, Some(e)) if e.contains("Permission denied") => {
            "No permission to open the drive. Add yourself to the tape group, then log out and back in.".into()
        }
        (_, Some(e)) => e.clone(),
        _ => outcome.describe(),
    })
}

fn sidebar_row(page: Page) -> gtk::ListBoxRow {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.append(&gtk::Image::from_icon_name(page.icon()));
    let label = gtk::Label::builder()
        .label(page.title())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    content.append(&label);
    // TODO: a `.nav-count` label here for the number of tapes in the Library.
    gtk::ListBoxRow::builder().child(&content).build()
}

/// Room the sidebar takes: its widest, plus its border and some slack.
const SIDEBAR_PX: f64 = 260.0 + 20.0;
const MIN_HEIGHT: i32 = 720;
const DEFAULT_HEIGHT: i32 = 1000;
const DEFAULT_WIDTH: i32 = 1560;

/// The narrowest window that keeps Read & Write in two columns, and the
/// width it opens at. The page's breakpoint is in sp, which grow with
/// the text scaling setting, so scale with it.
fn window_widths() -> (i32, i32) {
    let text_scale = gtk::Settings::default()
        .map(|s| s.gtk_xft_dpi())
        .filter(|&dpi| dpi > 0)
        .map_or(1.0, |dpi| dpi as f64 / 1024.0 / 96.0);
    let min = (SIDEBAR_PX + crate::ui::read_write::view::TWO_COLUMN_MIN_SP * text_scale).ceil() as i32;
    (min, DEFAULT_WIDTH.max(min + 200))
}

fn with_collapse(bp: adw::Breakpoint, split_view: &adw::NavigationSplitView) -> adw::Breakpoint {
    bp.add_setter(split_view, "collapsed", Some(&true.to_value()));
    bp
}
