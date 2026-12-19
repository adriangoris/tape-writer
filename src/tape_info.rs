//! Cartridge memory (`sg_read_attr`) and drive state (`tapeinfo`), SPEC §9.

use crate::drive::shell_quote;

/// The Tape Info job: cartridge memory, then drive state.
pub fn script(sg: &str) -> String {
    let sg = shell_quote(sg);
    format!("sg_read_attr {sg}\necho '[tapeinfo]'\ntapeinfo -f {sg}")
}

/// Set (or clear, with an empty value) the barcode and description in
/// cartridge memory, then read the barcode back.
pub fn barcode_script(sg: &str, barcode: &str, label: &str) -> String {
    let sg = shell_quote(sg);
    let mut s = format!(
        "sg_write_attr {sg} {}",
        shell_quote(&format!("Barcode={barcode}"))
    );
    if !label.is_empty() {
        s.push(' ');
        s.push_str(&shell_quote(&format!("UserLabel={label}")));
    }
    s.push_str(&format!("\nsg_read_attr -f 0x806 {sg}"));
    s
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TapeInfo {
    /// Factory medium serial number: the catalogue key (SPEC §4.2).
    pub serial: Option<String>,
    pub barcode: Option<String>,
    pub user_label: Option<String>,
    pub manufacturer: Option<String>,
    /// YYYYMMDD
    pub manufacture_date: Option<String>,
    pub density_code: Option<u8>,
    pub length_m: Option<u64>,
    pub max_capacity_mib: Option<u64>,
    pub remaining_mib: Option<u64>,
    pub load_count: Option<u64>,
    pub init_count: Option<u64>,
    pub written_mib: Option<u64>,
    pub read_mib: Option<u64>,
    pub tapealert_flags: Option<String>,
    // From tapeinfo.
    pub vendor: Option<String>,
    pub product: Option<String>,
    pub drive_serial: Option<String>,
    pub ready: Option<bool>,
    pub compression: Option<bool>,
    pub block_position: Option<u64>,
    pub bop: Option<bool>,
    /// Everything as printed, for the Tape Info dialog.
    pub raw: Vec<(String, String)>,
}

impl TapeInfo {
    pub fn media_name(&self) -> Option<&'static str> {
        crate::drive::density_name(self.density_code?)
    }

    pub fn capacity_bytes(&self) -> Option<u64> {
        self.max_capacity_mib.map(|m| m * 1024 * 1024)
    }

    /// Display name: barcode, else the serial.
    pub fn name(&self) -> Option<&str> {
        self.barcode.as_deref().or(self.serial.as_deref())
    }

    /// Times the whole tape has been written: lifetime MiB written ÷ capacity.
    pub fn full_tape_writes(&self) -> Option<f64> {
        let cap = self.max_capacity_mib.filter(|&c| c > 0)?;
        Some(self.written_mib? as f64 / cap as f64)
    }
}

pub fn parse(text: &str) -> TapeInfo {
    let mut t = TapeInfo::default();
    let mut in_tapeinfo = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line == "[tapeinfo]" {
            in_tapeinfo = true;
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let k = k.trim();
        // tapeinfo quotes strings: 'HP      '
        let v = v.trim().trim_matches('\'').trim();
        if k.is_empty() || k.starts_with('$') || k.starts_with('>') {
            continue;
        }
        let text = || Some(v.to_string()).filter(|v| !v.is_empty());
        let num = || v.split_whitespace().next().and_then(|n| n.parse().ok());
        let yes = || Some(v.eq_ignore_ascii_case("yes"));
        if in_tapeinfo {
            match k {
                "Vendor ID" => t.vendor = text(),
                "Product ID" => t.product = text(),
                "SerialNumber" => t.drive_serial = text(),
                "Ready" => t.ready = yes(),
                "DataCompEnabled" => t.compression = yes(),
                "Block Position" => t.block_position = num(),
                "BOP" => t.bop = yes(),
                _ => {}
            }
        } else {
            match k {
                "Medium serial number" => t.serial = text(),
                "Barcode" => t.barcode = text(),
                "User medium text label" => t.user_label = text(),
                "Medium manufacturer" => t.manufacturer = text(),
                "Medium manufacture date" => t.manufacture_date = text(),
                "Medium density code" | "Format density code" if t.density_code.is_none() => {
                    t.density_code = v
                        .strip_prefix("0x")
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                }
                "Medium length [m]" => t.length_m = num(),
                "Maximum capacity in partition [MiB]" => t.max_capacity_mib = num(),
                "Remaining capacity in partition [MiB]" => t.remaining_mib = num(),
                "Load count" => t.load_count = num(),
                "Initialization count" => t.init_count = num(),
                "Total MiB written in medium life" => t.written_mib = num(),
                "Total MiB read in medium life" => t.read_mib = num(),
                "TapeAlert flags" => t.tapealert_flags = text(),
                _ => {}
            }
        }
        if !v.is_empty() && !k.starts_with("Vendor specific") {
            t.raw.push((k.to_string(), v.to_string()));
        }
    }
    t
}

/// Barcode rule (SPEC §7): 6 characters A–Z/0–9, then L5, L6 or LW.
pub fn valid_barcode(b: &str) -> bool {
    b.len() == 8
        && b[..6]
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && matches!(&b[6..], "L5" | "L6" | "LW")
}

/// The barcode suffix for a density code.
pub fn barcode_suffix(density: Option<u8>) -> &'static str {
    match density {
        Some(0x58) => "L5",
        _ => "L6",
    }
}

/// "Next Free" (SPEC §7): highest number in `prefix` + 1, from barcodes
/// already in the catalogue. `ARC` + [`ARC041L6`, `ARC044L6`] → `ARC045`.
pub fn next_free(prefix: &str, existing: &[String], suffix: &str) -> String {
    let next = existing
        .iter()
        .filter_map(|b| b.strip_prefix(prefix))
        .filter_map(|rest| rest.get(..6 - prefix.len())?.parse::<u32>().ok())
        .max()
        .map_or(1, |n| n + 1);
    let width = 6 - prefix.len();
    format!("{prefix}{next:0width$}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LTO5: &str = include_str!("testdata/tape_info_lto5.txt");

    #[test]
    fn parses_real_lto5_cartridge() {
        let t = parse(LTO5);
        assert_eq!(t.serial.as_deref(), Some("EU15VFYJFL"));
        assert_eq!(t.barcode, None);
        assert_eq!(t.manufacturer.as_deref(), Some("FUJIFILM"));
        assert_eq!(t.manufacture_date.as_deref(), Some("20150204"));
        assert_eq!(t.density_code, Some(0x58));
        assert_eq!(t.media_name(), Some("LTO-5"));
        assert_eq!(t.max_capacity_mib, Some(1_541_692));
        assert_eq!(t.load_count, Some(20));
        assert_eq!(t.written_mib, Some(1_600_091));
        assert_eq!(t.length_m, Some(846));
        assert_eq!(t.vendor.as_deref(), Some("HP"));
        assert_eq!(t.product.as_deref(), Some("Ultrium 5-SCSI"));
        assert_eq!(t.compression, Some(false));
        assert_eq!(t.ready, Some(true));
        assert_eq!(t.name(), Some("EU15VFYJFL"));
        assert!((t.full_tape_writes().unwrap() - 1.04).abs() < 0.01);
    }

    #[test]
    fn reads_barcode_once_set() {
        let t = parse(&LTO5.replace("  Volume identifier: ", "  Barcode: ARC044L5"));
        assert_eq!(t.barcode.as_deref(), Some("ARC044L5"));
        assert_eq!(t.name(), Some("ARC044L5"));
    }

    #[test]
    fn barcode_rules() {
        assert!(valid_barcode("ARC044L6"));
        assert!(valid_barcode("000001LW"));
        assert!(!valid_barcode("arc044L6"));
        assert!(!valid_barcode("ARC44L6"));
        assert!(!valid_barcode("ARC044L7"));
        let existing = vec!["ARC041L6".to_string(), "ARC044L6".into(), "BAK100L6".into()];
        assert_eq!(next_free("ARC", &existing, "L6"), "ARC045L6");
        assert_eq!(next_free("NEW", &existing, "L5"), "NEW001L5");
    }

    #[test]
    fn barcode_script_quotes_label() {
        assert_eq!(
            barcode_script("/dev/sg0", "ARC044L5", "Camera raw 2026"),
            "sg_write_attr /dev/sg0 Barcode=ARC044L5 'UserLabel=Camera raw 2026'\nsg_read_attr -f 0x806 /dev/sg0"
        );
    }
}
