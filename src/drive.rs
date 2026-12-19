//! Drive control commands (SPEC §6) and parsing of `mt status` output.
//!
//! Everything here is plain Rust with no GTK, so it can be unit-tested.

/// One-shot drive operations. Each becomes a job (SPEC §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveCommand {
    Load,
    Rewind,
    Eject,
    SeekToEnd,
    Status,
    Compression(bool),
}

impl DriveCommand {
    /// Human-readable job title shown in the jobs bar and history.
    pub fn title(self) -> &'static str {
        match self {
            DriveCommand::Load => "Load tape",
            DriveCommand::Rewind => "Rewind",
            DriveCommand::Eject => "Eject",
            DriveCommand::SeekToEnd => "Seek to end of data",
            DriveCommand::Status => "Read drive status",
            DriveCommand::Compression(true) => "Turn hardware compression on",
            DriveCommand::Compression(false) => "Turn hardware compression off",
        }
    }

    /// The shell command for this action, exactly as shown to the user.
    pub fn script(self, device: &str) -> String {
        let dev = shell_quote(device);
        match self {
            DriveCommand::Load => format!("mt -f {dev} load"),
            DriveCommand::Rewind => format!("mt -f {dev} rewind"),
            DriveCommand::Eject => format!("mt -f {dev} offline"),
            DriveCommand::SeekToEnd => format!("mt -f {dev} eod"),
            DriveCommand::Status => format!("mt -f {dev} status"),
            DriveCommand::Compression(on) => {
                format!("mt -f {dev} compression {}", if on { 1 } else { 0 })
            }
        }
    }

    /// Whether the drive state should be re-read after this command.
    pub fn changes_position(self) -> bool {
        !matches!(self, DriveCommand::Status)
    }
}

/// Quote a value for `bash -c`. Plain paths are left as they are.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Media generation from a SCSI density code, e.g. 0x5a → "LTO-6".
pub fn density_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x40 => "LTO-1",
        0x42 => "LTO-2",
        0x44 => "LTO-3",
        0x46 => "LTO-4",
        0x58 => "LTO-5",
        0x5a => "LTO-6",
        0x5c => "LTO-7",
        0x5d => "LTO-7 Type M",
        0x5e => "LTO-8",
        0x60 => "LTO-9",
        _ => return None,
    })
}

/// Native capacity in bytes for a density code (SPEC §2).
pub fn native_capacity(code: u8) -> Option<u64> {
    Some(match code {
        0x58 => 1_500_000_000_000,
        0x5a => 2_500_000_000_000,
        0x5c => 6_000_000_000_000,
        0x5e => 12_000_000_000_000,
        0x60 => 18_000_000_000_000,
        _ => return None,
    })
}

/// What `mt status` tells us about the drive and cartridge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriveStatus {
    /// A cartridge is loaded and the drive is ready (`ONLINE` bit).
    pub online: bool,
    /// Door open / no cartridge (`DR_OPEN` bit).
    pub door_open: bool,
    pub at_bot: bool,
    pub at_eod: bool,
    pub write_protected: bool,
    pub file_number: Option<i64>,
    pub block_number: Option<i64>,
    pub density_code: Option<u8>,
}

impl DriveStatus {
    /// Media generation from the density code, e.g. "LTO-6".
    pub fn media_name(&self) -> Option<&'static str> {
        density_name(self.density_code?)
    }

    /// "File 3, block 0" / "Beginning of tape" style position text.
    pub fn position_text(&self) -> String {
        if !self.online {
            return "—".into();
        }
        if self.at_bot {
            return "Beginning of tape".into();
        }
        let pos = match (self.file_number, self.block_number) {
            (Some(f), Some(b)) if f >= 0 && b >= 0 => format!("File {f}, block {b}"),
            (Some(f), _) if f >= 0 => format!("File {f}"),
            _ => "Unknown".into(),
        };
        if self.at_eod {
            format!("{pos} (end of data)")
        } else {
            pos
        }
    }
}

/// Parse the output of `mt -f /dev/nst0 status` (mt-st).
///
/// Typical output:
/// ```text
/// SCSI 2 tape drive:
/// File number=0, block number=0, partition=0.
/// Tape block size 0 bytes. Density code 0x5a (LTO-6).
/// Soft error count since last status=0
/// General status bits on (41010000):
///  BOT ONLINE IM_REP_EN
/// ```
/// TODO(SPEC §11.3): confirm the exact fields on the HP Ultrium 6 drive.
pub fn parse_mt_status(text: &str) -> DriveStatus {
    let mut st = DriveStatus::default();
    let mut in_bits = false;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("File number=") {
            let mut parts = rest.split(',');
            st.file_number = parts.next().and_then(|v| v.trim().parse().ok());
            st.block_number = parts
                .next()
                .and_then(|p| p.trim().strip_prefix("block number="))
                .and_then(|v| v.trim().trim_end_matches('.').parse().ok());
        }
        if let Some(idx) = line.find("Density code 0x") {
            let hex: String = line[idx + "Density code 0x".len()..]
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            st.density_code = u8::from_str_radix(&hex, 16).ok().filter(|&c| c != 0);
        }
        if line.starts_with("General status bits on") {
            in_bits = true;
            continue;
        }
        if in_bits {
            for bit in line.split_whitespace() {
                match bit {
                    "ONLINE" => st.online = true,
                    "DR_OPEN" => st.door_open = true,
                    "BOT" => st.at_bot = true,
                    "EOD" => st.at_eod = true,
                    "WR_PROT" => st.write_protected = true,
                    _ => {}
                }
            }
        }
    }
    st
}

/// Script that erases the tape in `device`.
///
/// Quick: SCSI ERASE(6) with LONG=0 at the start of the tape, sent with
/// `sg_raw` to the drive's generic device `sg`. The drive writes
/// end-of-data there, so the tape reads as blank. (`mt erase` is always a
/// long erase, and writing a filemark instead leaves an empty first file.)
///
/// Secure: the long erase, which overwrites the whole tape and takes hours.
pub fn erase_script(device: &str, sg: &str, secure: bool) -> String {
    let dev = shell_quote(device);
    let erase = if secure {
        format!("mt -f {dev} erase")
    } else {
        format!(
            "sg_raw -t 120 {} 19 00 00 00 00 00  # ERASE(6), short: write end-of-data here",
            shell_quote(sg)
        )
    };
    format!("set -e\nmt -f {dev} rewind\n{erase}\nmt -f {dev} rewind")
}

#[cfg(test)]
mod tests {

    #[test]
    fn quick_erase_writes_eod_at_the_start() {
        let s = erase_script("/dev/nst0", "/dev/sg0", false);
        assert_eq!(
            s.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split("  #").next().unwrap()).collect::<Vec<_>>(),
            [
                "set -e",
                "mt -f /dev/nst0 rewind",
                "sg_raw -t 120 /dev/sg0 19 00 00 00 00 00",
                "mt -f /dev/nst0 rewind",
            ]
        );
        assert!(!s.contains("weof"));
        let long = erase_script("/dev/nst0", "/dev/sg0", true);
        assert!(long.starts_with("set -e\n") && long.contains("mt -f /dev/nst0 erase\n"));
    }
    use super::*;

    const LOADED: &str = "SCSI 2 tape drive:
File number=0, block number=0, partition=0.
Tape block size 0 bytes. Density code 0x5a (LTO-6).
Soft error count since last status=0
General status bits on (41010000):
 BOT ONLINE IM_REP_EN
";

    const EMPTY: &str = "SCSI 2 tape drive:
File number=-1, block number=-1, partition=0.
Tape block size 0 bytes. Density code 0x0 (default).
Soft error count since last status=0
General status bits on (50000):
 DR_OPEN IM_REP_EN
";

    const AT_EOD: &str = "SCSI 2 tape drive:
File number=4, block number=-1, partition=0.
Tape block size 0 bytes. Density code 0x58 (LTO-5).
Soft error count since last status=0
General status bits on (9010000):
 EOD ONLINE WR_PROT IM_REP_EN
";

    #[test]
    fn parses_loaded_tape() {
        let st = parse_mt_status(LOADED);
        assert!(st.online && st.at_bot && !st.door_open);
        assert_eq!(st.file_number, Some(0));
        assert_eq!(st.block_number, Some(0));
        assert_eq!(st.media_name(), Some("LTO-6"));
        assert_eq!(st.position_text(), "Beginning of tape");
    }

    #[test]
    fn parses_empty_drive() {
        let st = parse_mt_status(EMPTY);
        assert!(!st.online && st.door_open);
        assert_eq!(st.density_code, None);
        assert_eq!(st.position_text(), "—");
    }

    #[test]
    fn parses_end_of_data_and_write_protect() {
        let st = parse_mt_status(AT_EOD);
        assert!(st.online && st.at_eod && st.write_protected);
        assert_eq!(st.media_name(), Some("LTO-5"));
        assert_eq!(st.position_text(), "File 4 (end of data)");
    }

    #[test]
    fn builds_scripts() {
        assert_eq!(
            DriveCommand::Eject.script("/dev/nst0"),
            "mt -f /dev/nst0 offline"
        );
        assert_eq!(
            DriveCommand::Compression(false).script("/dev/nst0"),
            "mt -f /dev/nst0 compression 0"
        );
        assert_eq!(
            DriveCommand::Rewind.script("/dev/my tape"),
            "mt -f '/dev/my tape' rewind"
        );
    }
}
