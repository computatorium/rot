//! The one formatter for sizes, rates, counts, dates and durations shown to
//! people. Every Rot program uses these so the same quantity reads the same
//! everywhere (CLI, Settings, Software, Monitor, Explorer).
//!
//! Sizes are binary (KiB, MiB, …) as pacman, df -h and the kernel print
//! them; [`bytes_decimal`] is for numbers printed on device labels. Dates are
//! jiff's: UTC or a fixed offset, or local time from the system tz database.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use crate::locale::{self, CivilDate};

/// `0 B`, `1023 B`, `1.5 KiB`, `12.3 MiB`, `476 GiB`: one decimal below 100,
/// none from 100 up.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    // 1023.96 KiB would print as "1024.0 KiB": carry into the next unit.
    if v >= 1023.95 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    // `u` never passes the last unit (both loops above stop there).
    let unit = UNITS.get(u).copied().unwrap_or_default();
    if v >= 99.95 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

/// Like [`bytes`] for a value in KiB (`/proc/meminfo`, `statm` pages × 4).
pub fn kib(n: u64) -> String {
    bytes(n.saturating_mul(1024))
}

/// Decimal units as printed on drives: `512.1 GB`, `2.0 TB`.
pub fn bytes_decimal(n: u64) -> String {
    const UNITS: [&str; 6] = ["kB", "MB", "GB", "TB", "PB", "EB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut u = 0;
    while v >= 999.95 && u + 1 < UNITS.len() {
        v /= 1000.0;
        u += 1;
    }
    // `u` never passes the last unit (the loop above stops there).
    format!("{v:.1} {}", UNITS.get(u).copied().unwrap_or_default())
}

/// Bytes per second: `0 B/s`, `1.5 MiB/s`. Negative and NaN read as 0.
pub fn rate(bytes_per_sec: f64) -> String {
    let b = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec as u64
    } else {
        0
    };
    format!("{}/s", bytes(b))
}

/// `1 package` / `3 packages`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A duration in seconds, largest two units: `45 s`, `3 min`, `2 h 5 min`,
/// `4 d 3 h`, `2 y 10 d`.
pub fn duration(secs: u64) -> String {
    const MIN: u64 = 60;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    const YEAR: u64 = 365 * DAY;
    let two = |a: u64, ua: &str, b: u64, ub: &str| {
        if b == 0 {
            format!("{a} {ua}")
        } else {
            format!("{a} {ua} {b} {ub}")
        }
    };
    match secs {
        s if s < MIN => format!("{s} s"),
        s if s < HOUR => format!("{} min", s / MIN),
        s if s < DAY => two(s / HOUR, "h", s % HOUR / MIN, "min"),
        s if s < YEAR => two(s / DAY, "d", s % DAY / HOUR, "h"),
        s => two(s / YEAR, "y", s % YEAR / DAY, "d"),
    }
}

/// How long ago `then` was, seen from `now` (both Unix seconds):
/// `just now`, `5 min ago`, `3 d 2 h ago`; a time in the future reads
/// `in 2 h`.
pub fn ago(then: i64, now: i64) -> String {
    let d = now.saturating_sub(then);
    if d.unsigned_abs() < 5 {
        "just now".into()
    } else if d > 0 {
        format!("{} ago", duration(d.unsigned_abs()))
    } else {
        format!("in {}", duration(d.unsigned_abs()))
    }
}

/// Current Unix time in seconds (0 if the clock is before 1970).
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The civil reading of `unix_secs` in `tz`; seconds outside the calendar
/// saturate at its ends.
fn civil(unix_secs: i64, tz: &TimeZone) -> DateTime {
    let ts = Timestamp::from_second(
        unix_secs.clamp(Timestamp::MIN.as_second(), Timestamp::MAX.as_second()),
    )
    .unwrap_or(Timestamp::UNIX_EPOCH);
    ts.to_zoned(tz.clone()).datetime()
}

/// The civil reading in the system time zone (`TZ`, the system tz
/// database), daylight saving included.
fn local(unix_secs: i64) -> DateTime {
    civil(unix_secs, &locale::system_zone())
}

fn at_offset(unix_secs: i64, offset: i64) -> DateTime {
    civil(unix_secs, &locale::fixed_zone(offset))
}

fn ymd_hm(t: DateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute()
    )
}

fn stamp(t: DateTime) -> String {
    format!(
        "{:02}-{:02} {:02}:{:02}:{:02}",
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// `2026-12-09 14:03` in local time.
pub fn datetime(unix_secs: i64) -> String {
    ymd_hm(local(unix_secs))
}

/// `2026-12-09 14:03` at a fixed offset from UTC (tests, UTC display).
pub fn datetime_at(unix_secs: i64, offset: i64) -> String {
    ymd_hm(at_offset(unix_secs, offset))
}

/// `2026-12-09` in local time.
pub fn date(unix_secs: i64) -> String {
    let t = local(unix_secs);
    format!("{:04}-{:02}-{:02}", t.year(), t.month(), t.day())
}

/// `2026-12-09T14:03:07` local time without a zone (freedesktop.org trash
/// `DeletionDate`).
pub fn iso_local(unix_secs: i64) -> String {
    let t = local(unix_secs);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// `MM-DD HH:MM:SS` at a fixed offset (journal and process tables).
pub fn stamp_at(unix_secs: i64, offset: i64) -> String {
    stamp(at_offset(unix_secs, offset))
}

/// `MM-DD HH:MM:SS` in local time.
pub fn stamp_local(unix_secs: i64) -> String {
    stamp(local(unix_secs))
}

/// RFC 3339 / ISO 8601 timestamp (`2026-12-09T14:03:07Z`,
/// `2026-12-09T14:03:07.5+01:00`; fractions and offsets as restic, snapper
/// and journald print them) to Unix seconds.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 19 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !matches!(s.as_bytes().get(10), Some(b'T' | b't' | b' ')) || !(1..=12).contains(&mo) {
        return None;
    }
    let (h, mi, se) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let n = frac.bytes().take_while(u8::is_ascii_digit).count();
        rest = &frac[n..];
    }
    let rest = rest.trim();
    let off = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first() {
                Some(b'+') => 1,
                Some(b'-') => -1,
                _ => return None,
            };
            let hm = rest[1..].replace(':', "");
            if hm.len() != 4 {
                return None;
            }
            sign * (hm[..2].parse::<i64>().ok()? * 3600 + hm[2..].parse::<i64>().ok()? * 60)
        }
    };
    let day = CivilDate::new(
        i32::try_from(y).ok()?,
        u8::try_from(mo).ok()?,
        u8::try_from(d).ok()?,
    )?;
    Some(day.days() * 86_400 + h * 3600 + mi * 60 + se - off)
}

// ── terminal text: widths, tables, key/value blocks, colour ────────────────

/// Which standard stream a decision about colour or width is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    fn fd(self) -> i32 {
        match self {
            Stream::Stdout => 1,
            Stream::Stderr => 2,
        }
    }

    /// Whether the stream is a terminal.
    pub fn is_tty(self) -> bool {
        // SAFETY: isatty only inspects a descriptor number.
        unsafe { libc::isatty(self.fd()) == 1 }
    }
}

/// Colour is optional: only on a terminal, with `NO_COLOR` unset and
/// `TERM` not `dumb`.
pub fn colour_enabled(stream: Stream) -> bool {
    colour_allowed(
        stream.is_tty(),
        std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        std::env::var("TERM").ok().as_deref(),
    )
}

fn colour_allowed(tty: bool, no_color: bool, term: Option<&str>) -> bool {
    tty && !no_color && term != Some("dumb")
}

/// Columns of the terminal behind `stream`, or `None` when it is not one
/// (so piped output is never elided).
pub fn terminal_width(stream: Stream) -> Option<usize> {
    if !stream.is_tty() {
        return None;
    }
    // SAFETY: TIOCGWINSZ fills a plain-old-data struct we own.
    let ws = unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(stream.fd(), libc::TIOCGWINSZ, &mut ws) != 0 {
            return None;
        }
        ws
    };
    (ws.ws_col > 0).then_some(usize::from(ws.ws_col))
}

/// Columns `s` occupies on a terminal: combining marks and joiners take
/// none, East Asian wide characters and emoji take two.
pub fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn char_width(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F | 0x20D0..=0x20FF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Cut `s` to at most `width` columns, ending in `…` when it was cut.
fn elide(s: &str, width: usize) -> String {
    if display_width(s) <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = char_width(c);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

/// Narrowest the last column is squeezed to; below this it is left whole.
const MIN_LAST_COLUMN: usize = 8;

/// A plain-text table: widths come from the content, columns are separated
/// by two spaces, numeric columns are right-aligned, and only the last
/// column is elided (with `…`) to fit a terminal. A header row is printed
/// when there are three or more columns.
#[derive(Clone, Debug)]
pub struct Table {
    headers: Vec<String>,
    numeric: Vec<bool>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new<S: AsRef<str>>(headers: &[S]) -> Table {
        Table {
            headers: headers.iter().map(|h| h.as_ref().to_string()).collect(),
            numeric: vec![false; headers.len()],
            rows: Vec::new(),
        }
    }

    /// Right-align column `col`.
    #[must_use]
    pub fn numeric(mut self, col: usize) -> Table {
        if let Some(n) = self.numeric.get_mut(col) {
            *n = true;
        }
        self
    }

    /// Add a row; missing cells are empty, extra cells are dropped.
    pub fn row<S: Into<String>>(&mut self, cells: impl IntoIterator<Item = S>) {
        let mut r: Vec<String> = cells.into_iter().map(Into::into).collect();
        r.resize(self.headers.len(), String::new());
        self.rows.push(r);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Write the table; `tty_width` is the terminal width when stdout is
    /// one, `None` when piped.
    pub fn print(
        &self,
        out: &mut impl std::io::Write,
        tty_width: Option<usize>,
    ) -> std::io::Result<()> {
        let cols = self.headers.len();
        if cols == 0 {
            return Ok(());
        }
        let show_header = cols >= 3;
        let mut widths: Vec<usize> = vec![0; cols];
        let measured = self.rows.iter().chain(show_header.then_some(&self.headers));
        for r in measured {
            for (w, c) in widths.iter_mut().zip(r) {
                *w = (*w).max(display_width(c));
            }
        }
        // The last column is never padded; it may be cut to fit.
        let fixed: usize = widths.iter().take(cols - 1).map(|w| w + 2).sum();
        let last_max = tty_width
            .map(|t| t.saturating_sub(fixed))
            .filter(|room| *room >= MIN_LAST_COLUMN);
        let line = |out: &mut dyn std::io::Write, r: &[String]| -> std::io::Result<()> {
            let mut s = String::new();
            for (i, c) in r.iter().enumerate() {
                let last = i + 1 == cols;
                let c = match last_max {
                    Some(m) if last => elide(c, m),
                    _ => c.clone(),
                };
                let pad = widths
                    .get(i)
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(display_width(&c));
                if self.numeric.get(i).copied().unwrap_or(false) {
                    s.push_str(&" ".repeat(pad));
                    s.push_str(&c);
                } else {
                    s.push_str(&c);
                    if !last {
                        s.push_str(&" ".repeat(pad));
                    }
                }
                if !last {
                    s.push_str("  ");
                }
            }
            writeln!(out, "{}", s.trim_end())
        };
        if show_header {
            line(out, &self.headers)?;
        }
        for r in &self.rows {
            line(out, r)?;
        }
        Ok(())
    }

    /// Print to stdout, sized to the terminal when it is one.
    pub fn print_stdout(&self) -> std::io::Result<()> {
        self.print(
            &mut std::io::stdout().lock(),
            terminal_width(Stream::Stdout),
        )
    }
}

/// An aligned key/value block: keys padded to the widest, plus two spaces.
pub fn kv<K: AsRef<str>, V: AsRef<str>>(pairs: &[(K, V)]) -> String {
    let w = pairs
        .iter()
        .map(|(k, _)| display_width(k.as_ref()))
        .max()
        .unwrap_or(0);
    let mut s = String::new();
    for (k, v) in pairs {
        let pad = w - display_width(k.as_ref());
        s.push_str(k.as_ref());
        s.push_str(&" ".repeat(pad + 2));
        s.push_str(v.as_ref());
        s.push('\n');
    }
    s
}

/// Width of a severity tag: the longest is `warning`.
pub const SEVERITY_WIDTH: usize = 7;

/// A lowercase, fixed-width severity tag (`error  `, `warning`, `notice `,
/// `ok     `). Only `error` (red), `warning` (yellow) and `ok` (green) are
/// coloured, with the terminal's own ANSI palette.
pub fn severity_tag(severity: &str, colour: bool) -> String {
    let pad = " ".repeat(SEVERITY_WIDTH.saturating_sub(severity.len()));
    let code = match severity {
        "error" => "31",
        "warning" => "33",
        "ok" => "32",
        _ => return format!("{severity}{pad}"),
    };
    if colour {
        format!("\x1b[{code}m{severity}\x1b[0m{pad}")
    } else {
        format!("{severity}{pad}")
    }
}

/// Bold, for headers only.
pub fn bold(s: &str, colour: bool) -> String {
    if colour {
        format!("\x1b[1m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(1024 * 1024 - 1), "1.0 MiB");
        assert_eq!(bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(bytes(300 * 1024 * 1024 * 1024), "300 GiB");
        assert_eq!(bytes(u64::MAX), "16.0 EiB");
        assert_eq!(kib(2048), "2.0 MiB");
        assert_eq!(bytes_decimal(512_110_190_592), "512.1 GB");
        assert_eq!(bytes_decimal(999), "999 B");
        assert_eq!(bytes_decimal(999_999), "1.0 MB");
        assert_eq!(rate(-3.0), "0 B/s");
        assert_eq!(rate(f64::NAN), "0 B/s");
        assert_eq!(rate(1536.0), "1.5 KiB/s");
        assert_eq!(count(1, "item", "items"), "1 item");
        assert_eq!(count(0, "item", "items"), "0 items");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(0), "0 s");
        assert_eq!(duration(59), "59 s");
        assert_eq!(duration(60), "1 min");
        assert_eq!(duration(7500), "2 h 5 min");
        assert_eq!(duration(7200), "2 h");
        assert_eq!(duration(3 * 86_400 + 3600), "3 d 1 h");
        assert_eq!(duration(400 * 86_400), "1 y 35 d");
        assert_eq!(ago(100, 102), "just now");
        assert_eq!(ago(0, 300), "5 min ago");
        assert_eq!(ago(7200, 0), "in 2 h");
        assert!(!ago(i64::MIN, i64::MAX).is_empty());
    }

    #[test]
    fn dates() {
        let day = 19_782; // 2024-02-29
        let t = day * 86_400 + 13 * 3600 + 4 * 60 + 5;
        assert_eq!(CivilDate::from_days(day).to_string(), "2024-02-29");
        assert_eq!(stamp_at(t, 0), "02-29 13:04:05");
        assert_eq!(stamp_at(t, 3600 * 11), "03-01 00:04:05");
        assert_eq!(datetime_at(t, 0), "2024-02-29 13:04");
        assert_eq!(datetime(t).len(), 16);
        assert_eq!(date(t).len(), 10);
        assert_eq!(iso_local(t).len(), 19);
        assert_eq!(stamp_local(t).len(), 14);
        // Far outside the calendar nothing panics.
        assert_eq!(datetime_at(i64::MAX, 0).len(), 16);
        assert_eq!(datetime_at(i64::MIN, 0).len(), 17);
    }

    #[test]
    fn civil_time_follows_the_zone_with_daylight_saving() {
        let berlin = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        let at = |y, m, d, h| {
            jiff::civil::date(y, m, d)
                .at(h, 0, 0, 0)
                .to_zoned(berlin.clone())
                .unwrap()
                .timestamp()
                .as_second()
        };
        // Noon local is 11:00 UTC in winter and 10:00 UTC in summer; the
        // wall clock reads the same through the zone.
        let (w, s) = (at(2026, 1, 15, 12), at(2026, 7, 15, 12));
        assert_eq!(datetime_at(w, 0), "2026-01-15 11:00");
        assert_eq!(datetime_at(s, 0), "2026-07-15 10:00");
        assert_eq!(ymd_hm(civil(w, &berlin)), "2026-01-15 12:00");
        assert_eq!(ymd_hm(civil(s, &berlin)), "2026-07-15 12:00");
        // The spring change: 01:59 UTC+1 is followed by 03:00 UTC+2.
        let before = at(2026, 3, 29, 1);
        assert_eq!(ymd_hm(civil(before + 3600, &berlin)), "2026-03-29 03:00");
    }

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2025-11-01T12:00:00+01:00"),
            Some(1_761_994_800)
        );
        assert_eq!(
            parse_rfc3339("2025-11-01T11:00:00.123456789Z"),
            Some(1_761_994_800)
        );
        assert_eq!(
            parse_rfc3339("2025-11-01 05:00:00-0600"),
            Some(1_761_994_800)
        );
        assert_eq!(parse_rfc3339("2025-11-01 11:00:00"), Some(1_761_994_800));
        for bad in [
            "",
            "2025",
            "2025-13-01T00:00:00Z",
            "2025-11-01T00:00:00+é1",
            "xxxx-11-01T00:00:00Z",
            "2025-11-01T00:00:00 junk",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    fn render(t: &Table, w: Option<usize>) -> String {
        let mut v = Vec::new();
        t.print(&mut v, w).unwrap();
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn table_aligns_numeric_columns_right() {
        let mut t = Table::new(&["id", "size"]).numeric(1);
        t.row(["a", "5"]);
        t.row(["bbb", "1200"]);
        assert_eq!(render(&t, None), "a       5\nbbb  1200\n");
    }

    #[test]
    fn table_header_only_from_three_columns() {
        let mut two = Table::new(&["a", "b"]);
        two.row(["x", "y"]);
        assert_eq!(render(&two, None), "x  y\n");
        let mut three = Table::new(&["id", "kind", "name"]);
        three.row(["x", "y", "z"]);
        assert_eq!(render(&three, None), "id  kind  name\nx   y     z\n");
    }

    #[test]
    fn table_elides_only_the_last_column_and_only_with_a_width() {
        let mut t = Table::new(&["id", "name"]);
        t.row(["abcdefghijklmnopqrstuvwxyz", "0123456789abcdefghij"]);
        assert!(render(&t, None).contains("0123456789abcdefghij"));
        let out = render(&t, Some(40));
        let first = out.lines().next().unwrap();
        assert!(first.starts_with("abcdefghijklmnopqrstuvwxyz  "));
        assert!(first.ends_with('…'));
        assert_eq!(display_width(first), 40);
        // Too narrow to be useful: left whole.
        assert!(render(&t, Some(20)).contains("0123456789abcdefghij"));
    }

    #[test]
    fn table_measures_display_width() {
        let mut t = Table::new(&["a", "b"]);
        t.row(["日本", "x"]);
        t.row(["ab", "y"]);
        assert_eq!(render(&t, None), "日本  x\nab    y\n");
    }

    #[test]
    fn kv_pads_to_the_widest_key() {
        let s = kv(&[("Release", "Rot".to_string()), ("OS", "Arch".to_string())]);
        assert_eq!(s, "Release  Rot\nOS       Arch\n");
    }

    #[test]
    fn severity_tags_are_fixed_width_and_coloured_only_on_request() {
        assert_eq!(severity_tag("ok", false), "ok     ");
        assert_eq!(severity_tag("error", false).len(), SEVERITY_WIDTH);
        assert_eq!(severity_tag("error", true), "\x1b[31merror\x1b[0m  ");
        assert_eq!(severity_tag("notice", true), "notice ");
    }

    #[test]
    fn colour_needs_a_tty_no_no_color_and_a_real_terminal() {
        assert!(colour_allowed(true, false, Some("xterm")));
        assert!(!colour_allowed(false, false, Some("xterm")));
        assert!(!colour_allowed(true, true, Some("xterm")));
        assert!(!colour_allowed(true, false, Some("dumb")));
    }
}
