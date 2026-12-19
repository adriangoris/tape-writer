//! Turning raw job output into console lines and progress (SPEC §8).
//!
//! mbuffer redraws its status line in place with carriage returns, so output
//! is split on both `\r` and `\n`: text ended by `\n` (or `\r\n`) is a
//! console line; text ended by a lone `\r` is a transient status line.

/// A piece of output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// A complete line for the console.
    Line(String),
    /// A status line that was overwritten in place (ended by a lone `\r`).
    Transient(String),
}

/// Incremental splitter; feed it chunks as they arrive.
#[derive(Debug, Default)]
pub struct LineSplitter {
    pending: String,
    /// The previous chunk ended in `\r`; wait to see if `\n` follows.
    pending_cr: bool,
}

impl LineSplitter {
    pub fn feed(&mut self, chunk: &str) -> Vec<Segment> {
        let mut out = Vec::new();
        for c in chunk.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if c == '\n' {
                    out.push(Segment::Line(std::mem::take(&mut self.pending)));
                    continue;
                }
                if !self.pending.is_empty() {
                    out.push(Segment::Transient(std::mem::take(&mut self.pending)));
                }
            }
            match c {
                '\n' => out.push(Segment::Line(std::mem::take(&mut self.pending))),
                '\r' => self.pending_cr = true,
                _ => self.pending.push(c),
            }
        }
        out
    }

    /// Text received since the last line break (e.g. the live mbuffer line).
    pub fn partial(&self) -> &str {
        &self.pending
    }

    /// Flush whatever is left when the job ends.
    pub fn finish(&mut self) -> Option<Segment> {
        self.pending_cr = false;
        (!self.pending.is_empty()).then(|| Segment::Line(std::mem::take(&mut self.pending)))
    }
}

/// Parsed mbuffer status line:
/// `in @ 155.0 MiB/s, out @ 152.4 MiB/s, 12.3 GiB total, buffer  80% full`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MbufferStatus {
    /// Bytes per second into the buffer.
    pub in_rate: f64,
    /// Bytes per second out to the drive.
    pub out_rate: f64,
    /// Bytes passed through so far.
    pub total_bytes: u64,
    pub buffer_pct: u8,
}

pub fn parse_mbuffer(line: &str) -> Option<MbufferStatus> {
    let line = line.trim();
    let after_in = line.strip_prefix("in @")?;
    let (in_part, rest) = after_in.split_once(',')?;
    let rest = rest.trim().strip_prefix("out @")?;
    let (out_part, rest) = rest.split_once(',')?;
    let (total_part, rest) = rest.split_once(',')?;
    let pct_part = rest.trim().strip_prefix("buffer")?.trim();
    let pct = pct_part.split('%').next()?.trim().parse::<u8>().ok()?;
    Some(MbufferStatus {
        in_rate: parse_size(in_part.trim().trim_end_matches("/s"))? as f64,
        out_rate: parse_size(out_part.trim().trim_end_matches("/s"))? as f64,
        total_bytes: parse_size(total_part.trim().trim_end_matches("total").trim())?,
        buffer_pct: pct,
    })
}

/// "12.3 GiB" → bytes. mbuffer uses binary units.
fn parse_size(s: &str) -> Option<u64> {
    let mut it = s.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let mult = match it.next().unwrap_or("B") {
        "B" | "Byte" | "Bytes" => 1.0,
        "kiB" | "KiB" | "kB" => 1024.0,
        "MiB" | "MB" => 1024.0 * 1024.0,
        "GiB" | "GB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" | "TB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// Parsed `dd status=progress` line:
/// `187695104 bytes (188 MB, 179 MiB) copied, 1.15009 s, 163 MB/s`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DdStatus {
    pub bytes: u64,
    /// Bytes per second.
    pub rate: f64,
}

pub fn parse_dd(line: &str) -> Option<DdStatus> {
    let line = line.trim();
    let (bytes, rest) = line.split_once(" bytes")?;
    let bytes = bytes.trim().parse().ok()?;
    let rest = rest.split_once(" copied,")?.1;
    let rate = rest.rsplit(',').next()?.trim().strip_suffix("/s")?;
    let mut it = rate.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let mult = match it.next()? {
        "B" => 1.0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some(DdStatus { bytes, rate: n * mult })
}

/// Live progress of a job, from whichever of dd and mbuffer report it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress {
    /// Bytes through dd (to or from the tape).
    pub bytes: Option<u64>,
    /// Bytes per second.
    pub rate: Option<f64>,
    pub buffer_pct: Option<u8>,
}

impl Progress {
    /// Fold in one status line.
    pub fn update(&mut self, line: &str) -> bool {
        if let Some(d) = parse_dd(line) {
            self.bytes = Some(d.bytes);
            self.rate = Some(d.rate);
            true
        } else if let Some(m) = parse_mbuffer(line) {
            self.buffer_pct = Some(m.buffer_pct);
            if self.bytes.is_none() {
                self.rate = Some(m.out_rate);
            }
            true
        } else {
            false
        }
    }

    pub fn merge(&mut self, other: Progress) {
        self.bytes = other.bytes.or(self.bytes);
        self.rate = other.rate.or(self.rate);
        self.buffer_pct = other.buffer_pct.or(self.buffer_pct);
    }
}

/// "2 h 05 m", "12 m", "40 s"
pub fn format_duration(secs: u64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 {
        format!("{h} h {m:02} m")
    } else if m > 0 {
        format!("{m} m")
    } else {
        format!("{secs} s")
    }
}

/// The runner appends `[exit N]` after the pipeline; find it in a line.
pub fn exit_marker(line: &str) -> Option<i32> {
    let start = line.rfind("[exit ")?;
    line[start + 6..].strip_suffix(']')?.trim().parse().ok()
}

/// Human-readable byte count, e.g. "1.2 TB" (decimal, like tape capacities).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Segment::*;

    #[test]
    fn splits_newlines_and_crlf() {
        let mut s = LineSplitter::default();
        assert_eq!(
            s.feed("a\nb\r\nc"),
            vec![Line("a".into()), Line("b".into())]
        );
        assert_eq!(s.partial(), "c");
        assert_eq!(s.finish(), Some(Line("c".into())));
    }

    #[test]
    fn carriage_returns_are_transient() {
        let mut s = LineSplitter::default();
        let out = s.feed("\rin @ 1 MiB/s\rin @ 2 MiB/s\rin @ 3 MiB/s");
        assert_eq!(
            out,
            vec![
                Transient("in @ 1 MiB/s".into()),
                Transient("in @ 2 MiB/s".into())
            ]
        );
        assert_eq!(s.partial(), "in @ 3 MiB/s");
    }

    #[test]
    fn crlf_split_across_chunks() {
        let mut s = LineSplitter::default();
        assert!(s.feed("done\r").is_empty());
        assert_eq!(
            s.feed("\nnext\n"),
            vec![Line("done".into()), Line("next".into())]
        );
    }

    #[test]
    fn parses_mbuffer_status() {
        let st = parse_mbuffer(
            "in @  155.0 MiB/s, out @  152.4 MiB/s, 12.0 GiB total, buffer  80% full",
        )
        .unwrap();
        assert_eq!(st.buffer_pct, 80);
        assert_eq!(st.total_bytes, 12 * 1024 * 1024 * 1024);
        assert!((st.out_rate - 152.4 * 1024.0 * 1024.0).abs() < 1.0);
        assert!(parse_mbuffer("tar: Removing leading `/' from member names").is_none());
    }

    #[test]
    fn parses_dd_progress() {
        let d = parse_dd("187695104 bytes (188 MB, 179 MiB) copied, 1.15009 s, 163 MB/s").unwrap();
        assert_eq!(d.bytes, 187_695_104);
        assert!((d.rate - 163e6).abs() < 1.0);
        let d = parse_dd("0 bytes copied, 0.0001 s, 0.0 kB/s").unwrap();
        assert_eq!(d.bytes, 0);
        assert!(parse_dd("300+0 records in").is_none());

        let mut p = Progress::default();
        assert!(p.update("in @ 155.0 MiB/s, out @ 152.4 MiB/s, 12.0 GiB total, buffer  80% full"));
        assert!(p.update("1000000 bytes (1.0 MB, 977 KiB) copied, 1 s, 1.0 MB/s"));
        assert_eq!((p.bytes, p.buffer_pct), (Some(1_000_000), Some(80)));
        assert_eq!(format_duration(7500), "2 h 05 m");
        assert_eq!(format_duration(40), "40 s");
    }

    #[test]
    fn finds_exit_marker() {
        assert_eq!(exit_marker("[exit 0]"), Some(0));
        assert_eq!(exit_marker("no newline at end[exit 2]"), Some(2));
        assert_eq!(exit_marker("[exit]"), None);
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2_500_000_000_000), "2.5 TB");
    }
}
