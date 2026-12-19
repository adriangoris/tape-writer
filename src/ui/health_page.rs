//! Drive Health page: the drive's lifetime statistics, TapeAlert flags,
//! cleaning state and error counters (`crate::health`), laid out as cards
//! in two columns: Drive | TapeAlert, then Cleaning + Errors | Lifetime,
//! and the commands the check runs underneath.

use relm4::adw::prelude::*;
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

use crate::health::{
    self, Alert, ErrorCounters, HealthReport, Severity, Verdict, distance_text, hours_text,
    thousands,
};

/// Below this page width the cards stack into one column.
const TWO_COLUMN_MIN_SP: f64 = 720.0;

pub struct HealthPage {
    /// `/dev/sgN` for the drive, if one was found.
    sg: Option<String>,
    tape_device: String,
    /// Last good report and when it was read ("14:32").
    report: Option<(HealthReport, String)>,
    /// Why the last check failed, if it did.
    error: Option<String>,
    checking: bool,
    /// Bumped on each new report so the view rebuilds its rows only then.
    generation: u64,
}

#[derive(Debug)]
pub enum HealthInput {
    /// A check was queued.
    Checking,
    Finished(Result<HealthReport, String>),
    /// From the page's own buttons.
    Check,
}

#[derive(Debug)]
pub enum HealthOutput {
    Check,
}

pub struct HealthWidgets {
    stack: gtk::Stack,
    status: adw::StatusPage,
    check_button: gtk::Button,
    check_now: gtk::Button,
    drive_list: gtk::ListBox,
    banner: gtk::Box,
    banner_icon: gtk::Image,
    banner_title: gtk::Label,
    banner_subtitle: gtk::Label,
    alert_list: gtk::ListBox,
    cleaning: Card,
    errors: Card,
    lifetime: Card,
    rendered: u64,
}

impl SimpleComponent for HealthPage {
    /// (tape device, SCSI generic device)
    type Init = (String, Option<String>);
    type Input = HealthInput;
    type Output = HealthOutput;
    type Root = adw::BreakpointBin;
    type Widgets = HealthWidgets;

    fn init_root() -> adw::BreakpointBin {
        // Outside the scrolled window, so breakpoints see the visible size.
        adw::BreakpointBin::builder()
            .width_request(360)
            .height_request(300)
            .build()
    }

    fn init(
        (tape_device, sg): Self::Init,
        root: adw::BreakpointBin,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        root.set_child(Some(&stack));

        // Before the first check, or when it failed.
        let check_button = gtk::Button::builder()
            .label("Check Drive")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        let s = sender.clone();
        check_button.connect_clicked(move |_| s.input(HealthInput::Check));
        let status = adw::StatusPage::builder()
            .icon_name("drive-health-symbolic")
            .child(&check_button)
            .build();
        stack.add_named(&status, Some("status"));

        // The report.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            TWO_COLUMN_MIN_SP,
            adw::LengthUnit::Sp,
        ));
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();

        // Drive | TapeAlert.
        let drive_list = boxed_list();
        let drive = panel(&card_header("Drive", None));
        drive.append(&drive_list);

        let check_now = gtk::Button::with_label("Check Now");
        let s = sender.clone();
        check_now.connect_clicked(move |_| s.input(HealthInput::Check));
        let banner_icon = gtk::Image::builder()
            .pixel_size(20)
            .valign(gtk::Align::Center)
            .build();
        let banner_title = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["heading"])
            .build();
        let banner_subtitle = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption"])
            .build();
        let banner_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .build();
        banner_text.append(&banner_title);
        banner_text.append(&banner_subtitle);
        let banner = gtk::Box::builder()
            .spacing(12)
            .css_classes(["health-banner"])
            .build();
        banner.append(&banner_icon);
        banner.append(&banner_text);
        let alert_list = boxed_list();
        let tapealert = panel(&card_header("TapeAlert", Some(check_now.upcast_ref())));
        tapealert.append(&banner);
        tapealert.append(&alert_list);
        tapealert.append(&note(
            "The drive raises TapeAlert flags for problems such as read or write errors, \
             a worn tape, or \u{201c}clean now\u{201d}. Reading the flags clears them; \
             the job log in History keeps each check.",
        ));
        content.append(&two_columns(&drive, &tapealert, &narrow));

        // Cleaning and Errors | Lifetime.
        let cleaning = Card::new(
            "Cleaning",
            Some(
                "LTO drives clean themselves lightly and ask for a cleaning cartridge only \
                 when needed (TapeAlert \u{201c}clean now\u{201d}). Clean when asked, not on a \
                 schedule; each cleaning cartridge lasts about 50 uses.",
            ),
        );
        let errors = Card::new(
            "Errors",
            Some(
                "Hard errors are lifetime totals. Corrected errors are normal; uncorrected \
                 ones mean data could not be read or written.",
            ),
        );
        let lifetime = Card::new("Lifetime", None);
        let left = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        left.append(&cleaning.panel);
        left.append(&errors.panel);
        let right = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        right.append(&lifetime.panel);
        content.append(&two_columns(&left, &right, &narrow));

        // What the check runs.
        if let Some(sg) = &sg {
            let commands = panel(&card_header("Commands Used", None));
            commands.append(
                &gtk::Label::builder()
                    .label(health::script(sg))
                    .xalign(0.0)
                    .selectable(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(["terminal"])
                    .build(),
            );
            content.append(&commands);
        }

        let clamp = adw::Clamp::builder()
            .maximum_size(1400)
            .tightening_threshold(900)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .build();
        stack.add_named(&scroll, Some("report"));
        root.add_breakpoint(narrow);

        let model = HealthPage {
            sg,
            tape_device,
            report: None,
            error: None,
            checking: false,
            generation: 0,
        };
        let mut widgets = HealthWidgets {
            stack,
            status,
            check_button,
            check_now,
            drive_list,
            banner,
            banner_icon,
            banner_title,
            banner_subtitle,
            alert_list,
            cleaning,
            errors,
            lifetime,
            rendered: 0,
        };
        model.update_view(&mut widgets, sender);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: HealthInput, sender: ComponentSender<Self>) {
        match msg {
            HealthInput::Check => {
                if self.sg.is_some() && !self.checking {
                    let _ = sender.output(HealthOutput::Check);
                }
            }
            HealthInput::Checking => {
                self.checking = true;
                self.error = None;
            }
            HealthInput::Finished(result) => {
                self.checking = false;
                match result {
                    Ok(report) => {
                        let time = relm4::gtk::glib::DateTime::now_local()
                            .and_then(|t| t.format("%H:%M"))
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        self.report = Some((report, time));
                        self.generation += 1;
                    }
                    Err(why) => self.error = Some(why),
                }
            }
        }
    }

    fn update_view(&self, w: &mut HealthWidgets, _sender: ComponentSender<Self>) {
        let Some((report, time)) = &self.report else {
            self.show_status(w);
            w.stack.set_visible_child_name("status");
            return;
        };
        w.stack.set_visible_child_name("report");
        w.check_now.set_sensitive(!self.checking);
        w.check_now
            .set_label(if self.checking { "Checking…" } else { "Check Now" });
        if w.rendered == self.generation {
            return;
        }
        w.rendered = self.generation;

        // Drive.
        w.drive_list.remove_all();
        let rows = [
            ("Model", report.model()),
            ("Firmware", report.firmware.clone()),
            ("Serial number", report.serial.clone()),
            ("Tape device", Some(self.tape_device.clone())),
            ("SCSI generic device", self.sg.clone()),
        ];
        for (title, value) in rows {
            if let Some(value) = value {
                w.drive_list.append(&value_row(title, &value, true));
            }
        }
        if let Some(t) = report.temperature_c {
            w.drive_list
                .append(&value_row("Temperature", &format!("{t} °C"), false));
        }

        // TapeAlert.
        let alerts = report.alerts.iter().filter(|a| !a.is_cleaning()).count();
        let (icon, class, title) = match report.verdict() {
            Verdict::Healthy if report.tapealert_read => (
                "object-select-symbolic",
                "good",
                "No TapeAlert flags set".to_string(),
            ),
            Verdict::Healthy => (
                "dialog-question-symbolic",
                "unknown",
                "TapeAlert flags weren't read".to_string(),
            ),
            Verdict::NeedsCleaning => (
                "dialog-warning-symbolic",
                "warning",
                "The drive is asking for cleaning".to_string(),
            ),
            Verdict::Warning => (
                "dialog-warning-symbolic",
                "warning",
                plural(alerts, "warning", "warnings"),
            ),
            Verdict::Critical => (
                "dialog-error-symbolic",
                "critical",
                "The drive reported a problem".to_string(),
            ),
        };
        w.banner_icon.set_icon_name(Some(icon));
        w.banner.set_css_classes(&["health-banner", class]);
        w.banner_title.set_label(&title);
        w.banner_subtitle.set_label(&format!("Checked at {time}"));
        w.alert_list.remove_all();
        for a in &report.alerts {
            w.alert_list.append(&alert_row(a));
        }
        w.alert_list.set_visible(!report.alerts.is_empty());

        // Cleaning, Errors, Lifetime.
        let l = &report.lifetime;
        w.cleaning.set(&[
            (
                "Drive asking for cleaning",
                report
                    .cleaning_required
                    .map(|_| if report.needs_cleaning() { "Yes" } else { "No" }.to_string()),
            ),
            (
                "Tape motion since last cleaning",
                l.head_hours_since_cleaning.map(hours_text),
            ),
            ("Head cleanings", l.cleanings.map(thousands)),
        ]);
        w.errors.set(&[
            ("Hard read errors", l.hard_read_errors.map(thousands)),
            ("Hard write errors", l.hard_write_errors.map(thousands)),
            ("Read errors since reset", counters_text(&report.read_errors)),
            ("Write errors since reset", counters_text(&report.write_errors)),
        ]);
        w.lifetime.set(&[
            ("Power-on time", l.power_on_hours.map(hours_text)),
            ("Tape in motion", l.head_hours.map(hours_text)),
            ("Tape loads (all cartridges)", l.loads.map(thousands)),
            ("Tape passed over the heads", l.metres.map(distance_text)),
            ("Power cycles", l.power_cycles.map(thousands)),
        ]);
    }
}

impl HealthPage {
    fn show_status(&self, w: &HealthWidgets) {
        let (title, description, button) = if self.sg.is_none() {
            (
                "Drive Not Found",
                format!(
                    "No SCSI generic device was found for {}. Set TAPE_WRITER_SG to the drive's /dev/sgN.",
                    self.tape_device
                ),
                None,
            )
        } else if self.checking {
            (
                "Checking the Drive…",
                "Reading statistics from the drive.".to_string(),
                Some("Checking…"),
            )
        } else if let Some(why) = &self.error {
            ("Couldn't Read the Drive", why.clone(), Some("Try Again"))
        } else {
            (
                "Drive Health",
                "Reads the drive's lifetime statistics, TapeAlert flags and error counters. \
                 Nothing on the tape is read or changed."
                    .to_string(),
                Some("Check Drive"),
            )
        };
        w.status.set_title(title);
        w.status.set_description(Some(&description));
        w.check_button.set_visible(button.is_some());
        if let Some(label) = button {
            w.check_button.set_label(label);
        }
        w.check_button.set_sensitive(!self.checking);
    }
}

/// A card of "title … value" rows that is hidden when the drive reported
/// none of its values.
struct Card {
    panel: gtk::Box,
    list: gtk::ListBox,
}

impl Card {
    fn new(title: &str, footnote: Option<&str>) -> Self {
        let list = boxed_list();
        let panel = panel(&card_header(title, None));
        panel.append(&list);
        if let Some(text) = footnote {
            panel.append(&note(text));
        }
        Self { panel, list }
    }

    fn set(&self, rows: &[(&str, Option<String>)]) {
        self.list.remove_all();
        let mut any = false;
        for (title, value) in rows {
            if let Some(value) = value {
                self.list.append(&value_row(title, value, false));
                any = true;
            }
        }
        self.panel.set_visible(any);
    }
}

/// A raised card around one section.
fn panel(header: &gtk::Box) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .css_classes(["card", "panel"])
        .build();
    b.append(header);
    b
}

/// A card's bold title, with an optional button on the right.
fn card_header(title: &str, suffix: Option<&gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::builder().spacing(12).build();
    b.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .css_classes(["heading"])
            .build(),
    );
    if let Some(suffix) = suffix {
        suffix.set_valign(gtk::Align::Center);
        b.append(suffix);
    }
    b
}

/// Two equal columns that stack when the window is narrow.
fn two_columns(left: &gtk::Box, right: &gtk::Box, narrow: &adw::Breakpoint) -> gtk::Box {
    let row = gtk::Box::builder().spacing(18).homogeneous(true).build();
    left.set_hexpand(true);
    right.set_hexpand(true);
    row.append(left);
    row.append(right);
    narrow.add_setter(&row, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    narrow.add_setter(&row, "homogeneous", Some(&false.to_value()));
    row
}

fn boxed_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::Start)
        .css_classes(["boxed-list"])
        .build()
}

fn note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build()
}

fn value_row(title: &str, value: &str, monospace: bool) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .title_selectable(false)
        .use_markup(false)
        .build();
    row.add_suffix(
        &gtk::Label::builder()
            .label(value)
            .selectable(true)
            .xalign(1.0)
            .css_classes([if monospace { "monospace" } else { "numeric" }])
            .build(),
    );
    row
}

fn alert_row(a: &Alert) -> adw::ActionRow {
    let (icon, class, level) = match a.severity {
        Severity::Critical => ("dialog-error-symbolic", "health-critical", "Critical"),
        Severity::Warning => ("dialog-warning-symbolic", "health-warning", "Warning"),
        Severity::Info => ("dialog-information-symbolic", "dim-label", "Information"),
    };
    let row = adw::ActionRow::builder()
        .title(&a.name)
        .use_markup(false)
        .subtitle(match a.advice() {
            Some(advice) => format!("{level}. {advice}"),
            None => level.to_string(),
        })
        .build();
    row.add_prefix(
        &gtk::Image::builder()
            .icon_name(icon)
            .css_classes([class])
            .build(),
    );
    row
}

fn counters_text(c: &ErrorCounters) -> Option<String> {
    match (c.corrected, c.uncorrected) {
        (None, None) => None,
        (corrected, uncorrected) => Some(format!(
            "{} corrected, {} uncorrected",
            corrected.map(thousands).unwrap_or_else(|| "?".into()),
            uncorrected.map(thousands).unwrap_or_else(|| "?".into()),
        )),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}
