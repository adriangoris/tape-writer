//! README screenshots: with `TAPE_WRITER_SCREENSHOTS=<dir>` the app visits
//! each page, saves the window to `<dir>/<page>.png`, then quits.
//! `tools/screenshots.sh` runs it against a fake drive and demo data.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use relm4::adw::prelude::*;
use relm4::{Sender, adw, gtk};

use crate::ui::pages::Page;
use crate::ui::read_write::RwInput;

enum Step {
    Wait(u64),
    Page(Page),
    ReadWrite(Box<dyn Fn() -> RwInput>),
    Shot(&'static str),
}

pub fn run(dir: PathBuf, window: adw::ApplicationWindow, sidebar: gtk::ListBox, rw: Sender<RwInput>) {
    let _ = std::fs::create_dir_all(&dir);
    window.set_default_size(1440, 900);
    let home = relm4::gtk::glib::home_dir();
    let queued = vec![home.join("Projects/harbour-film"), home.join("Pictures/2026")];
    let steps = vec![
        // Let the startup drive and cartridge-memory reads finish.
        Step::Wait(4000),
        Step::ReadWrite(Box::new(move || RwInput::AddPaths(queued.clone()))),
        Step::Wait(1500),
        Step::Shot("read-write"),
        Step::ReadWrite(Box::new(|| RwInput::OpenSession(2))),
        Step::Wait(1000),
        Step::ReadWrite(Box::new(|| RwInput::TapeActivate(0))),
        Step::Wait(1000),
        Step::ReadWrite(Box::new(|| RwInput::TapeAddSelected(vec![0]))),
        Step::Wait(1000),
        Step::Shot("read-write-restore"),
        Step::Page(Page::History),
        Step::Wait(1000),
        Step::Shot("history"),
        Step::Page(Page::DriveHealth),
        Step::Wait(3000),
        Step::Shot("drive-health"),
        Step::Page(Page::Library),
        Step::Wait(500),
        Step::Shot("library"),
        Step::Page(Page::FindFiles),
        Step::Wait(500),
        Step::Shot("find-files"),
        Step::Page(Page::Preferences),
        Step::Wait(500),
        Step::Shot("preferences"),
    ];
    let ctx = Rc::new((dir, window, sidebar, rw));
    next(ctx, Rc::new(steps), 0);
}

type Ctx = Rc<(PathBuf, adw::ApplicationWindow, gtk::ListBox, Sender<RwInput>)>;

fn next(ctx: Ctx, steps: Rc<Vec<Step>>, i: usize) {
    let (dir, window, sidebar, rw) = &*ctx;
    let Some(step) = steps.get(i) else {
        if let Some(app) = window.application() {
            app.quit();
        }
        return;
    };
    let delay = match step {
        Step::Wait(ms) => *ms,
        Step::Page(page) => {
            let index = Page::ALL.iter().position(|p| p == page).unwrap_or(0) as i32;
            sidebar.select_row(sidebar.row_at_index(index).as_ref());
            0
        }
        Step::ReadWrite(msg) => {
            rw.emit(msg());
            0
        }
        Step::Shot(name) => {
            let path = dir.join(format!("{name}.png"));
            match save(window, &path) {
                Ok(()) => eprintln!("saved {}", path.display()),
                Err(e) => eprintln!("{}: {e}", path.display()),
            }
            0
        }
    };
    let ctx = ctx.clone();
    gtk::glib::timeout_add_local_once(Duration::from_millis(delay), move || {
        next(ctx, steps, i + 1)
    });
}

/// Render the window (without its shadow) to a PNG at the display's scale.
fn save(window: &adw::ApplicationWindow, path: &Path) -> Result<(), String> {
    let (w, h) = (window.width() as f64, window.height() as f64);
    let scale = window.scale_factor().max(1) as f32;
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snapshot = gtk::Snapshot::new();
    snapshot.scale(scale, scale);
    paintable.snapshot(&snapshot, w, h);
    let node = snapshot.to_node().ok_or("nothing drawn")?;
    let renderer = window.renderer().ok_or("no renderer")?;
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, w as f32 * scale, h as f32 * scale);
    renderer
        .render_texture(&node, Some(&bounds))
        .save_to_png(path)
        .map_err(|e| e.to_string())
}
