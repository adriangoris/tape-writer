//! Drive health: the drive's own statistics, TapeAlert flags and error
//! counters, read with sg3-utils from the SCSI generic device.
//!
//! Plain Rust with no GTK, so it can be unit-tested against real output
//! (`src/testdata/`).

use std::path::Path;

use crate::drive::shell_quote;

/// The SCSI generic device (`/dev/sgN`) for a tape device such as
/// `/dev/nst0`, from sysfs. Override with `TAPE_WRITER_SG`.
pub fn sg_device(tape_device: &str) -> Option<String> {
    if let Ok(sg) = std::env::var("TAPE_WRITER_SG") {
        return Some(sg);
    }
    let name = Path::new(tape_device).file_name()?.to_str()?;
    let dir = Path::new("/sys/class/scsi_tape")
        .join(name)
        .join("device/scsi_generic");
    let entry = std::fs::read_dir(dir).ok()?.flatten().next()?;
    Some(format!("/dev/{}", entry.file_name().to_str()?))
}

/// The health check job, exactly as shown in the console.
pub fn script(sg: &str) -> String {
    let sg = shell_quote(sg);
    format!(
        "sg_turs {sg} >/dev/null 2>&1  # clears the one-off 'unit attention' after a tape change
sg_inq {sg}
sg_vpd -p sn {sg}
sg_logs -p 0x14 {sg}  # device statistics
sg_logs -p 0x2e {sg}  # TapeAlert (reading clears the flags)
sg_logs -p 0x0d {sg}  # temperature
sg_logs -p 0x02 {sg}  # write error counters
sg_logs -p 0x03 {sg}  # read error counters
sg_logs -p 0x0c {sg}  # sequential access: cleaning"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub name: String,
    pub severity: Severity,
}

impl Alert {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            severity: alert_severity(name),
        }
    }

    pub fn is_cleaning(&self) -> bool {
        let n = self.name.to_ascii_lowercase();
        n.contains("cleaning")
    }

    /// What to do about it, for the commonest flags.
    pub fn advice(&self) -> Option<&'static str> {
        Some(match self.name.as_str() {
            "Cleaning required" | "Cleaning requested" => {
                "Load a cleaning cartridge. The drive ejects it when done."
            }
            "Expired cleaning media" => "The cleaning cartridge is used up. Use a new one.",
            "Invalid cleaning tape" => "That isn't a cleaning cartridge this drive accepts.",
            "Cleaning media" => "A cleaning cartridge is loaded.",
            "Media life" | "Nearing media life" => {
                "The tape is near the end of its life. Copy its data to a new tape."
            }
            "Read warning" | "Write warning" => {
                "The drive had trouble with this tape. Clean the drive; if it repeats, retire the tape."
            }
            "Read failure" | "Write failure" | "Media" => {
                "The tape may be damaged. Clean the drive and try another tape."
            }
            "Not data grade" => "This tape isn't data grade. Use another tape.",
            "Unsupported format" => "This drive can't read this tape's format.",
            "Drive temperature" => "The drive is too hot. Check its airflow.",
            "Cooling fan failing" => "The drive's fan is failing. Get the drive serviced.",
            "Hardware A" | "Hardware B" | "Predictive failure" | "Diagnostics required" => {
                "The drive has a hardware fault. Power-cycle it; if it stays, get it serviced."
            }
            _ => return None,
        })
    }
}

/// Severity from SSC-4 Annex A, keyed by the names sg_logs prints.
fn alert_severity(name: &str) -> Severity {
    match name {
        "Cleaning media" | "Write protect" | "No removal" | "Read only format"
        | "Retension requested" | "Lost statistics" => Severity::Info,
        "Hard error"
        | "Media"
        | "Read failure"
        | "Write failure"
        | "Media life"
        | "Unrecoverable mechanical cartridge failure"
        | "Forced eject"
        | "Cleaning required"
        | "Hardware A"
        | "Hardware B"
        | "Eject media"
        | "Predictive failure"
        | "Loading failure"
        | "Unrecoverable unload failure"
        | "Firmware failure"
        | "Tape system area write failure"
        | "Tape system area read failure" => Severity::Critical,
        _ => Severity::Warning,
    }
}

/// Lifetime counters from the Device statistics log page (0x14).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lifetime {
    pub loads: Option<u64>,
    pub cleanings: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub head_hours: Option<u64>,
    pub metres: Option<u64>,
    pub power_cycles: Option<u64>,
    pub head_hours_since_cleaning: Option<u64>,
    pub hard_write_errors: Option<u64>,
    pub hard_read_errors: Option<u64>,
}

/// Write or read error counter page (0x02 / 0x03).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorCounters {
    pub corrected: Option<u64>,
    pub uncorrected: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthReport {
    pub vendor: Option<String>,
    pub product: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub lifetime: Lifetime,
    pub temperature_c: Option<i64>,
    /// TapeAlert flags that are set.
    pub alerts: Vec<Alert>,
    /// From the Sequential access page; `None` if the drive didn't say.
    pub cleaning_required: Option<bool>,
    pub write_errors: ErrorCounters,
    pub read_errors: ErrorCounters,
    /// Whether the TapeAlert page was read at all.
    pub tapealert_read: bool,
    /// First error message in the output, e.g. "Permission denied".
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Healthy,
    NeedsCleaning,
    Warning,
    Critical,
}

impl HealthReport {
    /// Whether the output held anything to show.
    pub fn is_empty(&self) -> bool {
        self.product.is_none() && self.lifetime == Lifetime::default() && !self.tapealert_read
    }

    pub fn needs_cleaning(&self) -> bool {
        self.cleaning_required == Some(true)
            || self
                .alerts
                .iter()
                .any(|a| matches!(a.name.as_str(), "Cleaning required" | "Cleaning requested"))
    }

    pub fn verdict(&self) -> Verdict {
        let worst = self
            .alerts
            .iter()
            .filter(|a| !a.is_cleaning())
            .map(|a| a.severity)
            .max();
        match worst {
            Some(Severity::Critical) => Verdict::Critical,
            Some(Severity::Warning) => Verdict::Warning,
            _ if self.needs_cleaning() => Verdict::NeedsCleaning,
            _ => Verdict::Healthy,
        }
    }

    /// "HP Ultrium 5-SCSI"
    pub fn model(&self) -> Option<String> {
        match (&self.vendor, &self.product) {
            (Some(v), Some(p)) => Some(format!("{v} {p}")),
            (None, Some(p)) => Some(p.clone()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Inquiry,
    Serial,
    Statistics,
    TapeAlert,
    Temperature,
    WriteErrors,
    ReadErrors,
    SequentialAccess,
}

/// Parse the combined output of [`script`].
pub fn parse(text: &str) -> HealthReport {
    let mut r = HealthReport::default();
    let mut section = Section::None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        // Section headers.
        let next = if line.starts_with("standard INQUIRY") {
            Some(Section::Inquiry)
        } else if line.starts_with("Unit serial number VPD page") {
            Some(Section::Serial)
        } else if line.starts_with("Device statistics log page") {
            Some(Section::Statistics)
        } else if line.starts_with("TapeAlert log page") {
            r.tapealert_read = true;
            Some(Section::TapeAlert)
        } else if line.starts_with("Temperature log page") {
            Some(Section::Temperature)
        } else if line.starts_with("Write error counter log page") {
            Some(Section::WriteErrors)
        } else if line.starts_with("Read error counter log page") {
            Some(Section::ReadErrors)
        } else if line.starts_with("Sequential access device log page") {
            Some(Section::SequentialAccess)
        } else {
            None
        };
        if let Some(s) = next {
            section = s;
            continue;
        }

        if r.error.is_none()
            && (line.contains("Permission denied")
                || line.starts_with("error ")
                || (line.starts_with("sg_") && line.contains(" failed:"))
                || line.contains("command not found"))
        {
            r.error = Some(line.to_string());
        }

        match section {
            Section::None => {}
            Section::Inquiry => {
                if let Some((k, v)) = split(line, ':') {
                    let v = Some(v.to_string()).filter(|v| !v.is_empty());
                    match k {
                        "Vendor identification" => r.vendor = v,
                        "Product identification" => r.product = v,
                        "Product revision level" => r.firmware = v,
                        _ => {}
                    }
                }
            }
            Section::Serial => {
                if let Some(("Product serial number", v)) = split(line, ':') {
                    r.serial = Some(v.to_string()).filter(|v| !v.is_empty());
                }
            }
            Section::Statistics => {
                if let Some((k, v)) = split(line, ':') {
                    let n = number(v);
                    let l = &mut r.lifetime;
                    match k {
                        "Lifetime media loads" => l.loads = n,
                        "Lifetime cleaning operations" => l.cleanings = n,
                        "Lifetime power on hours" => l.power_on_hours = n,
                        "Lifetime media motion (head) hours" => l.head_hours = n,
                        "Lifetime metres of tape processed" => l.metres = n,
                        "Lifetime power cycles" => l.power_cycles = n,
                        "Media motion (head) hours since last successful cleaning operation" => {
                            l.head_hours_since_cleaning = n
                        }
                        "Hard write errors" => l.hard_write_errors = n,
                        "Hard read errors" => l.hard_read_errors = n,
                        _ => {}
                    }
                }
            }
            Section::TapeAlert => {
                if let Some((name, v)) = split(line, ':') {
                    if !name.starts_with("Reserved") && number(v).is_some_and(|n| n != 0) {
                        r.alerts.push(Alert::new(name));
                    }
                }
            }
            Section::Temperature => {
                if let Some(("Current temperature", v)) = split(line, '=') {
                    r.temperature_c = v
                        .split_whitespace()
                        .next()
                        .and_then(|n| n.parse().ok());
                }
            }
            Section::WriteErrors | Section::ReadErrors => {
                if let Some((k, v)) = split(line, '=') {
                    let c = if section == Section::WriteErrors {
                        &mut r.write_errors
                    } else {
                        &mut r.read_errors
                    };
                    match k {
                        "Total errors corrected" => c.corrected = number(v),
                        "Total uncorrected errors" => c.uncorrected = number(v),
                        _ => {}
                    }
                }
            }
            Section::SequentialAccess => {
                if line.starts_with("Cleaning action not required") {
                    r.cleaning_required = Some(false);
                } else if line.starts_with("Cleaning action required") {
                    r.cleaning_required = Some(true);
                }
            }
        }
    }
    r
}

/// "Key: value" → ("Key", "value"), both trimmed.
fn split(line: &str, sep: char) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(sep)?;
    Some((k.trim(), v.trim()))
}

fn number(v: &str) -> Option<u64> {
    v.split_whitespace().next()?.parse().ok()
}

/// 1212192 → "1,212,192"
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 43889 → "43,889 hours (5.0 years)"
pub fn hours_text(h: u64) -> String {
    let unit = if h == 1 { "hour" } else { "hours" };
    if h >= 24 * 365 {
        format!("{} {unit} ({:.1} years)", thousands(h), h as f64 / (24.0 * 365.0))
    } else if h >= 48 {
        format!("{} {unit} ({} days)", thousands(h), h / 24)
    } else {
        format!("{} {unit}", thousands(h))
    }
}

/// 1212192 → "1,212 km"
pub fn distance_text(m: u64) -> String {
    if m >= 10_000 {
        format!("{} km", thousands(m / 1000))
    } else {
        format!("{} m", thousands(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HP_ULTRIUM5: &str = include_str!("testdata/health_hp_ultrium5.txt");

    #[test]
    fn parses_real_hp_ultrium5_output() {
        let r = parse(HP_ULTRIUM5);
        assert_eq!(r.model().as_deref(), Some("HP Ultrium 5-SCSI"));
        assert_eq!(r.firmware.as_deref(), Some("Z33U"));
        assert_eq!(r.serial.as_deref(), Some("HU1117G8HD"));
        assert_eq!(r.lifetime.loads, Some(851));
        assert_eq!(r.lifetime.cleanings, Some(1));
        assert_eq!(r.lifetime.power_on_hours, Some(43889));
        assert_eq!(r.lifetime.head_hours, Some(82));
        assert_eq!(r.lifetime.metres, Some(1_212_192));
        assert_eq!(r.lifetime.power_cycles, Some(77));
        assert_eq!(r.lifetime.head_hours_since_cleaning, Some(31));
        assert_eq!(r.lifetime.hard_write_errors, Some(0));
        assert_eq!(r.temperature_c, Some(36));
        assert_eq!(r.write_errors.uncorrected, Some(0));
        assert_eq!(r.read_errors.corrected, Some(0));
        assert_eq!(r.cleaning_required, Some(false));
        assert!(r.tapealert_read && r.alerts.is_empty());
        assert_eq!(r.error, None);
        assert_eq!(r.verdict(), Verdict::Healthy);
    }

    #[test]
    fn set_tapealert_flags_decide_the_verdict() {
        let text = HP_ULTRIUM5
            .replace("Cleaning required: 0", "Cleaning required: 1")
            .replace("Reserved (28h): 0", "Reserved (28h): 1");
        let r = parse(&text);
        assert_eq!(r.alerts, vec![Alert::new("Cleaning required")]);
        assert_eq!(r.verdict(), Verdict::NeedsCleaning);

        let r = parse(&text.replace("Hardware A: 0", "Hardware A: 1"));
        assert_eq!(r.verdict(), Verdict::Critical);

        let r = parse(&HP_ULTRIUM5.replace("Write warning: 0", "Write warning: 1"));
        assert_eq!(r.verdict(), Verdict::Warning);
    }

    #[test]
    fn cleaning_from_sequential_access_page() {
        let r = parse(&HP_ULTRIUM5.replace(
            "Cleaning action not required (or completed)",
            "Cleaning action required",
        ));
        assert!(r.needs_cleaning());
        assert_eq!(r.verdict(), Verdict::NeedsCleaning);
    }

    #[test]
    fn permission_denied_is_reported() {
        let r = parse(
            "error opening file: /dev/sg0: Permission denied \nsg_logs failed: Permission denied\n",
        );
        assert!(r.is_empty());
        assert_eq!(
            r.error.as_deref(),
            Some("error opening file: /dev/sg0: Permission denied")
        );
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(thousands(1_212_192), "1,212,192");
        assert_eq!(thousands(851), "851");
        assert_eq!(hours_text(43889), "43,889 hours (5.0 years)");
        assert_eq!(hours_text(82), "82 hours (3 days)");
        assert_eq!(hours_text(1), "1 hour");
        assert_eq!(distance_text(1_212_192), "1,212 km");
        assert_eq!(distance_text(846), "846 m");
    }

    #[test]
    fn builds_script() {
        let s = script("/dev/sg0");
        assert!(s.starts_with("sg_turs /dev/sg0 "));
        assert!(s.contains("sg_logs -p 0x2e /dev/sg0"));
    }
}
