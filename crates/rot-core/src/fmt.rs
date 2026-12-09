use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use crate::locale::{self, CivilDate};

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

    if v >= 1023.95 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }

    let unit = UNITS.get(u).copied().unwrap_or_default();
    if v >= 99.95 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

pub fn kib(n: u64) -> String {
    bytes(n.saturating_mul(1024))
}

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

    format!("{v:.1} {}", UNITS.get(u).copied().unwrap_or_default())
}

pub fn rate(bytes_per_sec: f64) -> String {
    let b = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec as u64
    } else {
        0
    };
    format!("{}/s", bytes(b))
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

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

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn hms(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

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

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn civil(unix_secs: i64, tz: &TimeZone) -> DateTime {
    let ts = Timestamp::from_second(
        unix_secs.clamp(Timestamp::MIN.as_second(), Timestamp::MAX.as_second()),
    )
    .unwrap_or(Timestamp::UNIX_EPOCH);
    ts.to_zoned(tz.clone()).datetime()
}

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

pub fn datetime(unix_secs: i64) -> String {
    ymd_hm(local(unix_secs))
}

pub fn datetime_at(unix_secs: i64, offset: i64) -> String {
    ymd_hm(at_offset(unix_secs, offset))
}

pub fn date(unix_secs: i64) -> String {
    let t = local(unix_secs);
    format!("{:04}-{:02}-{:02}", t.year(), t.month(), t.day())
}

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

pub fn stamp_at(unix_secs: i64, offset: i64) -> String {
    stamp(at_offset(unix_secs, offset))
}

pub fn stamp_local(unix_secs: i64) -> String {
    stamp(local(unix_secs))
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn is_tty(self) -> bool {
        match self {
            Stream::Stdout => rot_sys::term::is_tty(&std::io::stdout()),
            Stream::Stderr => rot_sys::term::is_tty(&std::io::stderr()),
        }
    }
}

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

pub fn terminal_width(stream: Stream) -> Option<usize> {
    if !stream.is_tty() {
        return None;
    }
    match stream {
        Stream::Stdout => rot_sys::term::columns(&std::io::stdout()),
        Stream::Stderr => rot_sys::term::columns(&std::io::stderr()),
    }
}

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

const MIN_LAST_COLUMN: usize = 8;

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

    #[must_use]
    pub fn numeric(mut self, col: usize) -> Table {
        if let Some(n) = self.numeric.get_mut(col) {
            *n = true;
        }
        self
    }

    pub fn row<S: Into<String>>(&mut self, cells: impl IntoIterator<Item = S>) {
        let mut r: Vec<String> = cells.into_iter().map(Into::into).collect();
        r.resize(self.headers.len(), String::new());
        self.rows.push(r);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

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

    pub fn print_stdout(&self) -> std::io::Result<()> {
        self.print(
            &mut std::io::stdout().lock(),
            terminal_width(Stream::Stdout),
        )
    }
}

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

pub const SEVERITY_WIDTH: usize = 7;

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

pub fn bold(s: &str, colour: bool) -> String {
    if colour {
        format!("\x1b[1m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}
