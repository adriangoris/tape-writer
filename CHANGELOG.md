# Changelog

Tape Writer is in early, active development. Until 1.0, any release may
change how things look and work, and some pages are still placeholders.
Versions follow [Semantic Versioning](https://semver.org); before 1.0 the
minor number goes up for new features and the patch number for fixes.

## [0.1.0] – 2026-12-19

First preview release, for Ubuntu 24.04 (GTK 4.14, libadwaita 1.5) on x86_64.

### Works

- **Read & Write**: drive panel (cartridge, position, write protect,
  hardware compression; Load, Rewind, Eject, Seek to End, Refresh, Tape
  Info, Erase), cartridge memory and barcodes, the tape's sessions from
  its catalogue, and a capacity bar.
  - *Write*: browse local folders and drives, queue files and folders
    (drag and drop), check they fit, then write them as a new tape file
    with a tar index. Writes always append and never overwrite.
  - *Read*: browse a session's catalogue without touching the tape, pick
    files or folders and restore them.
  - Settings for block size, verify, encryption (drive or gpg / openssl /
    age), and mbuffer; shows the exact command before it runs.
- **Jobs**: one at a time from a queue, as `systemd-run --user` units so
  they keep going if the app closes; live progress, cancel, and console
  output.
- **History**: every finished job with when, tape, size, time taken and
  result; filters, search and each job's console.
- **Drive Health**: drive details, TapeAlert flags, cleaning state,
  lifetime statistics and error counters, in two columns.
- App icon, and `tools/install.sh` to install into `~/.local`.

### Not built yet

- Library, Find Files and Preferences pages (placeholders).
- Spanning a write across several tapes; a write that doesn't fit is
  refused.
- Re-attaching to jobs still running after the app restarts.
- Desktop notifications, and a polkit policy for root-only commands.

[0.1.0]: https://github.com/adriangoris/tape-writer/releases/tag/v0.1.0
