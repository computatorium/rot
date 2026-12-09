//! Calendar dates and the user's date/time conventions: one place for
//! month and weekday names, the first day of the week, 12/24-hour time and
//! the short date format, read from the C library's `LC_TIME` data
//! (`nl_langinfo`) with pure fallbacks (the C locale) when it is absent.
//!
//! The locale is read once with `newlocale(LC_TIME, "")` (the environment's
//! `LC_ALL`/`LC_TIME`/`LANG`) and `nl_langinfo_l`: the process-wide locale is
//! never changed, so it is safe next to threads and to other libraries.
//!
//! [`CivilDate`] is a proleptic Gregorian calendar date (years 1 to 9999)
//! without a time zone; conversions to and from Unix time take the UTC
//! offset explicitly ([`CivilDate::of_unix`], [`local_to_unix`]), so zone
//! and daylight-saving rules stay with the caller's time-zone source.

use std::ffi::CStr;
use std::fmt;
use std::sync::OnceLock;

use crate::fmt::{civil_from_days, days_from_civil, local_offset, now};

/// Day of the week, Monday first (ISO 8601).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ];

    /// 0 for Monday … 6 for Sunday.
    pub fn index(self) -> usize {
        self as usize
    }

    /// The weekday `i` days after Monday (any integer; wraps).
    pub fn from_index(i: i64) -> Weekday {
        // rem_euclid(7) is always in 0..7, so the fallback is unreachable.
        Weekday::ALL
            .get(i.rem_euclid(7) as usize)
            .copied()
            .unwrap_or(Weekday::Monday)
    }

    /// The weekday `n` days later (negative: earlier).
    pub fn plus(self, n: i64) -> Weekday {
        Weekday::from_index(self.index() as i64 + n)
    }

    /// Days from `start` to this weekday, 0 to 6.
    pub fn days_since(self, start: Weekday) -> usize {
        (self.index() + 7 - start.index()) % 7
    }
}

/// A calendar date without a time zone, years 1 to 9999. Ordered
/// chronologically.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CivilDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl fmt::Debug for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Days in `month` (1..=12) of `year`; 0 for an invalid month.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

pub fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

impl CivilDate {
    pub const MIN: CivilDate = CivilDate {
        year: 1,
        month: 1,
        day: 1,
    };
    pub const MAX: CivilDate = CivilDate {
        year: 9999,
        month: 12,
        day: 31,
    };

    /// A valid date, or `None`.
    pub fn new(year: i32, month: u8, day: u8) -> Option<CivilDate> {
        let ok = (1..=9999).contains(&year) && day >= 1 && day <= days_in_month(year, month);
        ok.then_some(CivilDate { year, month, day })
    }

    /// Days since 1970-01-01 to a date, saturating at [`CivilDate::MIN`]
    /// and [`CivilDate::MAX`].
    pub fn from_days(days: i64) -> CivilDate {
        let days = days.clamp(CivilDate::MIN.days(), CivilDate::MAX.days());
        let (y, m, d) = civil_from_days(days);
        CivilDate {
            year: y as i32,
            month: m as u8,
            day: d as u8,
        }
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        )
    }

    pub fn weekday(self) -> Weekday {
        // 1970-01-01 was a Thursday.
        Weekday::from_index(self.days() + 3)
    }

    pub fn is_leap_year(self) -> bool {
        is_leap_year(self.year)
    }

    pub fn days_in_month(self) -> u8 {
        days_in_month(self.year, self.month)
    }

    /// 1 to 366.
    pub fn ordinal(self) -> u16 {
        (self.days()
            - CivilDate {
                month: 1,
                day: 1,
                ..self
            }
            .days()) as u16
            + 1
    }

    /// `n` days later (earlier when negative), saturating at the ends of
    /// the supported range.
    pub fn add_days(self, n: i64) -> CivilDate {
        CivilDate::from_days(self.days().saturating_add(n))
    }

    /// `n` calendar months later; the day is kept, or clamped to the end
    /// of a shorter month (31 January + 1 month = 28/29 February). The
    /// clamp is not remembered: adding months one at a time can drift
    /// (31 Jan, 28 Feb, 28 Mar); repeat from the original date with a
    /// growing `n` for "every month on the 31st".
    pub fn add_months(self, n: i32) -> CivilDate {
        let total = i64::from(self.year) * 12 + i64::from(self.month) - 1 + i64::from(n);
        let (year, month) = (total.div_euclid(12), total.rem_euclid(12) as u8 + 1);
        let Ok(year) = i32::try_from(year) else {
            return if n < 0 {
                CivilDate::MIN
            } else {
                CivilDate::MAX
            };
        };
        if !(1..=9999).contains(&year) {
            return if year < 1 {
                CivilDate::MIN
            } else {
                CivilDate::MAX
            };
        }
        CivilDate {
            year,
            month,
            day: self.day.min(days_in_month(year, month)),
        }
    }

    /// `n` years later; 29 February becomes 28 February in common years.
    pub fn add_years(self, n: i32) -> CivilDate {
        self.add_months(n.saturating_mul(12))
    }

    /// The first day of this date's month.
    pub fn month_start(self) -> CivilDate {
        CivilDate { day: 1, ..self }
    }

    /// The most recent `first` on or before this date (the start of its
    /// week).
    pub fn week_start(self, first: Weekday) -> CivilDate {
        self.add_days(-(self.weekday().days_since(first) as i64))
    }

    /// ISO 8601 week-numbering year and week (1 to 53).
    pub fn iso_week(self) -> (i32, u8) {
        // The week belongs to the year of its Thursday.
        let thursday = self.add_days(3 - self.weekday().index() as i64);
        (thursday.year, ((thursday.ordinal() - 1) / 7 + 1) as u8)
    }

    /// The date `secs` Unix seconds fall on at `offset` seconds east of UTC.
    pub fn of_unix(secs: i64, offset: i64) -> CivilDate {
        CivilDate::from_days(secs.saturating_add(offset).div_euclid(86_400))
    }

    /// Today in the local time zone.
    pub fn today() -> CivilDate {
        let t = now();
        CivilDate::of_unix(t, local_offset(t))
    }

    /// Seconds from this date's local midnight, as in [`local_to_unix`].
    pub fn at_unix(self, h: u8, m: u8, s: u8, offset_at: impl Fn(i64) -> i64) -> i64 {
        let local = self.days() * 86_400 + i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(s);
        local_to_unix(local, offset_at)
    }
}

/// Unix seconds of a wall-clock reading (`local` = seconds since
/// 1970-01-01 00:00 on the wall clock) in a zone whose UTC offset at Unix
/// time `t` is `offset_at(t)`.
///
/// Where the reading happens twice (clocks set back) the earlier instant
/// is returned; where it never happens (clocks set forward) the reading is
/// taken with the offset from before the change, which lands the time
/// after the gap (02:30 in a 02:00 to 03:00 gap is 03:30).
pub fn local_to_unix(local: i64, offset_at: impl Fn(i64) -> i64) -> i64 {
    const DAY: i64 = 86_400;
    let before = offset_at(local.saturating_sub(DAY));
    let after = offset_at(local.saturating_add(DAY));
    [before, after]
        .into_iter()
        .map(|off| (local - off, off))
        .filter(|(t, off)| offset_at(*t) == *off)
        .map(|(t, _)| t)
        .min()
        .unwrap_or(local - before)
}

/// How [`Locale::format_date`] writes a date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateStyle {
    /// The locale's own short form (`12/09/2026`, `09.12.2026`).
    Short,
    /// With weekday and month name in the locale's order
    /// (`Wednesday, December 9, 2026`, `Wednesday, 9 December 2026`).
    Long,
    /// `2026-12-09`.
    Iso,
    /// `December 2026`.
    MonthYear,
}

/// The order of day, month and year in a short date format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Mdy,
    Dmy,
    Ymd,
}

/// Date and time conventions of one locale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locale {
    months: [String; 12],
    months_short: [String; 12],
    /// Monday first.
    days: [String; 7],
    days_short: [String; 7],
    /// strftime-style short date, e.g. `%m/%d/%Y`.
    date_fmt: String,
    /// strftime-style time, e.g. `%H:%M:%S` or `%r`.
    time_fmt: String,
    am: String,
    pm: String,
    first_weekday: Weekday,
}

/// glibc's `_NL_TIME_FIRST_WEEKDAY` and `_NL_TIME_WEEK_1STDAY` (not in the
/// `libc` crate): item 104 and 102 of `LC_TIME`.
const NL_TIME_FIRST_WEEKDAY: libc::nl_item = 0x2_0000 + 104;
const NL_TIME_WEEK_1STDAY: libc::nl_item = 0x2_0000 + 102;

impl Locale {
    /// The C/POSIX locale: English names, 24-hour time, Monday first
    /// (ISO), ISO dates.
    pub fn posix() -> Locale {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        const DAYS: [&str; 7] = [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ];
        let owned = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let short = |a: &[&str]| a.iter().map(|s| s[..3].to_owned()).collect::<Vec<_>>();
        Locale {
            months: to_array(owned(&MONTHS)),
            months_short: to_array(short(&MONTHS)),
            days: to_array(owned(&DAYS)),
            days_short: to_array(short(&DAYS)),
            date_fmt: "%F".into(),
            time_fmt: "%H:%M:%S".into(),
            am: "AM".into(),
            pm: "PM".into(),
            first_weekday: Weekday::Monday,
        }
    }

    /// The user's locale from the environment (`LC_ALL`, `LC_TIME`,
    /// `LANG`); the C locale where that is unavailable.
    pub fn from_env() -> Locale {
        Locale::load("").unwrap_or_else(Locale::posix)
    }

    /// A named locale (`de_DE.UTF-8`; "" is the environment's), or `None`
    /// when the system has no such locale.
    pub fn load(name: &str) -> Option<Locale> {
        let c = std::ffi::CString::new(name).ok()?;
        // SAFETY: `c` is a valid C string; the returned locale object is
        // used only below and freed before returning.
        let loc = unsafe { libc::newlocale(1 << libc::LC_TIME, c.as_ptr(), std::ptr::null_mut()) };
        if loc.is_null() {
            return None;
        }
        let item = |i: libc::nl_item| -> Option<String> {
            // SAFETY: `loc` is a live locale object; nl_langinfo_l returns
            // a NUL-terminated string owned by it (valid until freelocale)
            // or a pointer to an empty string; it is copied at once.
            let p = unsafe { libc::nl_langinfo_l(i, loc) };
            if p.is_null() {
                return None;
            }
            let s = unsafe { CStr::from_ptr(p) }.to_str().ok()?;
            Some(s.to_owned())
        };
        let base = Locale::posix();
        let names = |first: libc::nl_item, n: usize, sunday_first: bool, fallback: &[String]| {
            let mut v: Vec<String> = (0..n as libc::nl_item)
                .map(|i| item(first + i).filter(|s| !s.is_empty()))
                .zip(fallback_cycle(fallback, sunday_first))
                .map(|(got, fb)| got.unwrap_or(fb))
                .collect();
            if sunday_first {
                // nl_langinfo lists Sunday first; Weekday is Monday first.
                v.rotate_left(1);
            }
            v
        };
        let out = Locale {
            months: to_array(names(libc::MON_1, 12, false, &base.months)),
            months_short: to_array(names(libc::ABMON_1, 12, false, &base.months_short)),
            days: to_array(names(libc::DAY_1, 7, true, &base.days)),
            days_short: to_array(names(libc::ABDAY_1, 7, true, &base.days_short)),
            date_fmt: item(libc::D_FMT)
                .filter(|s| !s.is_empty())
                .unwrap_or(base.date_fmt.clone()),
            time_fmt: item(libc::T_FMT)
                .filter(|s| !s.is_empty())
                .unwrap_or(base.time_fmt.clone()),
            am: item(libc::AM_STR).unwrap_or(base.am.clone()),
            pm: item(libc::PM_STR).unwrap_or(base.pm.clone()),
            first_weekday: {
                // SAFETY: as above. FIRST_WEEKDAY points at one byte
                // (1 = Sunday); WEEK_1STDAY's "pointer" is the number
                // itself (19971130 = a Sunday, 19971201 = a Monday).
                let (fw, w1) = unsafe {
                    (
                        libc::nl_langinfo_l(NL_TIME_FIRST_WEEKDAY, loc),
                        libc::nl_langinfo_l(NL_TIME_WEEK_1STDAY, loc),
                    )
                };
                let fw = if fw.is_null() {
                    0
                } else {
                    // SAFETY: non-null, points at a readable byte.
                    i64::from(unsafe { *fw.cast::<u8>() })
                };
                // glibc builds the "pointer" from a 32-bit word: the upper
                // half of a 64-bit pointer is whatever was in the register.
                let w1 = i64::from(w1 as usize as u32);
                first_weekday_of(fw, w1).unwrap_or(base.first_weekday)
            },
        };
        // SAFETY: `loc` came from newlocale and is not used afterwards.
        unsafe { libc::freelocale(loc) };
        Some(out)
    }

    /// The first day of the week.
    pub fn first_weekday(&self) -> Weekday {
        self.first_weekday
    }

    /// Month name for `month` 1..=12 (empty otherwise).
    pub fn month_name(&self, month: u8, short: bool) -> &str {
        let list = if short {
            &self.months_short
        } else {
            &self.months
        };
        month
            .checked_sub(1)
            .and_then(|i| list.get(usize::from(i)))
            .map_or("", String::as_str)
    }

    pub fn weekday_name(&self, w: Weekday, short: bool) -> &str {
        if short { &self.days_short } else { &self.days }
            .get(w.index())
            .map_or("", String::as_str)
    }

    /// True when the locale writes the time on a 24-hour clock.
    pub fn uses_24h(&self) -> bool {
        let f = self.time_fmt.replace("%%", "");
        !["%I", "%l", "%r", "%p", "%P", "%-I", "%_I"]
            .iter()
            .any(|c| f.contains(c))
    }

    fn order(&self) -> Order {
        let f = &self.date_fmt;
        let pos = |keys: &[&str]| keys.iter().filter_map(|k| f.find(k)).min();
        let (m, d, y) = (
            pos(&["%m", "%b", "%B", "%h", "%-m"]),
            pos(&["%d", "%e", "%-d"]),
            pos(&["%Y", "%y", "%F", "%D"]),
        );
        match (m, d, y) {
            _ if f.contains("%F") => Order::Ymd,
            (_, _, Some(y)) if m.is_none_or(|m| y < m) && d.is_none_or(|d| y < d) => Order::Ymd,
            (Some(m), Some(d), _) if m < d => Order::Mdy,
            _ => Order::Dmy,
        }
    }

    pub fn format_date(&self, d: CivilDate, style: DateStyle) -> String {
        let month = self.month_name(d.month, false);
        let wd = self.weekday_name(d.weekday(), false);
        match style {
            DateStyle::Iso => d.to_string(),
            DateStyle::MonthYear => format!("{month} {}", d.year),
            DateStyle::Short => {
                let s = self.strftime(&self.date_fmt, Some(d), None);
                if s.trim().is_empty() {
                    d.to_string()
                } else {
                    s
                }
            }
            DateStyle::Long => match self.order() {
                Order::Mdy => format!("{wd}, {month} {}, {}", d.day, d.year),
                Order::Dmy => format!("{wd}, {} {month} {}", d.day, d.year),
                Order::Ymd => format!("{} {month} {}, {wd}", d.year, d.day),
            },
        }
    }

    /// Read a date typed in the locale's short order (`12/09/2026`,
    /// `09.12.2026`, `2026/12/09`), any non-digit as separator and a
    /// two-digit year as 20yy; an ISO `2026-12-09` is understood in every
    /// locale. `None` for anything that is not a real date.
    pub fn parse_date(&self, s: &str) -> Option<CivilDate> {
        let groups: Vec<&str> = s
            .split(|c: char| !c.is_ascii_digit())
            .filter(|g| !g.is_empty())
            .collect();
        let [a, b, c] = groups[..] else {
            return None;
        };
        let num = |g: &str| g.parse::<i32>().ok();
        let order = if a.len() >= 3 {
            Order::Ymd
        } else {
            self.order()
        };
        let (ys, ms, ds) = match order {
            Order::Ymd => (a, b, c),
            Order::Mdy => (c, a, b),
            Order::Dmy => (c, b, a),
        };
        let year = num(ys)?;
        let year = if ys.len() <= 2 { 2000 + year } else { year };
        CivilDate::new(
            year,
            u8::try_from(num(ms)?).ok()?,
            u8::try_from(num(ds)?).ok()?,
        )
    }

    /// `14:03`, `14:03:07`, or on a 12-hour clock `2:03 PM`.
    pub fn format_time(&self, h: u8, m: u8, s: Option<u8>) -> String {
        self.format_time_in(h, m, s, !self.uses_24h())
    }

    /// Like [`Locale::format_time`] with the clock chosen by the caller.
    pub fn format_time_in(&self, h: u8, m: u8, s: Option<u8>, hour12: bool) -> String {
        let sep = self.time_separator();
        let secs = s.map_or_else(String::new, |s| format!("{sep}{s:02}"));
        if hour12 {
            let (h12, pm) = ((h + 11) % 12 + 1, h % 24 >= 12);
            let suffix = if pm { &self.pm } else { &self.am };
            let suffix = if suffix.is_empty() {
                if pm { "PM" } else { "AM" }
            } else {
                suffix
            };
            format!("{h12}{sep}{m:02}{secs} {suffix}")
        } else {
            format!("{h:02}{sep}{m:02}{secs}")
        }
    }

    /// The character between hours and minutes in the locale's time
    /// format (`:`, or `.` in Finnish and Danish).
    fn time_separator(&self) -> char {
        let f = &self.time_fmt;
        ["%H", "%I", "%k", "%l"]
            .iter()
            .filter_map(|k| f.find(k).map(|i| i + k.len()))
            .min()
            .and_then(|i| f[i..].chars().next())
            .filter(|c| matches!(c, ':' | '.' | 'h'))
            .map_or(':', |c| if c == 'h' { ':' } else { c })
    }

    /// Expand a strftime-style pattern for a date and/or a time: the
    /// conversions `%a %A %b %B %h %d %e %m %y %Y %j %H %I %k %l %M %S %p
    /// %P %T %R %r %D %F %%` and the `-` flag (no padding). Anything else
    /// is copied unchanged.
    pub fn strftime(
        &self,
        fmt: &str,
        date: Option<CivilDate>,
        time: Option<(u8, u8, u8)>,
    ) -> String {
        let mut out = String::new();
        let mut it = fmt.chars().peekable();
        while let Some(c) = it.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            let bare = it.next_if(|c| matches!(c, '-' | '_')).is_some();
            let Some(k) = it.next() else {
                out.push('%');
                break;
            };
            let pad = |v: u32, width: usize, fill: char| {
                let s = v.to_string();
                if bare || s.len() >= width {
                    s
                } else {
                    format!("{}{s}", fill.to_string().repeat(width - s.len()))
                }
            };
            let (h, mi, s) = time.map_or((0, 0, 0), |(h, m, s)| {
                (u32::from(h), u32::from(m), u32::from(s))
            });
            let h12 = (h + 11) % 12 + 1;
            let piece = match (k, date) {
                ('%', _) => Some("%".to_owned()),
                ('a', Some(d)) => Some(self.weekday_name(d.weekday(), true).to_owned()),
                ('A', Some(d)) => Some(self.weekday_name(d.weekday(), false).to_owned()),
                ('b' | 'h', Some(d)) => Some(self.month_name(d.month, true).to_owned()),
                ('B', Some(d)) => Some(self.month_name(d.month, false).to_owned()),
                ('d', Some(d)) => Some(pad(u32::from(d.day), 2, '0')),
                ('e', Some(d)) => Some(pad(u32::from(d.day), 2, ' ')),
                ('m', Some(d)) => Some(pad(u32::from(d.month), 2, '0')),
                ('y', Some(d)) => Some(pad(d.year.rem_euclid(100) as u32, 2, '0')),
                ('Y', Some(d)) => Some(d.year.to_string()),
                ('j', Some(d)) => Some(pad(u32::from(d.ordinal()), 3, '0')),
                ('F', Some(d)) => Some(d.to_string()),
                ('D', Some(d)) => Some(self.strftime("%m/%d/%y", Some(d), None)),
                ('H', _) => Some(pad(h, 2, '0')),
                ('k', _) => Some(pad(h, 2, ' ')),
                ('I', _) => Some(pad(h12, 2, '0')),
                ('l', _) => Some(pad(h12, 2, ' ')),
                ('M', _) => Some(pad(mi, 2, '0')),
                ('S', _) => Some(pad(s, 2, '0')),
                ('p', _) => Some(if h >= 12 {
                    self.pm.clone()
                } else {
                    self.am.clone()
                }),
                ('P', _) => Some(
                    if h >= 12 {
                        self.pm.clone()
                    } else {
                        self.am.clone()
                    }
                    .to_lowercase(),
                ),
                ('T', _) => Some(self.strftime("%H:%M:%S", None, time)),
                ('R', _) => Some(self.strftime("%H:%M", None, time)),
                ('r', _) => Some(self.strftime("%I:%M:%S %p", None, time)),
                _ => None,
            };
            match piece {
                Some(p) => out.push_str(&p),
                None => {
                    out.push('%');
                    if bare {
                        out.push('-');
                    }
                    out.push(k);
                }
            }
        }
        out
    }
}

/// The weekday glibc's `first_weekday` (1 = the day `week_1stday` falls on,
/// 2 = the next …) names; `None` for values it does not define.
fn first_weekday_of(first_weekday: i64, week_1stday: i64) -> Option<Weekday> {
    let base = match week_1stday {
        19_971_130 => Weekday::Sunday,
        19_971_201 => Weekday::Monday,
        _ => return None,
    };
    (1..=7)
        .contains(&first_weekday)
        .then(|| base.plus(first_weekday - 1))
}

fn to_array<const N: usize>(v: Vec<String>) -> [String; N] {
    let mut it = v.into_iter();
    std::array::from_fn(|_| it.next().unwrap_or_default())
}

/// The Monday-first fallback names in the order `nl_langinfo` lists them
/// (Sunday first for weekdays).
fn fallback_cycle(fallback: &[String], sunday_first: bool) -> impl Iterator<Item = String> + '_ {
    let n = fallback.len();
    (0..n).map(move |i| {
        let j = if sunday_first { (i + 6) % 7 } else { i };
        fallback.get(j).cloned().unwrap_or_default()
    })
}

static LOCALE: OnceLock<Locale> = OnceLock::new();

/// The user's locale, read on first use.
pub fn locale() -> &'static Locale {
    LOCALE.get_or_init(Locale::from_env)
}

pub fn first_weekday() -> Weekday {
    locale().first_weekday()
}

pub fn month_name(month: u8, short: bool) -> &'static str {
    locale().month_name(month, short)
}

pub fn weekday_name(w: Weekday, short: bool) -> &'static str {
    locale().weekday_name(w, short)
}

pub fn uses_24h() -> bool {
    locale().uses_24h()
}

pub fn format_date(d: CivilDate, style: DateStyle) -> String {
    locale().format_date(d, style)
}

pub fn format_time(h: u8, m: u8, s: Option<u8>) -> String {
    locale().format_time(h, m, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u8, day: u8) -> CivilDate {
        CivilDate::new(y, m, day).unwrap()
    }

    /// A German-style locale built by hand (no system locale needed).
    fn german() -> Locale {
        let mut l = Locale::posix();
        l.date_fmt = "%d.%m.%Y".into();
        l.months[11] = "Dezember".into();
        l.days[2] = "Mittwoch".into();
        l
    }

    /// An American-style locale: 12-hour clock, Sunday first.
    fn american() -> Locale {
        let mut l = Locale::posix();
        l.date_fmt = "%m/%d/%Y".into();
        l.time_fmt = "%r".into();
        l.first_weekday = Weekday::Sunday;
        l
    }

    #[test]
    fn validation_and_ranges() {
        assert!(CivilDate::new(2026, 2, 29).is_none());
        assert!(CivilDate::new(2028, 2, 29).is_some());
        assert!(CivilDate::new(1900, 2, 29).is_none());
        assert!(CivilDate::new(2000, 2, 29).is_some());
        assert!(CivilDate::new(0, 1, 1).is_none());
        assert!(CivilDate::new(10_000, 1, 1).is_none());
        assert!(CivilDate::new(2026, 13, 1).is_none());
        assert!(CivilDate::new(2026, 4, 31).is_none());
        assert_eq!(days_in_month(2026, 0), 0);
    }

    #[test]
    fn weekdays_and_ordinals() {
        assert_eq!(d(1970, 1, 1).weekday(), Weekday::Thursday);
        assert_eq!(d(2026, 12, 9).weekday(), Weekday::Wednesday);
        assert_eq!(d(2000, 2, 29).weekday(), Weekday::Tuesday);
        assert_eq!(d(1, 1, 1).weekday(), Weekday::Monday);
        assert_eq!(d(2026, 12, 31).ordinal(), 365);
        assert_eq!(d(2028, 12, 31).ordinal(), 366);
        assert_eq!(Weekday::Sunday.plus(1), Weekday::Monday);
        assert_eq!(Weekday::Monday.plus(-1), Weekday::Sunday);
        assert_eq!(Weekday::Saturday.days_since(Weekday::Sunday), 6);
        assert_eq!(Weekday::Sunday.days_since(Weekday::Monday), 6);
    }

    #[test]
    fn adding_days_crosses_months_years_and_leap_days() {
        assert_eq!(d(2026, 12, 31).add_days(1), d(2027, 1, 1));
        assert_eq!(d(2027, 1, 1).add_days(-1), d(2026, 12, 31));
        assert_eq!(d(2028, 2, 28).add_days(1), d(2028, 2, 29));
        assert_eq!(d(2027, 2, 28).add_days(1), d(2027, 3, 1));
        assert_eq!(d(2026, 1, 1).add_days(365), d(2027, 1, 1));
        assert_eq!(d(2028, 1, 1).add_days(366), d(2029, 1, 1));
        assert_eq!(
            d(2026, 12, 9).add_days(10_000).add_days(-10_000),
            d(2026, 12, 9)
        );
        // The ends saturate instead of wrapping.
        assert_eq!(CivilDate::MAX.add_days(1), CivilDate::MAX);
        assert_eq!(CivilDate::MIN.add_days(-1), CivilDate::MIN);
        assert_eq!(d(2026, 1, 1).add_days(i64::MAX), CivilDate::MAX);
        assert_eq!(d(2026, 1, 1).add_days(i64::MIN), CivilDate::MIN);
    }

    #[test]
    fn adding_months_clamps_the_day() {
        assert_eq!(d(2026, 1, 31).add_months(1), d(2026, 2, 28));
        assert_eq!(d(2028, 1, 31).add_months(1), d(2028, 2, 29));
        assert_eq!(d(2026, 1, 31).add_months(2), d(2026, 3, 31));
        assert_eq!(d(2026, 3, 31).add_months(-1), d(2026, 2, 28));
        assert_eq!(d(2026, 12, 15).add_months(1), d(2027, 1, 15));
        assert_eq!(d(2026, 1, 15).add_months(-1), d(2025, 12, 15));
        assert_eq!(d(2026, 6, 15).add_months(-18), d(2024, 12, 15));
        assert_eq!(d(2026, 6, 15).add_months(0), d(2026, 6, 15));
        assert_eq!(d(2028, 2, 29).add_years(1), d(2029, 2, 28));
        assert_eq!(d(2028, 2, 29).add_years(4), d(2032, 2, 29));
        assert_eq!(d(2026, 6, 15).add_months(i32::MAX), CivilDate::MAX);
        assert_eq!(d(2026, 6, 15).add_months(i32::MIN), CivilDate::MIN);
    }

    #[test]
    fn monthly_recurrence_on_the_31st_by_growing_the_offset() {
        // "Every month on the 31st": each occurrence from the original.
        let start = d(2026, 1, 31);
        let days: Vec<u8> = (0..12).map(|n| start.add_months(n).day).collect();
        assert_eq!(days, [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]);
        // Weekly recurrence keeps the weekday through a year boundary.
        let weekly: Vec<CivilDate> = (0..4).map(|n| d(2026, 12, 16).add_days(7 * n)).collect();
        assert!(weekly.iter().all(|x| x.weekday() == Weekday::Wednesday));
        assert_eq!(weekly[3], d(2027, 1, 6));
    }

    #[test]
    fn week_starts_and_iso_weeks() {
        let w = d(2026, 12, 9); // Wednesday
        assert_eq!(w.week_start(Weekday::Monday), d(2026, 12, 7));
        assert_eq!(w.week_start(Weekday::Sunday), d(2026, 12, 6));
        assert_eq!(w.week_start(Weekday::Saturday), d(2026, 12, 5));
        assert_eq!(w.week_start(Weekday::Wednesday), w);
        assert_eq!(d(2026, 12, 9).month_start(), d(2026, 12, 1));
        assert_eq!(d(2026, 1, 1).iso_week(), (2026, 1));
        assert_eq!(d(2021, 1, 3).iso_week(), (2020, 53));
        assert_eq!(d(2024, 12, 30).iso_week(), (2025, 1));
        assert_eq!(d(2026, 12, 31).iso_week(), (2026, 53));
        assert_eq!(d(2026, 6, 15).iso_week(), (2026, 25));
    }

    #[test]
    fn unix_time_in_zones_changes_the_date_at_midnight() {
        let t = d(2026, 12, 9).days() * 86_400 + 23 * 3600 + 30 * 60; // 23:30 UTC
        assert_eq!(CivilDate::of_unix(t, 0), d(2026, 12, 9));
        assert_eq!(CivilDate::of_unix(t, 3600), d(2026, 12, 10)); // Berlin, winter
        assert_eq!(CivilDate::of_unix(t, 14 * 3600), d(2026, 12, 10)); // Kiritimati
        assert_eq!(CivilDate::of_unix(t, -5 * 3600), d(2026, 12, 9)); // New York
        let early = d(2026, 12, 9).days() * 86_400 + 30 * 60; // 00:30 UTC
        assert_eq!(CivilDate::of_unix(early, -12 * 3600), d(2026, 12, 8));
        assert_eq!(CivilDate::of_unix(-1, 0), d(1969, 12, 31));
        assert_eq!(CivilDate::of_unix(i64::MAX, 0), CivilDate::MAX);
    }

    /// Europe/Berlin 2026: +1 h, clocks forward at 2026-03-29 01:00 UTC and
    /// back at 2026-10-25 01:00 UTC.
    fn berlin(t: i64) -> i64 {
        let spring = d(2026, 3, 29).days() * 86_400 + 3600;
        let autumn = d(2026, 10, 25).days() * 86_400 + 3600;
        if (spring..autumn).contains(&t) {
            7200
        } else {
            3600
        }
    }

    #[test]
    fn wall_clock_to_unix_across_daylight_saving_changes() {
        let midnight = |day: CivilDate| day.at_unix(0, 0, 0, berlin);
        // An ordinary day is 24 h; the day clocks go forward is 23 h and
        // the day they go back 25 h.
        assert_eq!(midnight(d(2026, 6, 1)) - midnight(d(2026, 5, 31)), 86_400);
        assert_eq!(midnight(d(2026, 3, 30)) - midnight(d(2026, 3, 29)), 82_800);
        assert_eq!(
            midnight(d(2026, 10, 26)) - midnight(d(2026, 10, 25)),
            90_000
        );
        // 12:00 local is 11:00 UTC in summer, 11:00 UTC minus nothing in winter.
        let noon = |day: CivilDate| day.at_unix(12, 0, 0, berlin);
        assert_eq!(noon(d(2026, 7, 1)) % 86_400, 10 * 3600);
        assert_eq!(noon(d(2026, 12, 1)) % 86_400, 11 * 3600);
        // Alarm at 02:30 on the forward day does not exist: it rings at
        // 03:30 local (01:30 UTC).
        let gap = d(2026, 3, 29).at_unix(2, 30, 0, berlin);
        assert_eq!(gap % 86_400, 3600 + 30 * 60);
        assert_eq!(CivilDate::of_unix(gap, berlin(gap)), d(2026, 3, 29));
        // 02:30 on the back day happens twice; the first one is meant
        // (00:30 UTC, still summer time).
        let twice = d(2026, 10, 25).at_unix(2, 30, 0, berlin);
        assert_eq!(twice % 86_400, 30 * 60);
        // A daily alarm at 08:00 keeps its wall-clock time on both sides.
        for day in [d(2026, 3, 28), d(2026, 3, 29), d(2026, 3, 30)] {
            let t = day.at_unix(8, 0, 0, berlin);
            assert_eq!((t + berlin(t)).rem_euclid(86_400), 8 * 3600, "{day}");
        }
    }

    #[test]
    fn local_to_unix_in_a_fixed_zone() {
        let tokyo = |_: i64| 9 * 3600;
        assert_eq!(d(1970, 1, 1).at_unix(9, 0, 0, tokyo), 0);
        assert_eq!(d(1970, 1, 1).at_unix(0, 0, 0, tokyo), -9 * 3600);
        let kolkata = |_: i64| 5 * 3600 + 1800;
        assert_eq!(d(1970, 1, 1).at_unix(5, 30, 0, kolkata), 0);
    }

    #[test]
    fn names_orders_and_formats() {
        let de = german();
        assert_eq!(de.month_name(12, false), "Dezember");
        assert_eq!(de.month_name(1, true), "Jan");
        assert_eq!(de.month_name(0, true), "");
        assert_eq!(de.month_name(13, true), "");
        assert_eq!(de.weekday_name(Weekday::Wednesday, false), "Mittwoch");
        assert_eq!(
            de.format_date(d(2026, 12, 9), DateStyle::Short),
            "09.12.2026"
        );
        assert_eq!(
            de.format_date(d(2026, 12, 9), DateStyle::Long),
            "Mittwoch, 9 Dezember 2026"
        );
        assert_eq!(
            de.format_date(d(2026, 12, 9), DateStyle::MonthYear),
            "Dezember 2026"
        );
        let us = american();
        assert_eq!(
            us.format_date(d(2026, 12, 9), DateStyle::Short),
            "12/09/2026"
        );
        assert_eq!(
            us.format_date(d(2026, 12, 9), DateStyle::Long),
            "Wednesday, December 9, 2026"
        );
        assert_eq!(us.format_date(d(2026, 12, 9), DateStyle::Iso), "2026-12-09");
        let c = Locale::posix();
        assert_eq!(
            c.format_date(d(2026, 12, 9), DateStyle::Short),
            "2026-12-09"
        );
        assert_eq!(
            c.format_date(d(2026, 12, 9), DateStyle::Long),
            "2026 December 9, Wednesday"
        );
        assert_eq!(c.first_weekday(), Weekday::Monday);
    }

    #[test]
    fn clock_conventions() {
        let c = Locale::posix();
        assert!(c.uses_24h());
        assert_eq!(c.format_time(14, 3, None), "14:03");
        assert_eq!(c.format_time(0, 5, Some(9)), "00:05:09");
        let us = american();
        assert!(!us.uses_24h());
        assert_eq!(us.format_time(14, 3, None), "2:03 PM");
        assert_eq!(us.format_time(0, 5, Some(9)), "12:05:09 AM");
        assert_eq!(us.format_time(12, 0, None), "12:00 PM");
        assert_eq!(us.format_time(23, 59, None), "11:59 PM");
        // The caller can override the locale's clock.
        assert_eq!(us.format_time_in(14, 3, None, false), "14:03");
        assert_eq!(c.format_time_in(9, 3, None, true), "9:03 AM");
        let mut fi = Locale::posix();
        fi.time_fmt = "%H.%M.%S".into();
        assert_eq!(fi.format_time(9, 3, None), "09.03");
        let mut l = Locale::posix();
        l.time_fmt = "%l:%M %P".into();
        assert!(!l.uses_24h());
        l.time_fmt = "100%%:%H".into();
        assert!(l.uses_24h());
        // An empty AM/PM string (24-hour locales) falls back when asked.
        l.am.clear();
        assert_eq!(l.format_time_in(8, 0, None, true), "8:00 AM");
    }

    #[test]
    fn strftime_conversions() {
        let l = Locale::posix();
        let date = Some(d(2026, 3, 5));
        let time = Some((7, 8, 9));
        assert_eq!(
            l.strftime("%a %A %b %B %h", date, None),
            "Thu Thursday Mar March Mar"
        );
        assert_eq!(
            l.strftime("%d|%e|%-d|%m|%y|%Y|%j", date, None),
            "05| 5|5|03|26|2026|064"
        );
        assert_eq!(
            l.strftime("%H %I %k %l %M %S %p %P", None, time),
            "07 07  7  7 08 09 AM am"
        );
        assert_eq!(
            l.strftime("%T %R %r %D %F %%", date, time),
            "07:08:09 07:08 07:08:09 AM 03/05/26 2026-03-05 %"
        );
        assert_eq!(l.strftime("%Q %", date, time), "%Q %");
        // A date field without a date is left as written.
        assert_eq!(l.strftime("%Y", None, time), "%Y");
    }

    #[test]
    fn typed_dates_follow_the_locales_order() {
        let us = american();
        assert_eq!(us.parse_date("12/09/2026"), Some(d(2026, 12, 9)));
        assert_eq!(us.parse_date(" 1-2-27 "), Some(d(2027, 1, 2)));
        assert_eq!(us.parse_date("2026-12-09"), Some(d(2026, 12, 9)));
        let de = german();
        assert_eq!(de.parse_date("09.12.2026"), Some(d(2026, 12, 9)));
        assert_eq!(de.parse_date("9.12.26"), Some(d(2026, 12, 9)));
        assert_eq!(de.parse_date("2026-12-09"), Some(d(2026, 12, 9)));
        let iso = Locale::posix();
        assert_eq!(iso.parse_date("2026/12/09"), Some(d(2026, 12, 9)));
        for bad in [
            "",
            "12/09",
            "31/02/2026",
            "13.13.2026",
            "a/b/c",
            "1/2/3/4",
            "0.0.0",
        ] {
            assert_eq!(de.parse_date(bad), None, "{bad}");
        }
        // What the locale prints, it reads back.
        for l in [&us, &de, &iso, locale()] {
            for date in [d(2026, 12, 9), d(2028, 2, 29), d(1999, 1, 31)] {
                let text = l.format_date(date, DateStyle::Short);
                assert_eq!(l.parse_date(&text), Some(date), "{text}");
            }
        }
    }

    #[test]
    fn glibc_first_weekday_encoding() {
        assert_eq!(first_weekday_of(1, 19_971_130), Some(Weekday::Sunday));
        assert_eq!(first_weekday_of(2, 19_971_130), Some(Weekday::Monday));
        assert_eq!(first_weekday_of(7, 19_971_130), Some(Weekday::Saturday));
        assert_eq!(first_weekday_of(1, 19_971_201), Some(Weekday::Monday));
        assert_eq!(first_weekday_of(0, 19_971_130), None);
        assert_eq!(first_weekday_of(1, 20_000_101), None);
    }

    #[test]
    fn system_locales_load_or_fall_back() {
        // The C locale is always there.
        let c = Locale::load("C").unwrap();
        assert_eq!(c.month_name(1, false), "January");
        assert_eq!(c.weekday_name(Weekday::Monday, true), "Mon");
        assert!(c.uses_24h());
        assert!(Locale::load("xx_NOWHERE.nothing").is_none());
        // en_US (when installed): 12-hour clock, month first, Sunday first.
        if let Some(us) = Locale::load("en_US.UTF-8") {
            assert!(!us.uses_24h());
            assert_eq!(us.first_weekday(), Weekday::Sunday);
            assert_eq!(us.weekday_name(Weekday::Sunday, false), "Sunday");
            assert_eq!(us.weekday_name(Weekday::Monday, false), "Monday");
            assert_eq!(
                us.format_date(d(2026, 12, 9), DateStyle::Short),
                "12/09/2026"
            );
        }
        // The environment's locale is whatever the user has; it must be
        // usable either way.
        let l = locale();
        assert!(!l.month_name(6, false).is_empty());
        assert!(!format_time(9, 5, None).is_empty());
        assert_eq!(first_weekday(), l.first_weekday());
        assert!(!month_name(1, true).is_empty());
        assert!(!weekday_name(Weekday::Friday, false).is_empty());
        let _ = uses_24h();
        assert!(!format_date(d(2026, 1, 1), DateStyle::Short).is_empty());
    }
}
