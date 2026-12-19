//! Drive Health page: the drive's lifetime statistics, TapeAlert flags,
//! cleaning state and error counters (`crate::health`).

use relm4::adw::prelude::*;
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

use crate::health::{
    Alert, ErrorCounters, HealthReport, Severity, Verdict, distance_text, hours_text, thousands,
};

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
    summary: adw::PreferencesGroup,
    refresh: gtk::Button,
    verdict_row: adw::ActionRow,
    verdict_icon: gtk::Image,
    page: adw::PreferencesPage,
    groups: Vec<adw::PreferencesGroup>,
    rendered: u64,
}

impl SimpleComponent for HealthPage {
    /// (tape device, SCSI generic device)
    type Init = (String, Option<String>);
    type Input = HealthInput;
    type Output = HealthOutput;
    type Root = gtk::Stack;
    type Widgets = HealthWidgets;

    fn init_root() -> gtk::Stack {
        gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build()
    }

    fn init(
        (tape_device, sg): Self::Init,
        stack: gtk::Stack,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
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
        let refresh = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Check Again")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let s = sender.clone();
        refresh.connect_clicked(move |_| s.input(HealthInput::Check));
        let verdict_icon = gtk::Image::builder().pixel_size(32).build();
        let verdict_row = adw::ActionRow::new();
        verdict_row.add_prefix(&verdict_icon);
        let summary = adw::PreferencesGroup::new();
        summary.set_header_suffix(Some(&refresh));
        summary.add(&verdict_row);
        let page = adw::PreferencesPage::new();
        page.add(&summary);
        stack.add_named(&page, Some("report"));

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
            summary,
            refresh,
            verdict_row,
            verdict_icon,
            page,
            groups: Vec::new(),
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
        w.refresh.set_sensitive(!self.checking);
        w.refresh.set_tooltip_text(Some(if self.checking {
            "Checking…"
        } else {
            "Check Again"
        }));
        if w.rendered == self.generation {
            return;
        }
        w.rendered = self.generation;

        // Summary.
        w.summary
            .set_title(&report.model().unwrap_or_else(|| "Tape drive".into()));
        let mut about = Vec::new();
        if let Some(f) = &report.firmware {
            about.push(format!("Firmware {f}"));
        }
        if let Some(s) = &report.serial {
            about.push(format!("Serial {s}"));
        }
        if let Some(sg) = &self.sg {
            about.push(sg.clone());
        }
        w.summary.set_description(Some(&about.join(" · ")));

        let alerts = report.alerts.iter().filter(|a| !a.is_cleaning()).count();
        let (icon, class, title, detail) = match report.verdict() {
            Verdict::Healthy => (
                "object-select-symbolic",
                "health-good",
                "No problems reported".to_string(),
                "No TapeAlert flags set".to_string(),
            ),
            Verdict::NeedsCleaning => (
                "dialog-warning-symbolic",
                "health-warning",
                "Cleaning needed".to_string(),
                "Load a cleaning cartridge".to_string(),
            ),
            Verdict::Warning => (
                "dialog-warning-symbolic",
                "health-warning",
                plural(alerts, "warning", "warnings"),
                "See TapeAlert below".to_string(),
            ),
            Verdict::Critical => (
                "dialog-error-symbolic",
                "health-critical",
                "The drive reported a problem".to_string(),
                "See TapeAlert below".to_string(),
            ),
        };
        w.verdict_icon.set_icon_name(Some(icon));
        w.verdict_icon.set_css_classes(&[class]);
        w.verdict_row.set_title(&title);
        w.verdict_row
            .set_subtitle(&format!("{detail} · Checked at {time}"));

        // The rest is rebuilt.
        for g in w.groups.drain(..) {
            w.page.remove(&g);
        }
        w.groups = report_groups(report);
        for g in &w.groups {
            w.page.add(g);
        }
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

fn report_groups(r: &HealthReport) -> Vec<adw::PreferencesGroup> {
    let mut groups = Vec::new();

    if !r.alerts.is_empty() {
        let g = group(
            "TapeAlert",
            "Flags the drive set since the last check. Reading them clears them; the job log keeps each check.",
        );
        for a in &r.alerts {
            g.add(&alert_row(a));
        }
        groups.push(g);
    }

    let l = &r.lifetime;
    let mut g = Group::new("Cleaning", "");
    g.value(
        "Cleaning needed",
        r.cleaning_required
            .map(|_| if r.needs_cleaning() { "Yes" } else { "No" }.to_string()),
    );
    g.value(
        "Tape motion since last cleaning",
        l.head_hours_since_cleaning.map(hours_text),
    );
    g.value("Cleanings", l.cleanings.map(thousands));
    g.push_to(&mut groups);

    let mut g = Group::new("Lifetime", "");
    g.value("Powered on", l.power_on_hours.map(hours_text));
    g.value("Tape in motion", l.head_hours.map(hours_text));
    g.value("Tape loads", l.loads.map(thousands));
    g.value("Tape passed over the heads", l.metres.map(distance_text));
    g.value("Power cycles", l.power_cycles.map(thousands));
    g.value("Temperature now", r.temperature_c.map(|t| format!("{t} °C")));
    g.push_to(&mut groups);

    let mut g = Group::new(
        "Errors",
        "Hard errors are lifetime totals. Corrected errors are normal; uncorrected ones mean data could not be read or written.",
    );
    g.value("Hard read errors", l.hard_read_errors.map(thousands));
    g.value("Hard write errors", l.hard_write_errors.map(thousands));
    g.value("Read errors since reset", counters_text(&r.read_errors));
    g.value("Write errors since reset", counters_text(&r.write_errors));
    g.push_to(&mut groups);

    groups
}

fn group(title: &str, description: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if !description.is_empty() {
        g.set_description(Some(description));
    }
    g
}

/// A group of "title … value" rows that is shown only if it has any.
struct Group {
    group: adw::PreferencesGroup,
    rows: usize,
}

impl Group {
    fn new(title: &str, description: &str) -> Self {
        Self {
            group: group(title, description),
            rows: 0,
        }
    }

    /// Adds a row, unless the drive didn't report the value.
    fn value(&mut self, title: &str, value: Option<String>) {
        let Some(value) = value else { return };
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(
            &gtk::Label::builder()
                .label(value)
                .css_classes(["numeric"])
                .build(),
        );
        self.group.add(&row);
        self.rows += 1;
    }

    fn push_to(self, groups: &mut Vec<adw::PreferencesGroup>) {
        if self.rows > 0 {
            groups.push(self.group);
        }
    }
}

fn alert_row(a: &Alert) -> adw::ActionRow {
    let (icon, class, level) = match a.severity {
        Severity::Critical => ("dialog-error-symbolic", "health-critical", "Critical"),
        Severity::Warning => ("dialog-warning-symbolic", "health-warning", "Warning"),
        Severity::Info => ("dialog-information-symbolic", "dim-label", "Information"),
    };
    let row = adw::ActionRow::builder()
        .title(&a.name)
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
