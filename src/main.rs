//! Tape Writer: write directories to LTO tape and restore them.
//! See docs/SPEC.md for the full specification.

mod catalogue;
mod config;
mod drive;
mod health;
mod history;
mod jobs;
mod pipeline;
mod queue;
mod settings;
mod tape_info;
mod ui;

use relm4::RelmApp;
use relm4::gtk::{self, gdk, gio};

fn main() {
    gio::resources_register_include!("tape-writer.gresource")
        .expect("failed to register bundled resources");

    let app = RelmApp::new(config::APP_ID);

    relm4::set_global_css(include_str!("../data/style.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::IconTheme::for_display(&display)
            .add_resource_path(&format!("{}/icons", config::RESOURCE_PREFIX));
    }
    gtk::Window::set_default_icon_name(config::APP_ID);

    app.run::<ui::window::App>(());
}
