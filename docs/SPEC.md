# Tape Writer — Specification

A native Ubuntu desktop app for writing directories to LTO-5 / LTO-6 tape and restoring from it, built around the `tar | mbuffer | dd` workflow already used by hand.

Interactive prototype: [`design/tape-writer-v1.html`](../design/tape-writer-v1.html); the latest main-window design is [`design/main-window.html`](../design/main-window.html). Open it in a browser; every control works against simulated data.

---

## 1. Goals

1. **Replace the hand-typed pipeline** (`sudo tar cf - -b 2048 <dir> | mbuffer -s 1M -m 16G -P 80 | sudo dd of=/dev/nst0 bs=1M`) with a GUI that builds the same command, shows it, and runs it.
2. **Never overwrite data by accident.** Every write appends after the last file on the tape (`mt eod`), and destructive actions need confirmation.
3. **Browse a tape without reading it.** Keep a catalogue of every file written, so folders on a tape can be listed instantly and restores can be planned offline.
4. **Run slow work in the background.** Writes, verifies, restores and scans can take hours. They run as queued jobs that survive closing the window, with live progress and full console output.
5. **Support optional encryption** (drive hardware or tar-stream) and **optional buffering**, without hiding what is actually being run.
6. **Manage cartridges:** barcode (cartridge memory + printed label), wear statistics, hardware compression.

### Non-goals (v1)

- Tape libraries / autoloaders (single standalone drive only).
- LTFS.
- Incremental/differential backup logic (each write is a full tar of the chosen items).
- Windows/macOS.

---

## 2. Platform and hardware

| Item | Value |
|---|---|
| OS | Ubuntu 24.04 LTS or newer |
| Toolkit | GTK 4 + libadwaita (Yaru theme, Ubuntu Sans font) |
| Drives | LTO-5 and LTO-6 (tested model: HP Ultrium 6-SCSI) |
| Tape device | `/dev/nst0` (non-rewinding — required so multiple files can be appended) |
| SCSI generic device | `/dev/sgN` for the same drive, found with `lsscsi -g` (used by `tapeinfo`, `sg_read_attr`, `sg_write_attr`) |

Capacity reference (native, uncompressed):

| Media | Barcode suffix | Capacity | Speed |
|---|---|---|---|
| LTO-5 | `L5` | 1.5 TB | ~140 MB/s |
| LTO-6 | `L6` | 2.5 TB | ~160 MB/s |
| LTO-6 WORM | `LW` | 2.5 TB | ~160 MB/s |

An LTO-6 drive reads and writes LTO-5 tapes; an LTO-5 drive cannot use LTO-6 tapes.

---

## 3. Required tools

| Package (apt) | Tool | Used for |
|---|---|---|
| `mt-st` | `mt` | Drive control: `status`, `rewind`, `eod`, `asf N`, `load`, `offline` (eject), `weof`, `erase`, `compression 0/1`, `defcompression`, `setblk 0` |
| `mtx` | `tapeinfo` | Drive state: ready, block position, BOP, compression enabled, partition size/remaining |
| `sg3-utils` **≥ 1.48** | `sg_read_attr` | Read cartridge memory (MAM): load count, MB written/read in medium life, barcode, serial, capacity |
| `sg3-utils` **≥ 1.48** | `sg_write_attr` | Write MAM attributes: `BarCode=` (0x0806), `UserLabel=` (0x0803) |
| `lsscsi` | `lsscsi -g` | Map `/dev/nst0` to its `/dev/sgN` |
| `tar` (GNU) | `tar` | Archive format. `cvf/xvf/tvf`, `-b 2048` (1 MiB records), `--index-file`, optional `-V` volume label |
| `mbuffer` | `mbuffer` | RAM buffer to keep the drive streaming (`-s -m -P -p -L`), multi-tape volume change (`-n -A -o`) |
| `coreutils` | `dd` | Write/read the tape device with fixed block size (`bs=1M iflag=fullblock`) |
| `stenc` | `stenc` | LTO hardware encryption key management (`-e on -k <key> -a 1`, `-d on`) |
| `age` | `age` | tar-stream encryption (default cipher) |
| `gnupg` | `gpg` | Optional tar-stream cipher (`--symmetric --cipher-algo AES256`) |
| `openssl` | `openssl enc` | Optional tar-stream cipher (`-aes-256-cbc -pbkdf2`) — no integrity check; warn in UI |
| `pv` (optional) | `pv` | Progress measurement when the buffer is off |
| `systemd` | `systemd-run`, `journalctl` | Background job execution and logs |
| `policykit-1` | `pkexec` | Privilege escalation (instead of `sudo`) |

Startup check: on launch, verify each tool exists (and `sg_write_attr --version` ≥ 1.48). Show missing ones with the `apt install` line; disable only the features that depend on them.

Permissions: `/dev/nst*` is normally group `tape`, `/dev/sg*` group `disk`. Offer to add the user to `tape` so plain drive commands need no password; anything still needing root goes through polkit.

---

## 4. Architecture

### 4.1 Job runner (decided: `systemd-run`)

- Every drive operation is a **job**. Jobs run **one at a time** (a tape drive cannot do two things at once) from a FIFO queue.
- Each job is started as a transient unit:
  `systemd-run --user --unit=tape-writer-<id> --collect bash -c '<pipeline>'`
  (or system scope via polkit when root is required).
- The app follows output with `journalctl --user -u tape-writer-<id> -f -o cat` and parses progress (§8).
- Jobs **survive closing the app**. On restart, the app lists `tape-writer-*` units and reattaches.
- Closing the window during a job asks: *Keep running in background* / *Cancel job*.
- Cancel = `systemctl --user stop tape-writer-<id>` (SIGTERM to the pipeline).
- Desktop notification when a job finishes or needs attention (next tape).

### 4.2 Data locations

| Path | Contents |
|---|---|
| `~/.local/share/tape-writer/<medium-serial>/meta.json` | Barcode, description, media type, list of files (sessions) on the tape |
| `~/.local/share/tape-writer/<medium-serial>/file-N.txt` | tar index for tape file N (from `--index-file` or a scan) |
| `~/.local/share/tape-writer/jobs/<id>.log` | Saved console output of finished jobs |
| `~/.config/tape-writer/settings.json` | Defaults: buffer, block size, compression, encryption method, key file paths |

**Catalogue key = factory medium serial number** (MAM, read-only, unique), not the barcode. The barcode is a display name and can be edited without losing the catalogue.

---

## 5. UI layout

Single window, GNOME header bar (title "Tape Writer", subtitle drive model, `/dev/nst0`; main menu; minimise/maximise/close).

1. **Jobs bar** (top). Collapsed: current job name, phase, %, progress bar, bytes done/total, speed, buffer fill, ETA, start time, "N queued" chip, **View console** link. Idle: "No jobs running" + last result. Click to expand: **Running** (with Cancel), **Queued** (move up ↑, remove ×), **Finished** (✓/✕/cancelled, result, time, Console link, Clear).
2. **Drive panel** (left). Status pill (Ready / busy text / No tape), cartridge graphic, Cartridge type, **Barcode (with edit pencil)**, Position, Write protect, **Hardware compression switch**, Drive encryption support. Buttons: Load, Rewind, Eject, Seek to End, Refresh, **Tape Info**, Erase Tape… (two-click confirm).
3. **On This Tape** (right). Used/total bar; list of tape files (number, session name, size, date, "No catalogue" tag); "Next write appends here" row. Clicking a session opens it in Read mode.
4. **Mode switch**: Read | Write.
5. **Left pane — browser.** Write mode: places sidebar (Home, Documents, Videos, mounts, Other Locations), back/forward, path crumbs, search, file list (name/size/modified). Read mode: the tape's catalogue tree, info strip ("listed from catalogue, nothing is read from tape"). Items already queued are tagged **Queued** / **N inside queued**. Ctrl-click multi-select, double-click opens folder or adds file, drag to the right pane, "Add to Queue →" button.
6. **Right pane — queue.** Write Queue / Restore Queue: items with full source path, size, file count, remove ×, Clear All, drop zone. Footer (write): total, counts, Fits / Doesn't fit / Spans N tapes tag, capacity bar (on tape · this write · free). Footer (read): **Restore to** destination.
7. **Settings bar.**
   - Row 1: Block size · Verify after write (Read: Verify checksums) · Encryption on/off · Method (Drive LTO hardware | tar archive) · Cipher (age / GPG / OpenSSL; fixed AES-256-GCM for drive).
   - Passphrase or key (Show/Hide, Key File…), explanatory note per method.
   - Buffer row: **Write buffer** (Off, 1–32 GiB). When not Off also: Start writing when buffer is N% full, Refill below, Lock buffer in RAM, Span across tapes, Up to N tapes. When Off, all of these are hidden.
   - Big red **Write to Tape** / orange **Restore from Tape** button (becomes **Queue …** while a job runs) with caption: size + estimated time, or the reason it is disabled.
8. **Command panel.** The exact command(s) the action will run, in a terminal-style box, with Copy and Show/Hide.
9. **Dialogs / windows:** Tape Information, Edit/New Barcode, Console window (live output, Follow output, Copy).

---

## 6. Actions → commands

`DEV=/dev/nst0`, `SG=/dev/sgN`. All run as jobs (§4.1).

| UI action | Command(s) |
|---|---|
| Load | `mt -f $DEV load` |
| Rewind | `mt -f $DEV rewind` |
| Eject | `mt -f $DEV offline` |
| Seek to End | `mt -f $DEV eod` |
| Refresh | `mt -f $DEV status` + `tapeinfo -f $SG` |
| Tape Info | `tapeinfo -f $SG` and `sg_read_attr $SG` |
| Hardware compression on/off | `mt -f $DEV compression 1` / `0` |
| Erase Tape (quick, default) | `mt -f $DEV rewind && mt -f $DEV weof 1` (logically empties the tape in seconds) |
| Erase Tape (secure, option) | `mt -f $DEV rewind && mt -f $DEV erase` (full-length erase, takes hours) |
| Edit / create barcode | `sg_write_attr $SG BarCode=ARC044L6 "UserLabel=<description>"`, then `sg_read_attr -f 0x806 $SG` to confirm |
| Clear barcode | `sg_write_attr $SG BarCode=` |
| Scan session N (no catalogue) | `mt -f $DEV asf N-1 && dd if=$DEV bs=1M iflag=fullblock \| [decrypt \|] tar tvf - -b 2048 > file-N.txt` |

### 6.1 Write pipeline

Built from settings; shown verbatim in the Command panel.

```
mt -f $DEV compression {0|1}
mt -f $DEV eod                                   # always append, never overwrite
tar cvf - -b {B} --index-file=<catalogue>/file-{N}.txt <items…> \
  [| <encrypt>] \
  | mbuffer -s {S} -m {M} -P {P} [-p {R}] [-L] \
  | dd of=$DEV bs={S} iflag=fullblock
```

| Setting | Effect |
|---|---|
| Block size 64K/256K/512K/1M | tar `-b` = bytes/512 (1 MiB → `-b 2048`); mbuffer `-s`; dd `bs` |
| Write buffer Off | No mbuffer. No encryption: `tar cvf $DEV -b {B} …` directly. tar encryption: `tar … \| <encrypt> \| dd of=$DEV …` |
| Span across tapes | mbuffer writes the device itself so it detects end of tape: `\| mbuffer … -f -n {tapes} -A "tape-writer --next-tape" -o $DEV` (no dd). App pauses the job and shows "Tape full, insert next tape, Continue". |
| Encryption: tar + age | `\| age -p` (passphrase) or `\| age -R <recipients>` (key file) |
| Encryption: tar + GPG | `\| gpg --symmetric --cipher-algo AES256` |
| Encryption: tar + OpenSSL | `\| openssl enc -aes-256-cbc -salt -pbkdf2 -pass env:TAPE_PASS` |
| Encryption: drive | before writing: `stenc -f $DEV -e on -k <key> -a 1` |
| Turning on tar encryption | app also turns hardware compression off (encrypted data does not compress) |
| Verify after write | `mt -f $DEV asf {N-1}` then `dd if=$DEV bs={S} iflag=fullblock [\| decrypt] \| tar tf - -b {B} > /dev/null` |

Passphrases are never placed on the command line; pass via environment or a pty prompt.

### 6.2 Restore pipeline

Per tape file containing selected items, in tape order:

```
[stenc -f $DEV -d on -k <key>]
mt -f $DEV asf {N-1}
dd if=$DEV bs={S} iflag=fullblock [| mbuffer -s {S} -m {M}] [| <decrypt>] \
  | tar xvf - -b {B} -C <destination> [member paths…]
```

No member paths = restore the whole session. tar still reads from the start of that tape file until it has found the members.

Decrypt: `age -d [-i <identity>]`, `gpg --decrypt`, `openssl enc -d -aes-256-cbc -pbkdf2 -pass env:TAPE_PASS`.

---

## 7. Rules and validation

- **Fits check:** free = capacity − sum(sessions on tape) − queued writes. Disable Write with "Doesn't fit: remove X" unless spanning; with spanning, require tapes needed ≤ Up to N.
- **Write disabled when:** no tape, empty queue, encryption on with no passphrase/key file, doesn't fit. Caption states the reason.
- **Queueing:** while any job runs, Write/Restore/drive buttons add jobs to the queue instead of being disabled. A queued job whose preconditions fail when it starts (no tape, doesn't fit) is skipped and recorded in Finished.
- **Queue de-duplication:** adding an item already queued (or inside a queued folder) is ignored. Adding a parent removes queued children.
- **Erase:** two clicks within 4 s. Disabled when the tape has no files.
- **Barcode:** 6 characters `[A-Z0-9]` + media suffix (`L5`, `L6`, `LW`); uppercase forced; reject duplicates found in the catalogue; "Next Free" = highest number in the same 3-letter prefix + 1.
- **Cancel write:** items go back to the write queue; partial tape file is left (next write still appends after `eod`; mark it as incomplete in the catalogue).

---

## 8. Progress and console parsing

| Source | Parsed for |
|---|---|
| tar `-v` stdout (one path per member) | Current file, files done (vs. count from pre-scan) |
| mbuffer stderr status line (`in @ … out @ … total, buffer N% full`) | Throughput, bytes done, buffer fill |
| mbuffer `summary:` line | Final size and average rate |
| dd `records in/out`, `bytes … copied` | Final byte count; must equal expected |
| exit status of each pipeline stage (`set -o pipefail`) | Job success / failure |
| `pv -n` (buffer off) | Bytes done |

Before writing, walk the source items once to get total bytes and file count (for % and ETA).

Console window shows the raw combined output (commands prefixed `$`, continuation lines `>`), last ~200 file lines plus "… N earlier lines", live mbuffer line, final summary and `[exit N]`. Saved per job.

---

## 9. Tape Information dialog

From `sg_read_attr` (cartridge memory): Barcode, Medium serial number, Medium manufacture date, Load count, Initialization count, Total MB written in medium life, Total MB read in medium life, Total MB written/read in current/last load, Remaining capacity in partition [MiB], Maximum capacity in partition [MiB], Format density code (0x5a = LTO-6), Medium length, TapeAlert flags, User medium text label.

From `tapeinfo`: Vendor/Product, Revision, Serial, Ready, DataCompEnabled, Block Position, BOP, BlockSize.

Summary tiles: Load count, Written lifetime, Read lifetime, Full-tape writes (= MB written in life ÷ capacity). Buttons: Show Raw Output, Copy Report, Refresh.

---

## 10. Encryption guidance (shown in UI notes)

| | Drive (LTO hardware) | tar + age/GPG | None |
|---|---|---|---|
| Where | In the drive, per block, AES-256-GCM | On the host, whole stream | — |
| CPU | None | age/OpenSSL fine at 160 MB/s; GPG may bottleneck | None |
| Hardware compression | Works | Useless (turned off) | Works |
| Damage on tape | Localised | Can lose the rest of that tape file | Localised (tar resyncs per file) |
| Read back needs | LTO-4+ drive with encryption + `stenc` + key | Any LTO drive + tar + same tool + key | Any LTO drive + tar |

Recommendation surfaced in UI: none for media/models, encrypt private sets, prefer encryption for off-site tapes.

---

## 11. Open questions / to verify on real hardware

1. **mbuffer `-A` with a pipe:** confirm volume change only triggers when mbuffer writes the device (`-o $DEV`), not when its output goes to `| dd`.
2. **mbuffer `-v 1400G`** in the existing command: `-v` appears to be verbosity, not volume size; confirm and remove.
3. **Field names** of `tapeinfo` and `sg_read_attr` output on the HP Ultrium 6 before parsing them.
4. **Ubuntu `sg3-utils` version** ≥ 1.48 (`sg_write_attr` exists); otherwise use a newer package.
5. **`stenc` flags** for the installed version (`-e on -k -a 1`, `-d on`).
6. **Hardware compression persistence:** whether `mt compression 0` survives tape load/reboot; if not, set it at the start of every write (already in the pipeline) and/or via `/etc/stinit.def`.
7. **Quick erase** (`weof` at BOT) behaviour with `mt eod` on this drive.
8. **Per-file encryption** (encrypt each file inside a plain tar, e.g. via a Python `tarfile` helper with age) — possible v2 method.

---

## 12. Reference: original command

```
sudo tar cf - -b 2048 /mnt/truenas/movies/TAPE_4/ | mbuffer -s 1M -m 16G -P 80 | sudo dd of=/dev/nst0 bs=1M
```

Equivalent default in the app (buffer 16 GiB, block 1 MiB, start at 80 %, no encryption, no verify), plus `mt compression`, `mt eod`, `--index-file` and `iflag=fullblock`.
