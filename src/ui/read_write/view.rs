//! Widgets for the Read & Write page, and refreshing them from the model.

use std::cell::Cell;
use std::rc::Rc;

use relm4::adw::prelude::*;
use relm4::gtk::{gdk, gio};
use relm4::{ComponentSender, adw, gtk};

use super::fs::{self, FsEntry};
use super::{
    Gens, Mode, ReadWritePage, RwInput, SettingChange, TapeFile, TapeLoc, TapeRow, TapeTarget,
    plural,
};
use crate::drive::DriveCommand;
use crate::jobs::output::{format_bytes, format_duration};
use crate::queue::{self, Tag};
use crate::settings::{
    BLOCK_SIZES_KIB, BUFFER_SIZES_GIB, Cipher, Method, REFILL_PCTS, START_PCTS, block_label,
    buffer_label,
};

pub struct Widgets {
    // Drive.
    pill: gtk::Label,
    cartridge: gtk::Label,
    barcode: gtk::Label,
    barcode_edit: gtk::Button,
    serial: gtk::Label,
    position: gtk::Label,
    write_protect: gtk::Label,
    compression: gtk::Switch,
    tape_buttons: Vec<gtk::Button>,
    info_button: gtk::Button,
    erase_button: gtk::Button,
    // On This Tape.
    used: gtk::Label,
    tape_bar: CapacityBar,
    tape_files: gtk::ListBox,
    // Mode.
    read_toggle: gtk::ToggleButton,
    write_toggle: gtk::ToggleButton,
    browsers: gtk::Stack,
    // Write browser.
    fs_back: gtk::Button,
    fs_forward: gtk::Button,
    fs_up: gtk::Button,
    fs_path: gtk::Entry,
    fs_list: gtk::ListBox,
    fs_count: gtk::Label,
    // Read browser.
    tb_back: gtk::Button,
    tb_forward: gtk::Button,
    tb_up: gtk::Button,
    tb_path: gtk::Label,
    tb_list: gtk::ListBox,
    tb_count: gtk::Label,
    // Queue.
    queue_group: adw::PreferencesGroup,
    clear: gtk::Button,
    queue_list: gtk::ListBox,
    total: gtk::Label,
    fit: gtk::Label,
    queue_bar: CapacityBar,
    legend: gtk::Label,
    restore_to: adw::ActionRow,
    // Settings.
    verify: adw::SwitchRow,
    encryption: adw::ExpanderRow,
    cipher: adw::ComboRow,
    passphrase: adw::PasswordEntryRow,
    key_file: adw::ActionRow,
    key_clear: gtk::Button,
    buffer: adw::ComboRow,
    start: adw::ComboRow,
    refill: adw::ComboRow,
    lock: adw::SwitchRow,
    // Action and command.
    action: gtk::Button,
    action_content: adw::ButtonContent,
    caption: gtk::Label,
    command: gtk::Label,
    command_box: gtk::ScrolledWindow,
    command_toggle: gtk::Button,
    command_group: adw::PreferencesGroup,

    rendered: Gens,
    first: bool,
}

/// Used / this write / free bar.
#[derive(Clone)]
struct CapacityBar {
    area: gtk::DrawingArea,
    /// Fractions of capacity: (already used, this write).
    state: Rc<Cell<(f64, f64)>>,
}

impl CapacityBar {
    fn new() -> Self {
        let state = Rc::new(Cell::new((0.0, 0.0)));
        let area = gtk::DrawingArea::builder()
            .content_height(10)
            .hexpand(true)
            .css_classes(["capacity-bar"])
            .build();
        let st = state.clone();
        area.set_draw_func(move |a, cr, w, h| {
            let (used, add): (f64, f64) = st.get();
            let (w, h) = (w as f64, h as f64);
            let fg = a.color();
            #[allow(deprecated)]
            let accent = a
                .style_context()
                .lookup_color("accent_bg_color")
                .unwrap_or(gdk::RGBA::new(0.91, 0.33, 0.13, 1.0));
            let rgba = |c: &gdk::RGBA, alpha: f32| {
                cr.set_source_rgba(
                    c.red() as f64,
                    c.green() as f64,
                    c.blue() as f64,
                    (c.alpha() * alpha) as f64,
                )
            };
            rgba(&fg, 0.1);
            cr.rectangle(0.0, 0.0, w, h);
            let _ = cr.fill();
            let used_w = (used.clamp(0.0, 1.0)) * w;
            rgba(&fg, 0.55);
            cr.rectangle(0.0, 0.0, used_w, h);
            let _ = cr.fill();
            let add_w = (add.max(0.0) * w).min(w - used_w);
            if used + add > 1.0 {
                cr.set_source_rgba(0.88, 0.11, 0.14, 1.0);
            } else {
                rgba(&accent, 1.0);
            }
            cr.rectangle(used_w, 0.0, add_w, h);
            let _ = cr.fill();
        });
        Self { area, state }
    }

    fn set(&self, used: f64, add: f64) {
        self.state.set((used, add));
        self.area.queue_draw();
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .build()
}

fn combo(title: &str, items: &[String]) -> adw::ComboRow {
    let strs: Vec<&str> = items.iter().map(String::as_str).collect();
    adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&strs))
        .build()
}

/// Below this page width the panels stack into one column. The window's
/// minimum size keeps the page wider than this (see `ui::window`).
pub const TWO_COLUMN_MIN_SP: f64 = 960.0;

pub fn build(
    root: &adw::BreakpointBin,
    model: &ReadWritePage,
    sender: &ComponentSender<ReadWritePage>,
) -> Widgets {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(1400)
        .tightening_threshold(900)
        .child(&content)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build();
    root.set_child(Some(&scroll));
    let bin = root;
    // Two columns on wide windows, one on narrow ones.
    let narrow = adw::Breakpoint::new(
        adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            TWO_COLUMN_MIN_SP,
            adw::LengthUnit::Sp,
        ),
    );

    // ── Drive ───────────────────────────────────────────────────────────
    let drive = adw::PreferencesGroup::builder()
        .title("Drive")
        .description(&model.device)
        .build();
    let pill = gtk::Label::builder()
        .valign(gtk::Align::Center)
        .css_classes(["status-pill"])
        .build();
    drive.set_header_suffix(Some(&pill));
    let cartridge = fact_value();
    let barcode = fact_value();
    let barcode_edit = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Edit Barcode")
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "inline-button"])
        .build();
    {
        let s = sender.clone();
        barcode_edit.connect_clicked(move |_| s.input(RwInput::EditBarcode));
    }
    let barcode_box = gtk::Box::builder().spacing(4).build();
    barcode_box.append(&barcode);
    barcode_box.append(&barcode_edit);
    let serial = fact_value();
    let position = fact_value();
    let write_protect = fact_value();
    let compression = gtk::Switch::builder()
        .halign(gtk::Align::Start)
        .tooltip_text("Turned off automatically for tar-encrypted writes")
        .build();
    {
        let s = sender.clone();
        compression.connect_active_notify(move |r| s.input(RwInput::Compression(r.is_active())));
    }
    let facts = gtk::Grid::builder()
        .column_spacing(24)
        .row_spacing(14)
        .column_homogeneous(true)
        .hexpand(true)
        .build();
    let cells: [(&str, gtk::Widget); 6] = [
        ("Cartridge", cartridge.clone().upcast()),
        ("Barcode / label", barcode_box.upcast()),
        ("Position", position.clone().upcast()),
        ("Write protect", write_protect.clone().upcast()),
        ("Hardware compression", compression.clone().upcast()),
        ("Medium serial", serial.clone().upcast()),
    ];
    for (i, (title, value)) in cells.iter().enumerate() {
        facts.attach(&fact(title, value), (i % 3) as i32, (i / 3) as i32, 1, 1);
    }
    let cartridge_art = gtk::Image::builder()
        .icon_name("tape-cartridge-symbolic")
        .pixel_size(56)
        .valign(gtk::Align::Center)
        .css_classes(["cartridge-art"])
        .build();
    let drive_top = gtk::Box::builder().spacing(18).build();
    drive_top.append(&cartridge_art);
    drive_top.append(&facts);
    drive.add(&drive_top);

    let buttons = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(8)
        .row_spacing(8)
        .max_children_per_line(8)
        .margin_top(18)
        .build();
    let mut tape_buttons = Vec::new();
    for (icon, label, cmd) in [
        ("go-up-symbolic", "Load", DriveCommand::Load),
        ("media-seek-backward-symbolic", "Rewind", DriveCommand::Rewind),
        ("media-eject-symbolic", "Eject", DriveCommand::Eject),
        ("media-skip-forward-symbolic", "Seek to End", DriveCommand::SeekToEnd),
        ("view-refresh-symbolic", "Refresh", DriveCommand::Status),
    ] {
        let b = gtk::Button::builder()
            .child(&adw::ButtonContent::builder().icon_name(icon).label(label).build())
            .build();
        let s = sender.clone();
        b.connect_clicked(move |_| s.input(RwInput::Drive(cmd)));
        buttons.insert(&b, -1);
        tape_buttons.push(b);
    }
    let info_button = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("dialog-information-symbolic")
                .label("Tape Info")
                .build(),
        )
        .build();
    {
        let s = sender.clone();
        info_button.connect_clicked(move |_| s.input(RwInput::ShowTapeInfo));
    }
    buttons.insert(&info_button, -1);
    let erase_button = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("user-trash-symbolic")
                .label("Erase Tape…")
                .build(),
        )
        .css_classes(["destructive-action"])
        .build();
    {
        let s = sender.clone();
        erase_button.connect_clicked(move |_| s.input(RwInput::AskErase));
    }
    buttons.insert(&erase_button, -1);
    drive.add(&buttons);

    // ── On This Tape ────────────────────────────────────────────────────
    let on_tape = adw::PreferencesGroup::builder().title("On This Tape").build();
    let used = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .valign(gtk::Align::Center)
        .build();
    on_tape.set_header_suffix(Some(&used));
    let tape_bar = CapacityBar::new();
    tape_bar.area.set_margin_bottom(12);
    on_tape.add(&tape_bar.area);
    let tape_files = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    {
        let s = sender.clone();
        tape_files.connect_row_activated(move |_, row| {
            let file: u32 = row.widget_name().parse().unwrap_or(0);
            if file > 0 {
                s.input(RwInput::OpenSession(file));
            }
        });
    }
    on_tape.add(&tape_files);

    let top_row = two_columns(&panel(&drive), &panel(&on_tape), &narrow);
    content.append(&top_row);

    // ── Read | Write ────────────────────────────────────────────────────
    let read_toggle = gtk::ToggleButton::builder()
        .child(&adw::ButtonContent::builder().icon_name("document-save-symbolic").label("Read").build())
        .build();
    let write_toggle = gtk::ToggleButton::builder()
        .child(&adw::ButtonContent::builder().icon_name("document-send-symbolic").label("Write").build())
        .group(&read_toggle)
        .build();
    let toggles = gtk::Box::builder()
        .css_classes(["linked"])
        .halign(gtk::Align::Center)
        .build();
    toggles.append(&read_toggle);
    toggles.append(&write_toggle);
    {
        let s = sender.clone();
        read_toggle.connect_toggled(move |b| {
            if b.is_active() {
                s.input(RwInput::SetMode(Mode::Read));
            }
        });
        let s = sender.clone();
        write_toggle.connect_toggled(move |b| {
            if b.is_active() {
                s.input(RwInput::SetMode(Mode::Write));
            }
        });
    }
    content.append(&toggles);

    // ── Browsers ────────────────────────────────────────────────────────
    let browsers = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .build();

    // Write: local folders.
    let fs_back = icon_button("go-previous-symbolic", "Back");
    let fs_forward = icon_button("go-next-symbolic", "Forward");
    let fs_up = icon_button("go-up-symbolic", "Enclosing Folder");
    let fs_path = gtk::Entry::builder().hexpand(true).build();
    {
        let s = sender.clone();
        fs_back.connect_clicked(move |_| s.input(RwInput::FsBack));
        let s = sender.clone();
        fs_forward.connect_clicked(move |_| s.input(RwInput::FsForward));
        let s = sender.clone();
        fs_up.connect_clicked(move |_| s.input(RwInput::FsUp));
        let s = sender.clone();
        fs_path.connect_activate(move |e| s.input(RwInput::FsGo(e.text().as_str().into())));
    }
    let fs_list = browser_list();
    {
        let s = sender.clone();
        fs_list.connect_row_activated(move |_, row| s.input(RwInput::FsActivate(row.index() as usize)));
    }
    let places = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .build();
    let place_list = fs::places();
    for p in &place_list {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&gtk::Image::from_icon_name(p.icon));
        b.append(
            &gtk::Label::builder()
                .label(&p.name)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        places.append(&gtk::ListBoxRow::builder().child(&b).tooltip_text(p.path.to_string_lossy()).build());
    }
    {
        let groups: Vec<bool> = place_list.iter().map(|p| p.group).collect();
        places.set_header_func(move |row, _| {
            let sep = groups.get(row.index() as usize).copied().unwrap_or(false);
            row.set_header(sep.then(|| gtk::Separator::new(gtk::Orientation::Horizontal)).as_ref());
        });
        let s = sender.clone();
        let paths: Vec<_> = place_list.iter().map(|p| p.path.clone()).collect();
        places.connect_row_activated(move |_, row| {
            if let Some(p) = paths.get(row.index() as usize) {
                s.input(RwInput::FsGo(p.clone()));
            }
        });
    }
    let fs_count = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .xalign(0.0)
        .hexpand(true)
        .build();
    let fs_add = gtk::Button::builder()
        .child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label("Add to Queue").build())
        .build();
    {
        let s = sender.clone();
        let list = fs_list.clone();
        fs_add.connect_clicked(move |_| {
            let rows = list.selected_rows().iter().map(|r| r.index() as usize).collect();
            s.input(RwInput::FsAddSelected(rows));
        });
    }
    let fs_toolbar = toolbar(&[&fs_back, &fs_forward], &fs_up, &fs_path);
    let places_scroll = gtk::ScrolledWindow::builder()
        .child(&places)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .width_request(170)
        .build();
    let fs_body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    fs_body.append(&places_scroll);
    fs_body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    fs_body.append(&list_with_header(&fs_list));
    let fs_card = card(&[
        fs_toolbar.upcast_ref(),
        &gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
        fs_body.upcast_ref(),
        &gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
        footer(&fs_count, "Double-click a folder to open it, a file to queue it", &fs_add).upcast_ref(),
    ]);
    browsers.add_named(&fs_card, Some("write"));

    // Read: the catalogue.
    let tb_back = icon_button("go-previous-symbolic", "Back");
    let tb_forward = icon_button("go-next-symbolic", "Forward");
    let tb_up = icon_button("go-up-symbolic", "Up");
    let tb_path = gtk::Label::builder()
        .hexpand(true)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .css_classes(["heading"])
        .margin_start(6)
        .build();
    {
        let s = sender.clone();
        tb_back.connect_clicked(move |_| s.input(RwInput::TapeBack));
        let s = sender.clone();
        tb_forward.connect_clicked(move |_| s.input(RwInput::TapeForward));
        let s = sender.clone();
        tb_up.connect_clicked(move |_| s.input(RwInput::TapeUp));
    }
    let tb_list = browser_list();
    {
        let s = sender.clone();
        tb_list.connect_row_activated(move |_, row| s.input(RwInput::TapeActivate(row.index() as usize)));
    }
    let tb_count = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .xalign(0.0)
        .hexpand(true)
        .build();
    let tb_add = gtk::Button::builder()
        .child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label("Add to Restore").build())
        .build();
    {
        let s = sender.clone();
        let list = tb_list.clone();
        tb_add.connect_clicked(move |_| {
            let rows = list.selected_rows().iter().map(|r| r.index() as usize).collect();
            s.input(RwInput::TapeAddSelected(rows));
        });
    }
    let strip = gtk::Box::builder()
        .spacing(8)
        .css_classes(["info-strip"])
        .build();
    strip.append(&gtk::Image::from_icon_name("dialog-information-symbolic"));
    strip.append(
        &gtk::Label::builder()
            .label("Folders are listed from the catalogue saved when each session was written. Browsing reads nothing from the tape.")
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption"])
            .build(),
    );
    let tb_toolbar = gtk::Box::builder().spacing(6).margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    let nav = gtk::Box::builder().css_classes(["linked"]).build();
    nav.append(&tb_back);
    nav.append(&tb_forward);
    tb_toolbar.append(&nav);
    tb_toolbar.append(&tb_up);
    tb_toolbar.append(&gtk::Image::from_icon_name("tape-cartridge-symbolic"));
    tb_toolbar.append(&tb_path);
    let tb_card = card(&[
        tb_toolbar.upcast_ref(),
        strip.upcast_ref(),
        list_with_header(&tb_list).upcast_ref(),
        &gtk::Separator::new(gtk::Orientation::Horizontal).upcast(),
        footer(&tb_count, "Double-click a folder to open it, a file to queue it", &tb_add).upcast_ref(),
    ]);
    browsers.add_named(&tb_card, Some("read"));

    // ── Queue ───────────────────────────────────────────────────────────
    let queue_group = adw::PreferencesGroup::new();
    let clear = gtk::Button::builder()
        .label("Clear All")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let s = sender.clone();
        clear.connect_clicked(move |_| s.input(RwInput::ClearQueue));
    }
    queue_group.set_header_suffix(Some(&clear));
    let queue_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    queue_group.add(&queue_list);
    // Drop files and folders from a file manager.
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    {
        let s = sender.clone();
        drop.connect_drop(move |_, value, _, _| {
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let paths: Vec<_> = list.files().iter().filter_map(gio::File::path).collect();
            let any = !paths.is_empty();
            s.input(RwInput::AddPaths(paths));
            any
        });
    }
    queue_list.add_controller(drop);

    let total = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    let fit = gtk::Label::builder().css_classes(["fit-tag"]).build();
    let totals = gtk::Box::builder().spacing(12).margin_top(12).build();
    totals.append(&total);
    totals.append(&fit);
    queue_group.add(&totals);
    let queue_bar = CapacityBar::new();
    queue_bar.area.set_margin_top(8);
    queue_group.add(&queue_bar.area);
    let legend = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .xalign(0.0)
        .margin_top(4)
        .build();
    queue_group.add(&legend);
    let restore_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .margin_top(12)
        .build();
    let restore_to = adw::ActionRow::builder()
        .title("Restore to")
        .activatable(true)
        .build();
    restore_to.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
    {
        let s = sender.clone();
        restore_to.connect_activated(move |_| s.input(RwInput::ChooseRestoreDir));
    }
    restore_list.append(&restore_to);
    queue_group.add(&restore_list);
    let queue_panel = panel(&queue_group);
    let browse_row = two_columns(&browsers, &queue_panel, &narrow);
    content.append(&browse_row);

    // ── Settings ────────────────────────────────────────────────────────
    let st = &model.settings;
    let settings = adw::PreferencesGroup::builder().title("Settings").build();
    let block = combo("Block size", &BLOCK_SIZES_KIB.map(block_label));
    block.set_subtitle("Use the size the tape was written with when reading");
    block.set_selected(BLOCK_SIZES_KIB.iter().position(|&b| b == st.block_size_kib).unwrap_or(3) as u32);
    {
        let s = sender.clone();
        block.connect_selected_notify(move |c| {
            if let Some(&v) = BLOCK_SIZES_KIB.get(c.selected() as usize) {
                s.input(RwInput::Setting(SettingChange::BlockSize(v)));
            }
        });
    }
    settings.add(&block);
    let verify = adw::SwitchRow::builder()
        .title("Verify after write")
        .subtitle("Read the session back and check that tar can list it")
        .active(st.verify)
        .build();
    {
        let s = sender.clone();
        verify.connect_active_notify(move |r| s.input(RwInput::Setting(SettingChange::Verify(r.is_active()))));
    }
    settings.add(&verify);

    let encryption = adw::ExpanderRow::builder()
        .title("Encryption")
        .show_enable_switch(true)
        .enable_expansion(st.encrypt)
        .expanded(st.encrypt)
        .build();
    {
        let s = sender.clone();
        encryption.connect_enable_expansion_notify(move |r| {
            s.input(RwInput::Setting(SettingChange::Encrypt(r.enables_expansion())))
        });
    }
    let method = combo(
        "Method",
        &["Drive (LTO hardware)".to_string(), "tar archive".to_string()],
    );
    method.set_selected(if st.method == Method::Drive { 0 } else { 1 });
    {
        let s = sender.clone();
        method.connect_selected_notify(move |c| {
            let m = if c.selected() == 0 { Method::Drive } else { Method::Tar };
            s.input(RwInput::Setting(SettingChange::Method(m)));
        });
    }
    encryption.add_row(&method);
    let cipher = combo("Cipher", &Cipher::ALL.map(|c| c.label().to_string()));
    cipher.set_selected(Cipher::ALL.iter().position(|&c| c == st.cipher).unwrap_or(1) as u32);
    {
        let s = sender.clone();
        cipher.connect_selected_notify(move |c| {
            if let Some(&v) = Cipher::ALL.get(c.selected() as usize) {
                s.input(RwInput::Setting(SettingChange::Cipher(v)));
            }
        });
    }
    encryption.add_row(&cipher);
    let passphrase = adw::PasswordEntryRow::builder().title("Passphrase").build();
    {
        let s = sender.clone();
        passphrase.connect_changed(move |e| s.input(RwInput::Passphrase(e.text().to_string())));
    }
    encryption.add_row(&passphrase);
    let key_file = adw::ActionRow::builder()
        .title("Key file")
        .activatable(true)
        .build();
    let key_clear = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text("Use the Passphrase Instead")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    key_file.add_suffix(&key_clear);
    key_file.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));
    {
        let s = sender.clone();
        key_file.connect_activated(move |_| s.input(RwInput::ChooseKeyFile));
        let s = sender.clone();
        key_clear.connect_clicked(move |_| s.input(RwInput::SetKeyFile(None)));
    }
    encryption.add_row(&key_file);
    settings.add(&encryption);

    let buffering = adw::PreferencesGroup::builder().title("Buffer").build();
    let buffer = combo("Write buffer", &BUFFER_SIZES_GIB.map(buffer_label));
    buffer.set_subtitle("RAM buffer that keeps the drive streaming");
    {
        let s = sender.clone();
        buffer.connect_selected_notify(move |c| {
            if let Some(&v) = BUFFER_SIZES_GIB.get(c.selected() as usize) {
                s.input(RwInput::Setting(SettingChange::Buffer(v)));
            }
        });
    }
    buffering.add(&buffer);
    let start = combo("Start writing when buffer is", &START_PCTS.map(|p| format!("{p}% full")));
    start.set_selected(START_PCTS.iter().position(|&p| p == st.start_pct).unwrap_or(3) as u32);
    {
        let s = sender.clone();
        start.connect_selected_notify(move |c| {
            if let Some(&v) = START_PCTS.get(c.selected() as usize) {
                s.input(RwInput::Setting(SettingChange::StartPct(v)));
            }
        });
    }
    buffering.add(&start);
    let refill = combo(
        "Refill below",
        &REFILL_PCTS.map(|p| if p == 0 { "Off".to_string() } else { format!("{p}%") }),
    );
    refill.set_subtitle("Pause the drive until the buffer refills, instead of shoe-shining");
    refill.set_selected(REFILL_PCTS.iter().position(|&p| p == st.refill_pct).unwrap_or(0) as u32);
    {
        let s = sender.clone();
        refill.connect_selected_notify(move |c| {
            if let Some(&v) = REFILL_PCTS.get(c.selected() as usize) {
                s.input(RwInput::Setting(SettingChange::RefillPct(v)));
            }
        });
    }
    buffering.add(&refill);
    let lock = adw::SwitchRow::builder()
        .title("Lock buffer in RAM")
        .subtitle("Keeps the buffer out of swap; may need a higher memlock limit")
        .active(st.lock_buffer)
        .build();
    {
        let s = sender.clone();
        lock.connect_active_notify(move |r| s.input(RwInput::Setting(SettingChange::Lock(r.is_active()))));
    }
    buffering.add(&lock);

    // ── Action ──────────────────────────────────────────────────────────
    let action_content = adw::ButtonContent::builder()
        .icon_name("media-record-symbolic")
        .label("Write to Tape")
        .build();
    let action = gtk::Button::builder()
        .child(&action_content)
        .css_classes(["action-button"])
        .build();
    {
        let s = sender.clone();
        action.connect_clicked(move |_| s.input(RwInput::Start));
    }
    let caption = gtk::Label::builder()
        .css_classes(["dim-label", "caption"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    let action_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    action_box.set_margin_top(18);
    action_box.append(&action);
    action_box.append(&caption);
    let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    right.append(&buffering);
    right.append(&action_box);
    let settings_row = two_columns(&settings, &right, &narrow);
    content.append(&panel(&settings_row));

    // ── Command ─────────────────────────────────────────────────────────
    let command_group = adw::PreferencesGroup::builder().title("Command").build();
    let copy = gtk::Button::builder().label("Copy").css_classes(["flat"]).build();
    let command_toggle = gtk::Button::builder().label("Hide").css_classes(["flat"]).build();
    {
        let s = sender.clone();
        copy.connect_clicked(move |_| s.input(RwInput::CopyCommand));
        let s = sender.clone();
        command_toggle.connect_clicked(move |_| s.input(RwInput::ToggleCommand));
    }
    let cmd_buttons = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    cmd_buttons.append(&command_toggle);
    cmd_buttons.append(&copy);
    command_group.set_header_suffix(Some(&cmd_buttons));
    let command = gtk::Label::builder()
        .xalign(0.0)
        .yalign(0.0)
        .selectable(true)
        .css_classes(["command"])
        .build();
    let command_box = gtk::ScrolledWindow::builder()
        .child(&command)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .css_classes(["card", "command-box"])
        .build();
    command_group.add(&command_box);
    content.append(&command_group);
    bin.add_breakpoint(narrow);

    Widgets {
        pill,
        cartridge,
        barcode,
        barcode_edit,
        serial,
        position,
        write_protect,
        compression,
        tape_buttons,
        info_button,
        erase_button,
        used,
        tape_bar,
        tape_files,
        read_toggle,
        write_toggle,
        browsers,
        fs_back,
        fs_forward,
        fs_up,
        fs_path,
        fs_list,
        fs_count,
        tb_back,
        tb_forward,
        tb_up,
        tb_path,
        tb_list,
        tb_count,
        queue_group,
        clear,
        queue_list,
        total,
        fit,
        queue_bar,
        legend,
        restore_to,
        verify,
        encryption,
        cipher,
        passphrase,
        key_file,
        key_clear,
        buffer,
        start,
        refill,
        lock,
        action,
        action_content,
        caption,
        command,
        command_box,
        command_toggle,
        command_group,
        rendered: Gens::default(),
        first: true,
    }
}

/// A small dim title over a value, as in the drive panel.
fn fact(title: &str, value: &gtk::Widget) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();
    b.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    b.append(value);
    b
}

fn fact_value() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build()
}

/// A raised panel around one section.
fn panel(child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card", "panel"])
        .build();
    b.append(child);
    b
}

/// Two equal columns that stack when the window is narrow.
fn two_columns(
    left: &impl IsA<gtk::Widget>,
    right: &impl IsA<gtk::Widget>,
    narrow: &adw::Breakpoint,
) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(18)
        .homogeneous(true)
        .build();
    left.as_ref().set_hexpand(true);
    right.as_ref().set_hexpand(true);
    row.append(left);
    row.append(right);
    narrow.add_setter(&row, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    narrow.add_setter(&row, "homogeneous", Some(&false.to_value()));
    row
}

fn browser_list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Multiple)
        .activate_on_single_click(false)
        .css_classes(["browser-list"])
        .build()
}

/// Column titles over a scrolling list.
fn list_with_header(list: &gtk::ListBox) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    let head = gtk::Box::builder().spacing(12).css_classes(["list-header"]).build();
    head.append(&gtk::Label::builder().label("Name").xalign(0.0).hexpand(true).margin_start(28).build());
    head.append(&gtk::Label::builder().label("Size").xalign(1.0).width_chars(10).build());
    head.append(&gtk::Label::builder().label("Modified").xalign(0.0).width_chars(12).build());
    b.append(&head);
    b.append(
        &gtk::ScrolledWindow::builder()
            .child(list)
            .min_content_height(320)
            .max_content_height(320)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    b
}

fn toolbar(nav: &[&gtk::Button], up: &gtk::Button, path: &gtk::Entry) -> gtk::Box {
    let bar = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let linked = gtk::Box::builder().css_classes(["linked"]).build();
    for b in nav {
        linked.append(*b);
    }
    bar.append(&linked);
    bar.append(up);
    bar.append(path);
    bar
}

fn footer(count: &gtk::Label, hint: &str, add: &gtk::Button) -> gtk::Box {
    let b = gtk::Box::builder()
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(6)
        .build();
    b.append(count);
    b.append(&gtk::Label::builder().label(hint).css_classes(["dim-label", "caption"]).build());
    b.append(add);
    b
}

fn card(children: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card", "browser-card"])
        .overflow(gtk::Overflow::Hidden)
        .build();
    for c in children {
        b.append(*c);
    }
    b
}

fn tag_label(tag: Tag) -> Option<gtk::Label> {
    let text = match tag {
        Tag::None => return None,
        Tag::Queued => "Queued".to_string(),
        Tag::InsideQueued => "In queued folder".to_string(),
        Tag::Contains(n) => format!("{n} inside queued"),
    };
    Some(
        gtk::Label::builder()
            .label(text)
            .css_classes(["queued-tag"])
            .valign(gtk::Align::Center)
            .build(),
    )
}

fn browser_row(
    icon: &str,
    name: &str,
    tag: Tag,
    note: Option<&str>,
    size: &str,
    modified: &str,
) -> gtk::ListBoxRow {
    let b = gtk::Box::builder()
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(8)
        .margin_end(8)
        .build();
    b.append(&gtk::Image::from_icon_name(icon));
    let name_box = gtk::Box::builder().spacing(8).hexpand(true).build();
    name_box.append(
        &gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build(),
    );
    if let Some(t) = tag_label(tag) {
        name_box.append(&t);
    }
    if let Some(n) = note {
        name_box.append(
            &gtk::Label::builder()
                .label(n)
                .css_classes(["note-tag"])
                .valign(gtk::Align::Center)
                .build(),
        );
    }
    b.append(&name_box);
    b.append(
        &gtk::Label::builder()
            .label(size)
            .xalign(1.0)
            .width_chars(10)
            .css_classes(["numeric", "dim-label"])
            .build(),
    );
    b.append(
        &gtk::Label::builder()
            .label(modified)
            .xalign(0.0)
            .width_chars(12)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    let row = gtk::ListBoxRow::builder().child(&b).build();
    if tag != Tag::None {
        row.add_css_class("queued-row");
    }
    row
}

/// Typical sustained speeds (SPEC §2), for the time estimate.
fn drive_speed(density: Option<u8>) -> f64 {
    match density {
        Some(0x58) => 140e6,
        Some(0x5a) => 160e6,
        Some(0x5c) => 300e6,
        Some(0x5e) => 360e6,
        _ => 140e6,
    }
}

pub fn refresh(m: &ReadWritePage, w: &mut Widgets, sender: &ComponentSender<ReadWritePage>) {
    let loaded = m.loaded();
    let info = m.info.as_ref();

    // ── Drive ───────────────────────────────────────────────────────────
    let (pill, class) = match (&m.status, m.busy) {
        (_, true) => ("Busy", "busy"),
        (Some(s), _) if s.online => ("Ready", "ready"),
        (Some(_), _) => ("No tape", "empty"),
        (None, _) => ("Unknown", "empty"),
    };
    w.pill.set_label(pill);
    w.pill.set_css_classes(&["status-pill", class]);
    let cartridge = match (&m.status, info) {
        (Some(s), _) if !s.online => "No tape".to_string(),
        (_, Some(i)) => {
            let media = i.media_name().unwrap_or("Unknown media");
            match m.capacity() {
                Some(c) => format!("{media} · {} native", format_bytes(c)),
                None => media.to_string(),
            }
        }
        (Some(s), None) => s.media_name().unwrap_or("Reading…").to_string(),
        (None, None) => "—".into(),
    };
    w.cartridge.set_label(&cartridge);
    w.barcode.set_label(match info {
        Some(i) => i.barcode.as_deref().unwrap_or("None"),
        None => "—",
    });
    w.barcode_edit.set_sensitive(loaded && info.is_some() && m.sg.is_some());
    w.serial.set_label(info.and_then(|i| i.serial.as_deref()).unwrap_or("—"));
    w.position.set_label(
        &m.status
            .as_ref()
            .map(|s| s.position_text())
            .unwrap_or_else(|| "—".into()),
    );
    w.write_protect.set_label(match &m.status {
        Some(s) if s.online && s.write_protected => "On",
        Some(s) if s.online => "Off",
        _ => "—",
    });
    if let Some(c) = info.and_then(|i| i.compression)
        && w.compression.is_active() != c
    {
        w.compression.set_active(c);
    }
    w.compression.set_sensitive(loaded);
    let unknown = m.status.is_none();
    for (i, b) in w.tape_buttons.iter().enumerate() {
        // Load is always allowed; the rest need a tape (or unknown state).
        b.set_sensitive(i == 0 || i == 4 || loaded || unknown);
    }
    w.info_button.set_sensitive(info.is_some());
    let has_files = m.eod_files.is_none_or(|n| n > 0)
        || m.meta.as_ref().is_some_and(|meta| !meta.sessions.is_empty());
    w.erase_button.set_sensitive(loaded && info.is_some() && has_files);

    // ── On This Tape ────────────────────────────────────────────────────
    if w.first || w.rendered.on_tape != m.gens.on_tape {
        refresh_on_tape(m, w, sender);
    }

    // ── Mode ────────────────────────────────────────────────────────────
    let write = m.mode == Mode::Write;
    if w.first || w.rendered.mode != m.gens.mode {
        w.write_toggle.set_active(write);
        w.read_toggle.set_active(!write);
        w.browsers.set_visible_child_name(if write { "write" } else { "read" });
        w.queue_group
            .set_title(if write { "Write Queue" } else { "Restore Queue" });
        w.verify.set_visible(write);
        w.buffer.set_title(if write { "Write buffer" } else { "Read buffer" });
        let gib = if write {
            m.settings.buffer_gib
        } else {
            m.settings.restore_buffer_gib
        };
        let idx = BUFFER_SIZES_GIB.iter().position(|&g| g == gib).unwrap_or(0) as u32;
        if w.buffer.selected() != idx {
            w.buffer.set_selected(idx);
        }
        w.action_content
            .set_icon_name(if write { "media-record-symbolic" } else { "document-save-symbolic" });
        w.action.set_css_classes(if write {
            &["action-button", "destructive-action"]
        } else {
            &["action-button", "suggested-action"]
        });
    }

    // ── Browsers ────────────────────────────────────────────────────────
    if w.first || w.rendered.fs != m.gens.fs {
        refresh_fs(m, w);
    }
    if w.first || w.rendered.tape != m.gens.tape {
        refresh_tape_browser(m, w);
    }

    // ── Queue ───────────────────────────────────────────────────────────
    // The footer shows what's on the tape, so tape changes refresh it too.
    if w.first
        || w.rendered.queue != m.gens.queue
        || w.rendered.on_tape != m.gens.on_tape
        || w.rendered.mode != m.gens.mode
    {
        refresh_queue(m, w, sender);
    }
    w.restore_to.set_subtitle(&m.settings.restore_to.to_string_lossy());

    // ── Settings ────────────────────────────────────────────────────────
    let st = &m.settings;
    let tar = st.method == Method::Tar;
    w.cipher.set_visible(tar);
    let needs_pass = tar && !st.cipher.needs_key_file();
    w.passphrase.set_visible(needs_pass && st.key_file.is_none());
    w.key_file.set_subtitle(&match &st.key_file {
        Some(p) => p.to_string_lossy().into_owned(),
        None if !tar => "Required: a 256-bit key for stenc".into(),
        None if !needs_pass => "Required: an age identity (age-keygen)".into(),
        None => "Optional: a file holding the passphrase".into(),
    });
    w.key_clear.set_visible(st.key_file.is_some());
    w.encryption.set_subtitle(match st.encryption() {
        None => "Off. Anyone with an LTO drive can read this tape.",
        Some(crate::settings::Encryption::Drive) => {
            "In the drive, per block. Needs stenc and the key to read back."
        }
        Some(_) => "On the host. Hardware compression is turned off for these writes.",
    });
    let buffered = if write {
        st.buffer_gib > 0
    } else {
        st.restore_buffer_gib > 0
    };
    w.start.set_visible(write && buffered);
    w.refill.set_visible(write && buffered);
    w.lock.set_visible(write && buffered);

    // ── Action ──────────────────────────────────────────────────────────
    let job = if write { m.write_job(false) } else { m.restore_job(false) };
    let verb = match (write, m.busy) {
        (true, false) => "Write to Tape",
        (true, true) => "Queue Write",
        (false, false) => "Restore from Tape",
        (false, true) => "Queue Restore",
    };
    w.action_content.set_label(verb);
    w.action.set_sensitive(job.is_ok());
    let caption = match &job {
        Ok(job) => {
            let bytes = job.total_bytes.unwrap_or(0);
            let speed = drive_speed(info.and_then(|i| i.density_code));
            let mut c = format!(
                "{} · about {} at {}/s",
                format_bytes(bytes),
                format_duration((bytes as f64 / speed) as u64),
                format_bytes(speed as u64)
            );
            if write && m.settings.verify {
                c.push_str(", plus the same again to verify");
            }
            if write && m.free_after_write().is_none() {
                c.push_str(". Free space unknown: some tape files have no catalogue");
            }
            c
        }
        Err(why) => why.clone(),
    };
    w.caption.set_label(&caption);

    // ── Command ─────────────────────────────────────────────────────────
    w.command.set_label(&m.command_text());
    w.command_box.set_visible(m.show_command);
    w.command_toggle
        .set_label(if m.show_command { "Hide" } else { "Show" });
    w.command_group.set_description(Some(if write {
        "What Write to Tape will run"
    } else {
        "What Restore from Tape will run"
    }));

    w.rendered = m.gens;
    w.first = false;
}

fn refresh_on_tape(m: &ReadWritePage, w: &Widgets, sender: &ComponentSender<ReadWritePage>) {
    w.tape_files.remove_all();
    let cap = m.capacity();
    let (used, unknown) = m.used();
    w.used.set_label(&match (cap, m.meta.is_some()) {
        (Some(cap), true) => format!(
            "{}{} of {} used",
            format_bytes(used),
            if unknown { "+" } else { "" },
            format_bytes(cap)
        ),
        _ => String::new(),
    });
    w.tape_bar
        .set(cap.map_or(0.0, |c| used as f64 / c as f64), 0.0);
    w.tape_bar.area.set_visible(m.meta.is_some());

    let message = |title: &str, subtitle: &str| {
        let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
        row.add_css_class("dim-label");
        row
    };
    if !m.loaded() {
        w.tape_files.append(&message("No tape", "Load a tape to see what's on it"));
        return;
    }
    if m.meta.is_none() {
        w.tape_files.append(&message("Reading the cartridge…", ""));
        return;
    }
    let files = m.tape_files();
    if files.is_empty() && m.eod_files.is_none() {
        let row = adw::ActionRow::builder()
            .title("Not in the catalogue yet")
            .subtitle("Seek to the end of the tape to count the files on it")
            .build();
        let b = gtk::Button::builder()
            .label("Count Files")
            .valign(gtk::Align::Center)
            .build();
        let s = sender.clone();
        b.connect_clicked(move |_| s.input(RwInput::Drive(DriveCommand::SeekToEnd)));
        row.add_suffix(&b);
        w.tape_files.append(&row);
    }
    for f in &files {
        let row = adw::ActionRow::new();
        let num = gtk::Label::builder()
            .width_chars(3)
            .css_classes(["numeric", "dim-label"])
            .build();
        row.add_prefix(&num);
        match f {
            TapeFile::Known(s) => {
                num.set_label(&s.file.to_string());
                row.set_title(&glib_escape(&s.name));
                let mut sub = vec![fs::index_date_text(&s.written), plural(s.files as usize, "file", "files")];
                if let Some(e) = s.encryption {
                    sub.push(e.label().to_string());
                }
                sub.retain(|x| !x.is_empty());
                row.set_subtitle(&sub.join(" · "));
                if !s.complete {
                    row.add_suffix(&note("Incomplete"));
                }
                row.add_suffix(&size_label(format_bytes(s.bytes)));
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                row.set_activatable(true);
                row.set_widget_name(&s.file.to_string());
            }
            TapeFile::Unknown(n) => {
                num.set_label(&n.to_string());
                row.set_title(&format!("Tape file {n}"));
                row.set_subtitle("Written outside Tape Writer, or before the catalogue");
                row.add_suffix(&note("No catalogue"));
                let b = gtk::Button::builder()
                    .label("Scan")
                    .tooltip_text("Read this tape file to list what's in it")
                    .valign(gtk::Align::Center)
                    .build();
                let s = sender.clone();
                let n = *n;
                b.connect_clicked(move |_| s.input(RwInput::ScanSession(n)));
                row.add_suffix(&b);
            }
        }
        w.tape_files.append(&row);
    }
    if m.contents_known() || !files.is_empty() {
        let next = files.len() + 1;
        let row = adw::ActionRow::builder()
            .title("Next write appends here")
            .css_classes(["next-write"])
            .build();
        row.add_prefix(
            &gtk::Label::builder()
                .label(next.to_string())
                .width_chars(3)
                .css_classes(["numeric"])
                .build(),
        );
        w.tape_files.append(&row);
    }
}

/// Session names come from file names; ActionRow titles are markup.
fn glib_escape(s: &str) -> String {
    relm4::gtk::glib::markup_escape_text(s).to_string()
}

fn note(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["note-tag"])
        .valign(gtk::Align::Center)
        .build()
}

fn size_label(text: String) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["numeric"])
        .build()
}

fn refresh_fs(m: &ReadWritePage, w: &Widgets) {
    w.fs_list.remove_all();
    let path = m.fs.dir.to_string_lossy();
    if w.fs_path.text().as_str() != path.as_ref() {
        w.fs_path.set_text(&path);
    }
    w.fs_back.set_sensitive(!m.fs.back.is_empty());
    w.fs_forward.set_sensitive(!m.fs.forward.is_empty());
    w.fs_up.set_sensitive(m.fs.dir.parent().is_some());
    let placeholder = |text: &str| {
        gtk::Label::builder()
            .label(text)
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .wrap(true)
            .build()
    };
    if m.fs.loading {
        w.fs_list.set_placeholder(Some(&placeholder("Loading…")));
        w.fs_count.set_label("");
        return;
    }
    if let Some(e) = &m.fs.error {
        w.fs_list.set_placeholder(Some(&placeholder(&format!("Can't open this folder: {e}"))));
        w.fs_count.set_label("");
        return;
    }
    w.fs_list.set_placeholder(Some(&placeholder("This folder is empty")));
    for e in &m.fs.entries {
        w.fs_list.append(&fs_row(e, queue::write_tag(&m.writes, &e.path)));
    }
    let shown = m.fs.entries.len();
    w.fs_count.set_label(&if m.fs.total > shown {
        format!("{shown} of {} items shown", m.fs.total)
    } else {
        plural(shown, "item", "items")
    });
}

fn fs_row(e: &FsEntry, tag: Tag) -> gtk::ListBoxRow {
    browser_row(
        if e.is_dir { "folder-symbolic" } else { "text-x-generic-symbolic" },
        &e.name,
        tag,
        None,
        &e.size.map(format_bytes).unwrap_or_default(),
        &e.modified.map(fs::date_text).unwrap_or_default(),
    )
}

fn refresh_tape_browser(m: &ReadWritePage, w: &Widgets) {
    w.tb_list.remove_all();
    w.tb_back.set_sensitive(!m.tape.back.is_empty());
    w.tb_forward.set_sensitive(!m.tape.forward.is_empty());
    w.tb_up.set_sensitive(m.tape.loc.is_some());
    let tape_name = m
        .info
        .as_ref()
        .and_then(|i| i.name())
        .map_or("Tape".to_string(), |n| format!("Tape {n}"));
    let path = match &m.tape.loc {
        None => tape_name,
        Some(TapeLoc { file, dir }) => {
            let session = m
                .meta
                .as_ref()
                .and_then(|meta| meta.session(*file))
                .map_or(format!("File {file}"), |s| s.name.clone());
            let mut p = format!("{tape_name}  ›  {session}");
            for part in dir.split('/').filter(|p| !p.is_empty()) {
                p.push_str("  ›  ");
                p.push_str(part);
            }
            p
        }
    };
    w.tb_path.set_label(&path);
    let placeholder_text = if !m.loaded() {
        "Load a tape to browse its catalogue"
    } else if m.meta.is_none() {
        "Reading the cartridge…"
    } else if m.tape.loc.as_ref().is_some_and(|l| !m.indexes.contains_key(&l.file)) {
        "Loading the catalogue…"
    } else if m.tape.loc.is_some() {
        "This folder is empty, or the session has no index"
    } else {
        "Nothing on this tape in the catalogue"
    };
    w.tb_list.set_placeholder(Some(
        &gtk::Label::builder()
            .label(placeholder_text)
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .build(),
    ));
    let rows = m.rows_for_tape();
    for r in &rows {
        w.tb_list.append(&tape_row(r));
    }
    w.tb_count.set_label(&plural(rows.len(), "item", "items"));
}

fn tape_row(r: &TapeRow) -> gtk::ListBoxRow {
    let icon = match (&r.target, r.is_dir) {
        (TapeTarget::Session(_), _) => "tape-cartridge-symbolic",
        (_, true) => "folder-symbolic",
        (_, false) => "text-x-generic-symbolic",
    };
    let row = browser_row(
        icon,
        &r.name,
        r.tag,
        r.note.as_deref(),
        &r.bytes.map(format_bytes).unwrap_or_default(),
        &r.modified,
    );
    if r.note.as_deref() == Some("No catalogue") {
        row.set_selectable(false);
    }
    row
}

fn refresh_queue(m: &ReadWritePage, w: &Widgets, sender: &ComponentSender<ReadWritePage>) {
    w.queue_list.remove_all();
    let write = m.mode == Mode::Write;
    let empty = gtk::Label::builder()
        .label(if write {
            "Drop files and folders here, or add them from the file list"
        } else {
            "Add files and folders from the tape's catalogue"
        })
        .css_classes(["dim-label", "drop-zone"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    w.queue_list.set_placeholder(Some(&empty));

    let remove = |i: usize, write: bool| {
        let b = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Remove")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let s = sender.clone();
        b.connect_clicked(move |_| {
            s.input(if write {
                RwInput::RemoveWrite(i)
            } else {
                RwInput::RemoveRestore(i)
            })
        });
        b
    };
    if write {
        for (i, item) in m.writes.iter().enumerate() {
            let name = item
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| item.path.to_string_lossy().into_owned());
            let row = adw::ActionRow::builder()
                .title(glib_escape(&name))
                .subtitle(glib_escape(&item.path.to_string_lossy()))
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(if item.is_dir {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            }));
            let size = match item.size {
                Some((b, f)) => format!("{} · {}", format_bytes(b), plural(f as usize, "file", "files")),
                None => "Counting…".into(),
            };
            row.add_suffix(&gtk::Label::builder().label(size).css_classes(["numeric", "dim-label"]).build());
            row.add_suffix(&remove(i, true));
            w.queue_list.append(&row);
        }
    } else {
        for (i, item) in m.restores.iter().enumerate() {
            let session = m
                .meta
                .as_ref()
                .and_then(|meta| meta.session(item.file))
                .map_or(String::new(), |s| s.name.clone());
            let where_ = if item.path.is_empty() {
                format!("Tape file {} · whole session", item.file)
            } else {
                format!("Tape file {} · {session}/{}", item.file, item.path)
            };
            let row = adw::ActionRow::builder()
                .title(glib_escape(&item.name))
                .subtitle(glib_escape(&where_))
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(if item.is_dir {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            }));
            row.add_suffix(
                &gtk::Label::builder()
                    .label(format!(
                        "{} · {}",
                        format_bytes(item.bytes),
                        plural(item.files as usize, "file", "files")
                    ))
                    .css_classes(["numeric", "dim-label"])
                    .build(),
            );
            row.add_suffix(&remove(i, false));
            w.queue_list.append(&row);
        }
    }
    w.clear.set_visible(if write { !m.writes.is_empty() } else { !m.restores.is_empty() });

    // Totals, fit and capacity.
    if write {
        let (bytes, files, counted) = queue::write_totals(&m.writes);
        let dirs = m.writes.iter().filter(|i| i.is_dir).count();
        let items = m.writes.len() - dirs;
        w.total.set_markup(&if m.writes.is_empty() {
            "Total <b>0 B</b> · Nothing queued yet".to_string()
        } else {
            let mut what = Vec::new();
            if dirs > 0 {
                what.push(plural(dirs, "folder", "folders"));
            }
            if items > 0 {
                what.push(plural(items, "file", "files"));
            }
            format!(
                "Total <b>{}{}</b> · {} · {} inside",
                format_bytes(bytes),
                if counted { "" } else { "+" },
                what.join(", "),
                plural(files as usize, "file", "files"),
            )
        });
        let (fit_text, fit_class) = match m.free_after_write() {
            _ if m.writes.is_empty() => (String::new(), "fit-tag"),
            Some(free) if free >= 0 => (format!("Fits · {} spare", format_bytes(free as u64)), "fits"),
            Some(free) => (format!("Doesn't fit · {} over", format_bytes((-free) as u64)), "no-fit"),
            None => ("Free space unknown".to_string(), "fit-unknown"),
        };
        w.fit.set_label(&fit_text);
        w.fit.set_css_classes(&["fit-tag", fit_class]);
        w.fit.set_visible(!fit_text.is_empty());
        let cap = m.capacity();
        let (used, _) = m.used();
        if let Some(cap) = cap {
            w.queue_bar.set(used as f64 / cap as f64, bytes as f64 / cap as f64);
            w.legend.set_label(&format!(
                "On tape {}  ·  This write {}  ·  Free {}",
                format_bytes(used),
                format_bytes(bytes),
                format_bytes(cap.saturating_sub(used + bytes))
            ));
        }
        w.queue_bar.area.set_visible(cap.is_some());
        w.legend.set_visible(cap.is_some());
        if let Some(p) = w.restore_to.parent() {
            p.set_visible(false);
        }
    } else {
        let bytes: u64 = m.restores.iter().map(|r| r.bytes).sum();
        let files: u64 = m.restores.iter().map(|r| r.files).sum();
        w.total.set_markup(&if m.restores.is_empty() {
            "Total <b>0 B</b> · Nothing queued yet".to_string()
        } else {
            format!(
                "Total <b>{}</b> · {}",
                format_bytes(bytes),
                plural(files as usize, "file", "files")
            )
        });
        w.fit.set_visible(false);
        w.queue_bar.area.set_visible(false);
        w.legend.set_visible(false);
        if let Some(p) = w.restore_to.parent() {
            p.set_visible(true);
        }
    }
}
