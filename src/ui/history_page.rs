//! History page: every finished job, with filters, search and the saved
//! console output of each (SPEC §4.2, §8).

use relm4::adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};

use crate::history::{self, Entry, Filter, History, Status};

/// Lines shown in a finished job's console; the log keeps the rest.
const CONSOLE_MAX_LINES: usize = 5000;

// Column widths, shared by the header and the rows.
const WHEN_W: i32 = 130;
const TAPE_W: i32 = 100;
const SIZE_W: i32 = 80;
const TOOK_W: i32 = 80;
const CONSOLE_W: i32 = 84;
const BADGE_W: i32 = 18;

pub struct HistoryPage {
    history: History,
    filter: Filter,
    query: String,
    /// Bumped when the shown rows change, so the list is rebuilt only then.
    generation: u64,
}

#[derive(Debug)]
pub enum HistoryInput {
    /// A job finished.
    Add(Entry),
    Filter(Filter),
    Query(String),
    /// Show the console output of the job with this id.
    Console(u64),
}

#[derive(Debug)]
pub enum HistoryOutput {
    Toast(String),
}

#[derive(Debug)]
pub enum HistoryCmd {
    /// A job log was read: (job id, console lines and total line count).
    LogRead(u64, Result<(Vec<String>, usize), String>),
}

pub struct HistoryWidgets {
    stack: gtk::Stack,
    count: gtk::Label,
    list: gtk::ListBox,
    list_stack: gtk::Stack,
    rendered: u64,
}

impl HistoryPage {
    fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.history
            .entries
            .iter()
            .filter(|e| e.matches(self.filter, &self.query))
    }

    fn count_text(&self) -> String {
        let n = self.history.entries.len();
        let jobs = if n == 1 { "1 job".into() } else { format!("{n} jobs") };
        match self.history.problems() {
            0 => jobs,
            p => format!("{jobs} · {p} with problems"),
        }
    }
}

impl Component for HistoryPage {
    type Init = ();
    type Input = HistoryInput;
    type Output = HistoryOutput;
    type CommandOutput = HistoryCmd;
    type Root = gtk::Stack;
    type Widgets = HistoryWidgets;

    fn init_root() -> gtk::Stack {
        gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build()
    }

    fn init(_: (), stack: gtk::Stack, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        // Nothing has run yet.
        let empty = adw::StatusPage::builder()
            .icon_name("document-open-recent-symbolic")
            .title("No Jobs Yet")
            .description(
                "Writes, restores, scans and drive commands show up here when they finish, \
                 with their console output.",
            )
            .build();
        stack.add_named(&empty, Some("empty"));

        // Count, filters and search over the table.
        let count = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["dim-label"])
            .build();
        let filters = gtk::Box::builder()
            .css_classes(["linked"])
            .valign(gtk::Align::Center)
            .build();
        let mut first: Option<gtk::ToggleButton> = None;
        for f in Filter::ALL {
            let b = gtk::ToggleButton::builder()
                .label(f.label())
                .active(f == Filter::All)
                .build();
            if let Some(g) = &first {
                b.set_group(Some(g));
            } else {
                first = Some(b.clone());
            }
            let s = sender.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    s.input(HistoryInput::Filter(f));
                }
            });
            filters.append(&b);
        }
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search jobs")
            .width_request(220)
            .valign(gtk::Align::Center)
            .build();
        let s = sender.clone();
        search.connect_search_changed(move |e| s.input(HistoryInput::Query(e.text().to_string())));
        let bar = gtk::Box::builder().spacing(12).build();
        bar.append(&count);
        bar.append(&filters);
        bar.append(&search);

        // The table.
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["history-list"])
            .build();
        let s = sender.clone();
        list.connect_row_activated(move |_, row| {
            if let Ok(id) = row.widget_name().parse() {
                s.input(HistoryInput::Console(id));
            }
        });
        let no_match = adw::StatusPage::builder()
            .icon_name("edit-find-symbolic")
            .title("No Jobs Match")
            .description("Try another filter or search.")
            .css_classes(["compact"])
            .build();
        let list_stack = gtk::Stack::new();
        list_stack.add_named(&list, Some("rows"));
        list_stack.add_named(&no_match, Some("none"));

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card", "history-card"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        card.append(&header_row());
        card.append(&list_stack);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(12)
            .margin_end(12)
            .build();
        content.append(&bar);
        content.append(&card);
        let clamp = adw::Clamp::builder()
            .maximum_size(1400)
            .tightening_threshold(900)
            .child(&content)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .build();
        stack.add_named(&scroll, Some("history"));

        let model = HistoryPage {
            history: History::load(),
            filter: Filter::All,
            query: String::new(),
            generation: 1,
        };
        let mut widgets = HistoryWidgets {
            stack,
            count,
            list,
            list_stack,
            rendered: 0,
        };
        model.update_view(&mut widgets, sender);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: HistoryInput, sender: ComponentSender<Self>, _root: &gtk::Stack) {
        match msg {
            HistoryInput::Add(entry) => {
                self.history.add(entry);
                self.generation += 1;
                if let Err(e) = self.history.save() {
                    let _ = sender.output(HistoryOutput::Toast(format!(
                        "Couldn't save the job history: {e}"
                    )));
                }
            }
            HistoryInput::Filter(f) => {
                if self.filter != f {
                    self.filter = f;
                    self.generation += 1;
                }
            }
            HistoryInput::Query(q) => {
                if self.query != q {
                    self.query = q;
                    self.generation += 1;
                }
            }
            HistoryInput::Console(id) => {
                let Some(entry) = self.history.entries.iter().find(|e| e.id == id) else {
                    return;
                };
                let path = entry.log_path();
                sender.oneshot_command(async move {
                    let result = tokio::fs::read(&path)
                        .await
                        .map(|bytes| {
                            history::console_lines(
                                &String::from_utf8_lossy(&bytes),
                                CONSOLE_MAX_LINES,
                            )
                        })
                        .map_err(|e| format!("Couldn't read {}: {e}", path.display()));
                    HistoryCmd::LogRead(id, result)
                });
            }
        }
    }

    fn update_cmd(&mut self, msg: HistoryCmd, sender: ComponentSender<Self>, root: &gtk::Stack) {
        let HistoryCmd::LogRead(id, result) = msg;
        let Some(entry) = self.history.entries.iter().find(|e| e.id == id) else {
            return;
        };
        match result {
            Ok((lines, total)) => console_dialog(entry, &lines, total, root, &sender),
            Err(why) => {
                let _ = sender.output(HistoryOutput::Toast(why));
            }
        }
    }

    fn update_view(&self, w: &mut HistoryWidgets, _sender: ComponentSender<Self>) {
        w.stack.set_visible_child_name(if self.history.entries.is_empty() {
            "empty"
        } else {
            "history"
        });
        w.count.set_label(&self.count_text());
        if w.rendered == self.generation {
            return;
        }
        w.rendered = self.generation;

        w.list.remove_all();
        let now = gtk::glib::DateTime::now_local().ok();
        let mut any = false;
        for entry in self.shown() {
            any = true;
            let when = now
                .as_ref()
                .map_or_else(String::new, |n| history::when_text(entry.finished, n));
            w.list.append(&entry_row(entry, &when));
        }
        w.list_stack
            .set_visible_child_name(if any { "rows" } else { "none" });
    }
}

fn header_row() -> gtk::Box {
    let head = gtk::Box::builder()
        .spacing(12)
        .css_classes(["list-header", "history-header"])
        .build();
    let col = |text: &str, width: i32, expand: bool| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .width_request(width)
            .hexpand(expand)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(1)
            .build()
    };
    head.append(&col("When", WHEN_W, false));
    let job = col("Job", 0, true);
    // Same width as the rows' badge and title, so the columns line up.
    job.set_margin_end(BADGE_W + 8);
    head.append(&job);
    head.append(&col("Tape", TAPE_W, false));
    head.append(&col("Size", SIZE_W, false));
    head.append(&col("Took", TOOK_W, false));
    head.append(&col("Result", 0, true));
    head.append(&col("", CONSOLE_W, false));
    head
}

fn entry_row(e: &Entry, when: &str) -> gtk::ListBoxRow {
    let b = gtk::Box::builder().spacing(12).build();
    let cell = |text: &str, width: i32, classes: &[&str]| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .width_request(width)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            // Natural width ~0: every row then splits the spare width the
            // same way, so the columns line up with the header.
            .max_width_chars(1)
            .css_classes(classes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
            .build()
    };

    b.append(&cell(when, WHEN_W, &["dim-label", "numeric"]));

    // Status badge and title.
    let (icon, class, tip) = match e.status {
        Status::Done => ("object-select-symbolic", "done", "Finished"),
        Status::Failed => ("window-close-symbolic", "failed", "Failed"),
        Status::Cancelled => ("window-close-symbolic", "cancelled", "Cancelled"),
    };
    let badge = gtk::Image::builder()
        .icon_name(icon)
        .pixel_size(12)
        .width_request(BADGE_W)
        .height_request(BADGE_W)
        .valign(gtk::Align::Center)
        .tooltip_text(tip)
        .css_classes(["history-status", class])
        .build();
    let job = gtk::Box::builder().spacing(8).hexpand(true).build();
    job.append(&badge);
    let title = cell(&e.title, 0, &["heading"]);
    title.set_hexpand(true);
    title.set_tooltip_text(Some(&e.title));
    job.append(&title);
    b.append(&job);

    b.append(&cell(e.tape_text(), TAPE_W, &["monospace"]));
    b.append(&cell(&e.size_text(), SIZE_W, &["numeric"]));
    b.append(&cell(&e.took_text(), TOOK_W, &["dim-label", "numeric"]));
    let result = cell(&e.result, 0, &["dim-label"]);
    result.set_hexpand(true);
    result.set_tooltip_text(Some(&e.result));
    if !e.ok() && e.status == Status::Failed {
        result.add_css_class("error");
        result.remove_css_class("dim-label");
    }
    b.append(&result);

    let console = gtk::Button::builder()
        .label("Console")
        .width_request(CONSOLE_W)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "history-console"])
        .tooltip_text("Show this job's console output")
        .build();
    let id = e.id;
    let row = gtk::ListBoxRow::builder()
        .child(&b)
        .activatable(true)
        .name(id.to_string())
        .build();
    let r = row.clone();
    console.connect_clicked(move |_| {
        r.activate();
    });
    b.append(&console);
    row
}

/// A finished job's saved output, like the live console.
fn console_dialog(
    e: &Entry,
    lines: &[String],
    total: usize,
    parent: &gtk::Stack,
    sender: &ComponentSender<HistoryPage>,
) {
    let buffer = gtk::TextBuffer::new(None);
    let mut text = String::new();
    if total > lines.len() {
        text.push_str(&format!(
            "… {} earlier lines are in {}\n",
            total - lines.len(),
            e.log_path().display()
        ));
    }
    text.push_str(&lines.join("\n"));
    buffer.set_text(&text);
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

    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy Output")
        .build();
    let s = sender.clone();
    let all = lines.join("\n");
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&all);
        let _ = s.output(HistoryOutput::Toast("Console output copied".into()));
    });
    let header = adw::HeaderBar::builder()
        .title_widget(
            &adw::WindowTitle::builder()
                .title(&e.title)
                .subtitle(format!(
                    "{} · {} · {}",
                    e.tape_text(),
                    e.result,
                    if total == 1 {
                        "1 line".to_string()
                    } else {
                        format!("{total} lines")
                    }
                ))
                .build(),
        )
        .build();
    header.pack_start(&copy);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scroller));
    let dialog = adw::Dialog::builder()
        .title("Console")
        .content_width(760)
        .content_height(480)
        .child(&toolbar)
        .build();
    dialog.present(Some(parent));

    // Open at the end, where the result is.
    let mark = buffer.create_mark(None, &buffer.end_iter(), false);
    gtk::glib::idle_add_local_once(move || view.scroll_mark_onscreen(&mark));
}
