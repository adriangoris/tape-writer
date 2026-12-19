# Tape Writer

Native GNOME/Ubuntu app for the workflow in [`docs/SPEC.md`](docs/SPEC.md), built with
[Relm4](https://relm4.org) 0.11 on GTK 4 and libadwaita.

> **Status: early preview (0.1.0).** Under very active development: some
> pages are placeholders and things will change between releases. See
> [`CHANGELOG.md`](CHANGELOG.md) and the
> [releases](https://github.com/adriangoris/tape-writer/releases).

Target: **Ubuntu 24.04** (GTK 4.14, libadwaita 1.5). The `gnome_46` feature pins
every binding to those versions, so newer widgets (e.g. `AdwToggleGroup`,
`AdwSpinner`) fail to compile instead of failing on the user's machine.

## Pages

The sidebar holds one page per task, with the tape in the drive shown at
the top. A jobs bar under the header shows what is running, what is
queued and the last result on every page, and opens the console.

### Read & Write: writing

![Read & Write page in Write mode](docs/screenshots/read-write.png)

The main page. **Drive** shows the cartridge (type, barcode, medium
serial, position, write protect, hardware compression) with Load, Rewind,
Eject, Seek to End, Refresh, Tape Info and Erase. **On This Tape** lists
every session written to the tape from its catalogue, how full the tape is,
and where the next write will land. In **Write** mode, browse local folders
and drives, add files and folders to the **Write Queue**, and see straight
away whether they fit in the space left on the tape.

### Read & Write: restoring

![Read & Write page in Read mode](docs/screenshots/read-write-restore.png)

In **Read** mode, open a session and browse its folders from the
catalogue (nothing is read from the tape while you browse), add files or
folders to the **Restore Queue**, and choose where to restore them. Each
session's files are listed when it is written, or afterwards with *Scan*
for tapes written elsewhere.

### History

![History page](docs/screenshots/history.png)

Every finished job: writes, restores, scans, erases, barcode changes,
drive commands and health checks. Each row has when it ran, the tape, the
size, how long it took and a one-line result (for failures, the error).
Filter by Writes, Restores & Scans, Drive or Problems, search, and open
any job's full console output.

### Drive Health

![Drive Health page](docs/screenshots/drive-health.png)

The drive's model, firmware and serial, a verdict from its TapeAlert
flags (healthy, cleaning needed, warning or problem) with what to do
about each flag, cleaning status, lifetime statistics (power-on and
tape-motion hours, loads, metres of tape, power cycles, temperature) and
read/write error counters, laid out as cards in two columns. A card at the
bottom shows the exact commands the check runs.

### Not built yet

| Library | Find Files | Preferences |
|---|---|---|
| ![Library placeholder](docs/screenshots/library.png) | ![Find Files placeholder](docs/screenshots/find-files.png) | ![Preferences placeholder](docs/screenshots/preferences.png) |
| Every tape in the catalogue, keyed by medium serial number. | Search the catalogue across all tapes without loading any of them. | Defaults for buffer, block size, compression and encryption. |

The screenshots use demo data and a stand-in drive. Regenerate them with
`tools/screenshots.sh`.

## Build and run

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev mt-st sg3-utils mtx mbuffer
# Relm4 0.11 needs Rust ≥ 1.93; Ubuntu's apt rustc is older, so use rustup:
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

cargo run
cargo test
```

To add it to the app grid and dock with its icon, run `tools/install.sh`
(release build into `~/.local`; `tools/install.sh --uninstall` removes it).

Your user needs read/write access to the tape device (usually: be in the `tape`
group, then log out and in).

### Environment variables

| Variable | Default | Purpose |
|---|---|---|
| `TAPE_WRITER_DEVICE` | `/dev/nst0` | Tape device |
| `TAPE_WRITER_RUNNER` | systemd | `direct` runs jobs as child processes instead of `systemd-run --user` |
| `TAPE_WRITER_SG` | from sysfs | SCSI generic device for `sg_*` tools |
| `TAPE_WRITER_SCREENSHOTS` | unset | Save each page to `<dir>/<page>.png`, then quit |

Without a drive: set `TAPE_WRITER_DEVICE` to an ordinary file (it stands in
for the tape), put fake `mt`, `sg_read_attr` and `tapeinfo` scripts first on
`PATH` (the `mt` one should track file numbers and print `mt status` output
like the tests in `src/drive.rs`; the others can `cat`
`src/testdata/tape_info_lto5.txt`), and run with `TAPE_WRITER_RUNNER=direct`.
Writing, verifying, restoring and scanning then work end to end against
the file.

## What works

- **Window**: `AdwNavigationSplitView` with a GNOME Settings-style sidebar
  (`.navigation-sidebar`, groups split by separators, tape status at the top),
  collapsing to one pane below 600 sp.
- **Drive panel** (SPEC §5.2): cartridge, position, write protect, hardware
  compression switch; Load, Rewind, Eject, Seek to End, Refresh. The drive is
  re-read after every command and once at startup.
- **Job runner** (SPEC §4.1): one job at a time from a FIFO queue; buttons
  queue while a job runs. Jobs start as transient `systemd-run --user` units
  (falling back to a child process if there is no user systemd), so they keep
  running if the app closes. Cancel sends SIGTERM to the whole pipeline.
- **Output** (SPEC §8): each job's stdout and stderr go to
  `~/.local/share/tape-writer/jobs/<unit>.log`; the app tails that file rather
  than `journalctl`. Output is split on `\n` *and* `\r`, so mbuffer's
  in-place status line becomes live progress instead of thousands of console
  lines. The pipeline runs with `pipefail` and ends with `[exit N]` so the exit
  status survives `--collect`.
- **Jobs bar and console**: current job, live status, queue count, Cancel,
  console dialog; failures show a toast with a Console button.
- **Drive Health**: model, firmware and serial; a verdict (healthy / cleaning
  needed / warning / problem) from TapeAlert flags and the cleaning bit;
  lifetime statistics (power-on and tape-motion hours, loads, metres of tape,
  power cycles, temperature) and error counters. Read with `sg_inq`,
  `sg_vpd` and `sg_logs` on the drive's `/dev/sgN`, found in sysfs (override
  with `TAPE_WRITER_SG`). Checked the first time the page opens, then on
  Refresh. Reading the TapeAlert page clears its flags, so each check shows
  what was raised since the previous one; the job logs keep every reading.
- **Read & Write** (SPEC §5–§7):
  - *Tape Info* (cartridge memory via `sg_read_attr` + `tapeinfo`) is read
    whenever a tape is found; the sidebar shows its barcode or serial.
    Barcodes can be written (pencil button; `sg_write_attr`, with Next Free
    and a duplicate check against the catalogue). Erase and Secure Erase ask first.
  - *On This Tape* lists catalogued sessions, a capacity bar, and where the
    next write lands. Unknown tapes offer *Count Files*; files written
    elsewhere offer *Scan* (`tar -t -vv` into the catalogue).
  - *Write* mode: file browser with places (home, XDG folders, mounts),
    multi-select, drag and drop into the queue, queued/inside-queued tags,
    live size counting, and a fit check against free space.
  - *Read* mode: browse a session's catalogue (nothing is read from tape),
    queue files or folders, choose where to restore.
  - *Settings*: block size, verify, encryption (drive via `stenc`, or
    tar piped through gpg / openssl / age with a passphrase or key file),
    mbuffer size, start and refill levels, lock buffer. Saved to
    `~/.config/tape-writer/settings.json`.
  - *Command*: the exact script the button will run, with Copy.
  - Writes always seek to end of data first and never overwrite. The tar
    index (`--index-file`, `-vv`) goes to
    `~/.local/share/tape-writer/<serial>/file-N.txt`, and sessions to
    `meta.json`. A failed write is recorded as incomplete and its items
    go back into the queue.
  - The jobs bar shows phase, bytes, rate, buffer fill and time left from
    `dd status=progress` and mbuffer.
- **History**: every finished job (drive commands, health checks, writes,
  restores, scans, erases, barcodes; not the automatic `mt status` and
  cartridge-memory reads) with when, tape, size, time taken and a one-line
  result (the error line for failures). Filters (Writes, Restores & Scans,
  Drive, Problems), search, and each job's console output read back from
  its log. Saved to `~/.local/share/tape-writer/history.json` (last 2000).
- Placeholders for Library, Find Files, Preferences.

## Layout

```
docs/SPEC.md             the specification
design/                  HTML mockups and screenshots the app is built from
build.rs                 compiles data/resources.gresource.xml (icons)
data/style.css           the little app-specific CSS
data/icons/…             app icon, plus tape-cartridge, tape-library, drive-health, read-write
src/main.rs              resources, CSS, icon theme, run
src/config.rs            app id, device, runner mode, data paths
src/drive.rs             DriveCommand → shell command; `mt status` parser (+ tests)
src/health.rs            health check script; sg_inq/sg_logs parser (+ tests)
src/history.rs           finished-job history: entries, filters, history.json (+ tests)
src/testdata/            real output from the HP Ultrium 5 drive, for tests
src/jobs/mod.rs          Job, Outcome, RunnerEvent
src/jobs/output.rs       \r/\n line splitter, mbuffer parser, [exit N] (+ tests)
src/jobs/runner.rs       systemd-run / direct start, log tailing, cancel (+ test)
src/ui/window.rs         main window, sidebar, toasts, About
src/ui/jobs_bar.rs       queue + jobs bar component + console dialog
src/settings.rs          write/restore settings, saved as JSON (+ tests)
src/tape_info.rs         sg_read_attr/tapeinfo scripts + parser, barcodes (+ tests)
src/catalogue.rs         per-tape meta.json, tar index parser and tree (+ tests)
src/pipeline.rs          write/verify/restore/scan scripts (+ round-trip test)
src/queue.rs             write/restore queues, dedup rules, sizes (+ tests)
src/ui/read_write/mod.rs Read & Write page: model, messages, jobs, catalogue updates
src/ui/read_write/view.rs  its widgets and refresh
src/ui/read_write/fs.rs    directory listing and places
src/ui/read_write/dialogs.rs  Tape Info, barcode, erase, file choosers
src/ui/health_page.rs    Drive Health page
src/ui/history_page.rs   History page and finished-job console
src/ui/pages.rs          sidebar sections and placeholder pages
src/ui/screenshots.rs    README screenshots (TAPE_WRITER_SCREENSHOTS=<dir>)
tools/screenshots.sh     regenerates docs/screenshots/ with demo data
tools/install.sh         installs the app, .desktop file and icons into ~/.local
tools/release.sh         builds the release tarball into target/dist/
```

Rename the app id (`io.github.agoris.TapeWriter`) in `src/config.rs`,
`data/resources.gresource.xml` and the `.desktop` file before publishing.

## Next steps (roughly in SPEC order)

1. **Spanning** a write across tapes (SPEC §6.1, unverified per §11.1):
   not built yet. A write that doesn't fit is refused.
2. **Re-attach** to running `tape-writer-*` units on startup (SPEC §4.1).
   Until then, a write that finishes while the app is closed isn't added to
   the catalogue (use *Scan* afterwards).
3. **Secrets**: passphrases go to a 0600 file in
   `$XDG_RUNTIME_DIR/tape-writer/` that is deleted when the job ends. Better:
   systemd credentials (`LoadCredential=`), never `--setenv`, which
   `systemctl show` reveals.
4. **Root access** via a polkit policy for anything the `tape` group can't do.
5. Desktop notifications when a job finishes or needs the next tape.
