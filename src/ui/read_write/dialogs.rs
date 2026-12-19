//! Tape Information (SPEC §9), barcode editing (SPEC §7), erase and file
//! choosers.

use std::path::Path;

use relm4::adw::prelude::*;
use relm4::gtk::{gio, glib};
use relm4::{ComponentSender, adw, gtk};

use super::{ReadWritePage, RwInput};
use crate::jobs::output::format_bytes;
use crate::tape_info::{self, TapeInfo};

const MIB: u64 = 1024 * 1024;

pub fn tape_info(parent: &impl IsA<gtk::Widget>, info: &TapeInfo, sender: &ComponentSender<ReadWritePage>) {
    let page = adw::PreferencesPage::new();

    // Summary tiles.
    let tiles = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .max_children_per_line(4)
        .min_children_per_line(2)
        .column_spacing(12)
        .row_spacing(12)
        .build();
    let tile = |value: String, label: &str| {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card", "info-tile"])
            .build();
        b.append(&gtk::Label::builder().label(value).css_classes(["title-2", "numeric"]).build());
        b.append(&gtk::Label::builder().label(label).css_classes(["caption", "dim-label"]).build());
        b
    };
    let opt = |v: Option<String>| v.unwrap_or_else(|| "—".into());
    tiles.insert(&tile(opt(info.load_count.map(|n| n.to_string())), "Loads"), -1);
    tiles.insert(&tile(opt(info.written_mib.map(|m| format_bytes(m * MIB))), "Written, lifetime"), -1);
    tiles.insert(&tile(opt(info.read_mib.map(|m| format_bytes(m * MIB))), "Read, lifetime"), -1);
    tiles.insert(&tile(opt(info.full_tape_writes().map(|w| format!("{w:.1}×"))), "Full-tape writes"), -1);
    let g = adw::PreferencesGroup::new();
    g.add(&tiles);
    page.add(&g);

    let cartridge = adw::PreferencesGroup::builder().title("Cartridge").build();
    let row = |group: &adw::PreferencesGroup, k: &str, v: Option<String>| {
        if let Some(v) = v {
            let r = adw::ActionRow::builder().title(k).build();
            r.add_suffix(&gtk::Label::builder().label(v).selectable(true).css_classes(["dim-label"]).build());
            group.add(&r);
        }
    };
    row(&cartridge, "Barcode", info.barcode.clone());
    row(&cartridge, "Description", info.user_label.clone());
    row(&cartridge, "Medium serial number", info.serial.clone());
    row(
        &cartridge,
        "Media",
        info.media_name().map(|m| match info.density_code {
            Some(c) => format!("{m} (density 0x{c:02x})"),
            None => m.to_string(),
        }),
    );
    row(&cartridge, "Manufacturer", info.manufacturer.clone());
    row(
        &cartridge,
        "Manufactured",
        info.manufacture_date.as_deref().map(|d| match (d.get(..4), d.get(4..6), d.get(6..8)) {
            (Some(y), Some(m), Some(dd)) => format!("{y}-{m}-{dd}"),
            _ => d.to_string(),
        }),
    );
    row(&cartridge, "Length", info.length_m.map(|m| format!("{m} m")));
    row(&cartridge, "Capacity", info.max_capacity_mib.map(|m| format_bytes(m * MIB)));
    row(&cartridge, "Initializations", info.init_count.map(|n| n.to_string()));
    row(&cartridge, "TapeAlert flags", info.tapealert_flags.clone());
    page.add(&cartridge);

    let drive = adw::PreferencesGroup::builder().title("Drive").build();
    row(
        &drive,
        "Model",
        match (&info.vendor, &info.product) {
            (Some(v), Some(p)) => Some(format!("{v} {p}")),
            _ => None,
        },
    );
    row(&drive, "Serial number", info.drive_serial.clone());
    row(&drive, "Ready", info.ready.map(yes_no));
    row(&drive, "Hardware compression", info.compression.map(yes_no));
    row(&drive, "Block position", info.block_position.map(|n| n.to_string()));
    page.add(&drive);

    // Everything as printed.
    let raw = adw::ExpanderRow::builder().title("All attributes").build();
    for (k, v) in &info.raw {
        let r = adw::ActionRow::builder().title(k).subtitle(v).css_classes(["property"]).build();
        r.set_subtitle_selectable(true);
        raw.add_row(&r);
    }
    let raw_group = adw::PreferencesGroup::new();
    raw_group.add(&raw);
    page.add(&raw_group);

    let header = adw::HeaderBar::new();
    let copy = gtk::Button::builder().label("Copy Report").build();
    let report = report_text(info);
    copy.connect_clicked(move |b| b.clipboard().set_text(&report));
    header.pack_start(&copy);
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Read Again")
        .build();
    header.pack_start(&refresh);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    let dialog = adw::Dialog::builder()
        .title(info.name().map_or("Tape Information".to_string(), |n| format!("Tape {n}")))
        .content_width(560)
        .content_height(640)
        .child(&view)
        .build();
    let s = sender.clone();
    let d = dialog.clone();
    refresh.connect_clicked(move |_| {
        s.input(RwInput::RefreshTapeInfo);
        d.close();
    });
    dialog.present(Some(parent));
}

fn yes_no(b: bool) -> String {
    if b { "Yes" } else { "No" }.into()
}

fn report_text(info: &TapeInfo) -> String {
    info.raw
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn barcode(
    parent: &impl IsA<gtk::Widget>,
    info: &TapeInfo,
    existing: Vec<String>,
    sender: &ComponentSender<ReadWritePage>,
) {
    let suffix = tape_info::barcode_suffix(info.density_code);
    let dialog = adw::AlertDialog::new(
        Some(if info.barcode.is_some() { "Edit Barcode" } else { "New Barcode" }),
        Some(&format!(
            "Six letters or digits, then {suffix}. Written to the cartridge memory; match it on the printed label."
        )),
    );
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let code = adw::EntryRow::builder()
        .title("Barcode")
        .text(info.barcode.clone().unwrap_or_default())
        .build();
    let label = adw::EntryRow::builder()
        .title("Description (optional)")
        .text(info.user_label.clone().unwrap_or_default())
        .build();
    let next = gtk::Button::builder()
        .label("Next Free")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    code.add_suffix(&next);
    list.append(&code);
    list.append(&label);
    let problem = gtk::Label::builder()
        .css_classes(["caption", "error"])
        .wrap(true)
        .margin_top(6)
        .visible(false)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&list);
    content.append(&problem);
    dialog.set_extra_child(Some(&content));
    dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear"), ("save", "Write")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
    dialog.set_response_enabled("clear", info.barcode.is_some());
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    // Uppercase as typed, and check as it changes.
    let check = {
        let dialog = dialog.clone();
        let problem = problem.clone();
        let existing = existing.clone();
        move |text: &str| {
            let why = if !tape_info::valid_barcode(text) {
                Some(format!("Use 6 letters or digits, then {suffix} (or LW for WORM)"))
            } else if existing.iter().any(|b| b == text) {
                Some(format!("{text} is already used by another tape in the catalogue"))
            } else {
                None
            };
            dialog.set_response_enabled("save", why.is_none());
            problem.set_visible(why.is_some() && !text.is_empty());
            problem.set_label(&why.unwrap_or_default());
        }
    };
    check(&code.text());
    let c = check.clone();
    code.connect_changed(move |e| {
        let t = e.text();
        let up = t.to_uppercase();
        if up != t.as_str() {
            e.set_text(&up);
            e.set_position(-1);
            return;
        }
        c(&up);
    });
    {
        let code = code.clone();
        next.connect_clicked(move |_| {
            let current = code.text().to_uppercase();
            let prefix: String = current
                .chars()
                .take_while(|c| c.is_ascii_uppercase())
                .take(3)
                .collect();
            let prefix = if prefix.is_empty() { "TAP".into() } else { prefix };
            code.set_text(&tape_info::next_free(&prefix, &existing, suffix));
        });
    }

    let s = sender.clone();
    dialog.connect_response(None, move |_, response| match response {
        "save" => s.input(RwInput::SetBarcode {
            barcode: code.text().to_string(),
            label: label.text().to_string(),
        }),
        "clear" => s.input(RwInput::SetBarcode {
            barcode: String::new(),
            label: String::new(),
        }),
        _ => {}
    });
    dialog.present(Some(parent));
}

pub fn erase(parent: &impl IsA<gtk::Widget>, sender: &ComponentSender<ReadWritePage>) {
    let dialog = adw::AlertDialog::new(
        Some("Erase Tape?"),
        Some(
            "Everything on this tape will be lost. A quick erase marks the tape empty in seconds. \
             A secure erase overwrites the whole length and takes hours.",
        ),
    );
    dialog.add_responses(&[
        ("cancel", "Cancel"),
        ("secure", "Secure Erase"),
        ("quick", "Erase"),
    ]);
    dialog.set_response_appearance("quick", adw::ResponseAppearance::Destructive);
    dialog.set_response_appearance("secure", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let s = sender.clone();
    dialog.connect_response(None, move |_, response| match response {
        "quick" => s.input(RwInput::Erase { secure: false }),
        "secure" => s.input(RwInput::Erase { secure: true }),
        _ => {}
    });
    dialog.present(Some(parent));
}

fn window_of(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    widget.root().and_downcast::<gtk::Window>()
}

pub fn choose_folder(
    parent: &impl IsA<gtk::Widget>,
    current: &Path,
    sender: &ComponentSender<ReadWritePage>,
) {
    let dialog = gtk::FileDialog::builder().title("Restore To").modal(true).build();
    let start = if current.is_dir() { current } else { current.parent().unwrap_or(current) };
    dialog.set_initial_folder(Some(&gio::File::for_path(start)));
    let s = sender.clone();
    dialog.select_folder(window_of(parent).as_ref(), None::<&gio::Cancellable>, move |res| {
        if let Ok(f) = res
            && let Some(p) = f.path()
        {
            s.input(RwInput::SetRestoreDir(p));
        }
    });
}

pub fn choose_key_file(parent: &impl IsA<gtk::Widget>, sender: &ComponentSender<ReadWritePage>) {
    let dialog = gtk::FileDialog::builder()
        .title("Key File")
        .modal(true)
        .initial_folder(&gio::File::for_path(glib::home_dir()))
        .build();
    let s = sender.clone();
    dialog.open(window_of(parent).as_ref(), None::<&gio::Cancellable>, move |res| {
        if let Ok(f) = res
            && let Some(p) = f.path()
        {
            s.input(RwInput::SetKeyFile(Some(p)));
        }
    });
}
