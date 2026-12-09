//! The one formatter for sizes, rates, counts, dates and durations shown to
//! people. Every Rot program uses these so the same quantity reads the same
//! everywhere (CLI, Settings, Software, Monitor, Explorer).
//!
//! Sizes are binary (KiB, MiB, …) as pacman, df -h and the kernel print
//! them; [`bytes_decimal`] is for numbers printed on device labels. Dates are
//! proleptic Gregorian, computed without a time-zone database: UTC, or local
//! through the C library's `localtime_r`.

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

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seconds east of UTC at `unix_secs` in the local time zone (0 if the C
/// library cannot tell).
pub fn local_offset(unix_secs: i64) -> i64 {
    let t = unix_secs as libc::time_t;
    // SAFETY: `tm` is plain data that localtime_r fills; both pointers are
    // valid for the call.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff
        }
    }
}

fn split(unix_secs: i64, offset: i64) -> (i64, u32, u32, i64, i64, i64) {
    let t = unix_secs.saturating_add(offset);
    let (y, m, d) = civil_from_days(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    (y, m, d, s / 3600, s / 60 % 60, s % 60)
}

/// `2026-12-09 14:03` in local time.
pub fn datetime(unix_secs: i64) -> String {
    datetime_at(unix_secs, local_offset(unix_secs))
}

/// `2026-12-09 14:03` at a fixed offset from UTC (tests, UTC display).
pub fn datetime_at(unix_secs: i64, offset: i64) -> String {
    let (y, m, d, h, mi, _) = split(unix_secs, offset);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}")
}

/// `2026-12-09` in local time.
pub fn date(unix_secs: i64) -> String {
    let (y, m, d, ..) = split(unix_secs, local_offset(unix_secs));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `2026-12-09T14:03:07` local time without a zone (freedesktop.org trash
/// `DeletionDate`).
pub fn iso_local(unix_secs: i64) -> String {
    let (y, m, d, h, mi, s) = split(unix_secs, local_offset(unix_secs));
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// `MM-DD HH:MM:SS` at a fixed offset (journal and process tables).
pub fn stamp_at(unix_secs: i64, offset: i64) -> String {
    let (_, m, d, h, mi, s) = split(unix_secs, offset);
    format!("{m:02}-{d:02} {h:02}:{mi:02}:{s:02}")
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
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se - off)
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
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        let t = 19_782 * 86_400 + 13 * 3600 + 4 * 60 + 5;
        assert_eq!(stamp_at(t, 0), "02-29 13:04:05");
        assert_eq!(stamp_at(t, 3600 * 11), "03-01 00:04:05");
        assert_eq!(datetime_at(t, 0), "2024-02-29 13:04");
        assert_eq!(datetime(t).len(), 16);
        assert_eq!(date(t).len(), 10);
        assert_eq!(iso_local(t).len(), 19);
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
}
