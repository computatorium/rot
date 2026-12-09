//! Dates and the user's date/time conventions. The calendar, the time
//! zones and daylight saving are `jiff`'s (the system tz database, `TZ`);
//! this module is only *presentation* over jiff values: month and weekday
//! names, the first day of the week, 12/24-hour time, the short date format
//! and glibc-style `strftime`, read from the C library's `LC_TIME` data
//! (`nl_langinfo`) with pure fallbacks (the C locale) when it is absent.
//!
//! The locale is read once with `newlocale(LC_TIME, "")` (the environment's
//! `LC_ALL`/`LC_TIME`/`LANG`) and `nl_langinfo_l`: the process-wide locale is
//! never changed, so it is safe next to threads and to other libraries.
//!
//! [`CivilDate`] is a calendar date (years 1 to 9999) without a time zone,
//! a thin newtype over [`jiff::civil::Date`]. Wall-clock readings become
//! instants through an explicit [`jiff::tz::TimeZone`] ([`local_to_unix`],
//! [`CivilDate::at_unix`]) with jiff's `compatible` disambiguation.

use std::ffi::CStr;
use std::fmt;
use std::sync::OnceLock;

use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Unit, Zoned};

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

impl From<jiff::civil::Weekday> for Weekday {
    fn from(w: jiff::civil::Weekday) -> Weekday {
        Weekday::from_index(i64::from(w.to_monday_zero_offset()))
    }
}

impl From<Weekday> for jiff::civil::Weekday {
    fn from(w: Weekday) -> jiff::civil::Weekday {
        i8::try_from(w.index())
            .ok()
            .and_then(|i| jiff::civil::Weekday::from_monday_zero_offset(i).ok())
            .unwrap_or(jiff::civil::Weekday::Monday)
    }
}

/// A calendar date without a time zone, years 1 to 9999. Ordered
/// chronologically.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CivilDate(Date);

impl fmt::Debug for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}",
            self.year(),
            self.month(),
            self.day()
        )
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// jiff's date, saturated to years 1 to 9999.
impl From<Date> for CivilDate {
    fn from(d: Date) -> CivilDate {
        CivilDate(d.clamp(CivilDate::MIN.0, CivilDate::MAX.0))
    }
}

impl From<CivilDate> for Date {
    fn from(d: CivilDate) -> Date {
        d.0
    }
}

/// Days in `month` (1..=12) of `year`; 0 for an invalid month or a year
/// outside the calendar.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    CivilDate::new(year, month, 1).map_or(0, CivilDate::days_in_month)
}

pub fn is_leap_year(year: i32) -> bool {
    CivilDate::new(year, 1, 1).is_some_and(CivilDate::is_leap_year)
}

/// The Unix epoch as a date.
const EPOCH: Date = Date::constant(1970, 1, 1);

impl CivilDate {
    pub const MIN: CivilDate = CivilDate(Date::constant(1, 1, 1));
    pub const MAX: CivilDate = CivilDate(Date::constant(9999, 12, 31));

    /// A valid date, or `None`.
    pub fn new(year: i32, month: u8, day: u8) -> Option<CivilDate> {
        let date = Date::new(
            i16::try_from(year).ok()?,
            i8::try_from(month).ok()?,
            i8::try_from(day).ok()?,
        )
        .ok()?;
        (date >= CivilDate::MIN.0).then_some(CivilDate(date))
    }

    pub fn year(self) -> i32 {
        i32::from(self.0.year())
    }

    /// 1 to 12.
    pub fn month(self) -> u8 {
        self.0.month().unsigned_abs()
    }

    /// 1 to 31.
    pub fn day(self) -> u8 {
        self.0.day().unsigned_abs()
    }

    /// Days since 1970-01-01 to a date, saturating at [`CivilDate::MIN`]
    /// and [`CivilDate::MAX`].
    pub fn from_days(days: i64) -> CivilDate {
        let days = days.clamp(CivilDate::MIN.days(), CivilDate::MAX.days());
        let saturated = if days < 0 {
            CivilDate::MIN
        } else {
            CivilDate::MAX
        };
        Span::new()
            .try_days(days)
            .and_then(|s| EPOCH.checked_add(s))
            .map_or(saturated, CivilDate::from)
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        self.0
            .since((Unit::Day, EPOCH))
            .map_or(0, |s| i64::from(s.get_days()))
    }

    pub fn weekday(self) -> Weekday {
        self.0.weekday().into()
    }

    pub fn is_leap_year(self) -> bool {
        self.0.in_leap_year()
    }

    pub fn days_in_month(self) -> u8 {
        self.0.days_in_month().unsigned_abs()
    }

    /// 1 to 366.
    pub fn ordinal(self) -> u16 {
        u16::try_from(self.0.day_of_year()).unwrap_or(1)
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
        // Past this many months every date saturates anyway.
        const FAR: i64 = 12 * 10_000;
        let saturated = if n < 0 {
            CivilDate::MIN
        } else {
            CivilDate::MAX
        };
        Span::new()
            .try_months(i64::from(n).clamp(-FAR, FAR))
            .and_then(|s| self.0.checked_add(s))
            .map_or(saturated, CivilDate::from)
    }

    /// `n` years later; 29 February becomes 28 February in common years.
    pub fn add_years(self, n: i32) -> CivilDate {
        self.add_months(n.saturating_mul(12))
    }

    /// The first day of this date's month.
    pub fn month_start(self) -> CivilDate {
        CivilDate(self.0.first_of_month())
    }

    /// The last day of this date's month.
    pub fn month_end(self) -> CivilDate {
        CivilDate(self.0.last_of_month())
    }

    /// The most recent `first` on or before this date (the start of its
    /// week).
    pub fn week_start(self, first: Weekday) -> CivilDate {
        self.add_days(-(self.weekday().days_since(first) as i64))
    }

    /// ISO 8601 week-numbering year and week (1 to 53).
    pub fn iso_week(self) -> (i32, u8) {
        let w = self.0.iso_week_date();
        (i32::from(w.year()), w.week().unsigned_abs())
    }

    /// The date `secs` Unix seconds fall on at `offset` seconds east of UTC.
    pub fn of_unix(secs: i64, offset: i64) -> CivilDate {
        CivilDate::from_days(secs.saturating_add(offset).div_euclid(86_400))
    }

    /// Today in the local time zone.
    pub fn today() -> CivilDate {
        CivilDate::from(Zoned::now().date())
    }

    /// Unix seconds of `h:m:s` on this date in `tz`, as in
    /// [`local_to_unix`]; `None` for an impossible time of day.
    pub fn at_unix(self, h: u8, m: u8, s: u8, tz: &TimeZone) -> Option<i64> {
        // `Date::at` panics on an impossible time; `Time::new` reports it.
        let time = jiff::civil::Time::new(
            i8::try_from(h).ok()?,
            i8::try_from(m).ok()?,
            i8::try_from(s).ok()?,
            0,
        )
        .ok()?;
        let time = self.0.to_datetime(time);
        let zoned = time.to_zoned(tz.clone()).ok()?;
        Some(zoned.timestamp().as_second())
    }
}

/// Unix seconds of a wall-clock reading (`local` = seconds since
/// 1970-01-01 00:00 on the wall clock) in `tz`, `None` outside the
/// calendar.
///
/// Where the reading happens twice (clocks set back) the earlier instant
/// is returned; where it never happens (clocks set forward) the reading is
/// taken with the offset from before the change, which lands the time
/// after the gap (02:30 in a 02:00 to 03:00 gap is 03:30). That is jiff's
/// `compatible` disambiguation.
pub fn local_to_unix(local: i64, tz: &TimeZone) -> Option<i64> {
    let days = local.div_euclid(86_400);
    let day = CivilDate::from_days(days);
    if day.days() != days {
        return None;
    }
    let s = local.rem_euclid(86_400);
    let part = |v: i64| u8::try_from(v).ok();
    day.at_unix(part(s / 3600)?, part(s / 60 % 60)?, part(s % 60)?, tz)
}

/// The system time zone: `TZ`, else `/etc/localtime`, from the system tz
/// database (`/usr/share/zoneinfo`); UTC when it cannot be determined.
pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

/// `secs` seconds east of UTC as a fixed zone; UTC for an impossible offset.
pub fn fixed_zone(secs: i64) -> TimeZone {
    i32::try_from(secs)
        .ok()
        .and_then(|s| Offset::from_seconds(s).ok())
        .map_or(TimeZone::UTC, TimeZone::fixed)
}

/// The user's language as a BCP 47 tag (`ja-JP`, `de`), from `LC_ALL`,
/// `LC_CTYPE`, then `LANG`; `None` for the C/POSIX locale or when unset.
pub fn language_tag() -> Option<String> {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let raw = get("LC_ALL")
        .or_else(|| get("LC_CTYPE"))
        .or_else(|| get("LANG"))?;
    language_tag_of(&raw)
}

/// `ja_JP.UTF-8@x` to `ja-JP`; `None` for `C`/`POSIX`.
fn language_tag_of(raw: &str) -> Option<String> {
    let base = raw.split(['.', '@']).next().unwrap_or("");
    let valid = !base.is_empty()
        && base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (valid && !matches!(base, "C" | "POSIX")).then(|| base.replace('_', "-"))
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
    /// strftime-style date and time (`%c`).
    datetime_fmt: String,
    /// strftime-style 12-hour time (`%r`).
    time12_fmt: String,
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
            datetime_fmt: "%a %b %e %H:%M:%S %Y".into(),
            time12_fmt: "%I:%M:%S %p".into(),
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
            time12_fmt: item(libc::T_FMT_AMPM)
                .filter(|s| !s.is_empty())
                .unwrap_or(base.time12_fmt.clone()),
            datetime_fmt: item(libc::D_T_FMT)
                .filter(|s| !s.is_empty())
                .unwrap_or(base.datetime_fmt.clone()),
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
        let month = self.month_name(d.month(), false);
        let wd = self.weekday_name(d.weekday(), false);
        match style {
            DateStyle::Iso => d.to_string(),
            DateStyle::MonthYear => format!("{month} {}", d.year()),
            DateStyle::Short => {
                let s = self.strftime(&self.date_fmt, Some(d), None);
                if s.trim().is_empty() {
                    d.to_string()
                } else {
                    s
                }
            }
            DateStyle::Long => match self.order() {
                Order::Mdy => format!("{wd}, {month} {}, {}", d.day(), d.year()),
                Order::Dmy => format!("{wd}, {} {month} {}", d.day(), d.year()),
                Order::Ymd => format!("{} {month} {}, {wd}", d.year(), d.day()),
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
    /// glibc conversions `%a %A %b %B %h %c %C %d %e %m %y %Y %G %j %u %w
    /// %V %H %I %k %l %M %S %p %P %T %R %r %D %F %x %X %n %t %%` and the
    /// `-` and `_` flags (no padding). A conversion that needs a field the
    /// caller did not give (`%Y` without a date) and anything unknown is
    /// copied unchanged. For the zone conversions see
    /// [`Locale::strftime_zoned`].
    pub fn strftime(
        &self,
        fmt: &str,
        date: Option<CivilDate>,
        time: Option<(u8, u8, u8)>,
    ) -> String {
        self.expand(
            fmt,
            &Fields {
                date,
                time,
                zone: None,
            },
            0,
        )
    }

    /// Like [`Locale::strftime`] for a zoned instant, which also gives
    /// `%Z` (zone abbreviation), `%z` (`+0100`) and `%s` (Unix seconds).
    pub fn strftime_zoned(&self, fmt: &str, at: &Zoned) -> String {
        let part = |v: i8| u8::try_from(v).unwrap_or(0);
        self.expand(
            fmt,
            &Fields {
                date: Some(CivilDate::from(at.date())),
                time: Some((part(at.hour()), part(at.minute()), part(at.second()))),
                zone: Some(at),
            },
            0,
        )
    }

    fn expand(&self, fmt: &str, f: &Fields<'_>, depth: u8) -> String {
        // A locale's own patterns never nest this deep; stop a cycle.
        if depth > 3 {
            return fmt.to_owned();
        }
        let sub = |p: &str| self.expand(p, f, depth + 1);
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
            let (h, mi, s) = f.time.map_or((0, 0, 0), |(h, m, s)| {
                (u32::from(h), u32::from(m), u32::from(s))
            });
            let h12 = (h + 11) % 12 + 1;
            let ampm = if h >= 12 { &self.pm } else { &self.am };
            let piece = match (k, f.date) {
                ('%', _) => Some("%".to_owned()),
                ('n', _) => Some("\n".to_owned()),
                ('t', _) => Some("\t".to_owned()),
                ('a', Some(d)) => Some(self.weekday_name(d.weekday(), true).to_owned()),
                ('A', Some(d)) => Some(self.weekday_name(d.weekday(), false).to_owned()),
                ('b' | 'h', Some(d)) => Some(self.month_name(d.month(), true).to_owned()),
                ('B', Some(d)) => Some(self.month_name(d.month(), false).to_owned()),
                ('c', Some(_)) => Some(sub(&self.datetime_fmt)),
                ('C', Some(d)) => Some(pad(d.year().unsigned_abs() / 100, 2, '0')),
                ('d', Some(d)) => Some(pad(u32::from(d.day()), 2, '0')),
                ('e', Some(d)) => Some(pad(u32::from(d.day()), 2, ' ')),
                ('m', Some(d)) => Some(pad(u32::from(d.month()), 2, '0')),
                ('y', Some(d)) => Some(pad(d.year().unsigned_abs() % 100, 2, '0')),
                ('Y', Some(d)) => Some(d.year().to_string()),
                ('G', Some(d)) => Some(d.iso_week().0.to_string()),
                ('V', Some(d)) => Some(pad(u32::from(d.iso_week().1), 2, '0')),
                ('j', Some(d)) => Some(pad(u32::from(d.ordinal()), 3, '0')),
                ('u', Some(d)) => Some((d.weekday().index() + 1).to_string()),
                ('w', Some(d)) => Some((d.weekday().days_since(Weekday::Sunday)).to_string()),
                ('F', Some(d)) => Some(d.to_string()),
                ('D', Some(_)) => Some(sub("%m/%d/%y")),
                ('x', Some(_)) => Some(sub(&self.date_fmt)),
                ('H', _) => Some(pad(h, 2, '0')),
                ('k', _) => Some(pad(h, 2, ' ')),
                ('I', _) => Some(pad(h12, 2, '0')),
                ('l', _) => Some(pad(h12, 2, ' ')),
                ('M', _) => Some(pad(mi, 2, '0')),
                ('S', _) => Some(pad(s, 2, '0')),
                ('p', _) => Some(ampm.clone()),
                ('P', _) => Some(ampm.to_lowercase()),
                ('T', _) => Some(sub("%H:%M:%S")),
                ('R', _) => Some(sub("%H:%M")),
                ('r', _) => Some(sub(&self.time12_fmt)),
                ('X', _) => Some(sub(&self.time_fmt)),
                ('Z', _) => f.zone.map(|z| {
                    z.time_zone()
                        .to_offset_info(z.timestamp())
                        .abbreviation()
                        .to_owned()
                }),
                ('z', _) => f.zone.map(|z| {
                    let secs = z.offset().seconds();
                    let abs = secs.unsigned_abs();
                    let sign = if secs < 0 { '-' } else { '+' };
                    format!("{sign}{:02}{:02}", abs / 3600, abs / 60 % 60)
                }),
                ('s', _) => f.zone.map(|z| z.timestamp().as_second().to_string()),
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

/// What a pattern can draw on.
struct Fields<'a> {
    date: Option<CivilDate>,
    time: Option<(u8, u8, u8)>,
    zone: Option<&'a Zoned>,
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

/// Expand a glibc-style `strftime` pattern for a zoned instant with the
/// user's locale names; see [`Locale::strftime`] for the conversions.
pub fn strftime(at: &Zoned, pattern: &str) -> String {
    locale().strftime_zoned(pattern, at)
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
        let days: Vec<u8> = (0..12).map(|n| start.add_months(n).day()).collect();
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

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    #[test]
    fn wall_clock_to_unix_across_daylight_saving_changes() {
        let berlin = zone("Europe/Berlin");
        let at = |day: CivilDate, h, m| day.at_unix(h, m, 0, &berlin).unwrap();
        let midnight = |day: CivilDate| at(day, 0, 0);
        // An ordinary day is 24 h; the day clocks go forward is 23 h and
        // the day they go back 25 h.
        assert_eq!(midnight(d(2026, 6, 1)) - midnight(d(2026, 5, 31)), 86_400);
        assert_eq!(midnight(d(2026, 3, 30)) - midnight(d(2026, 3, 29)), 82_800);
        assert_eq!(
            midnight(d(2026, 10, 26)) - midnight(d(2026, 10, 25)),
            90_000
        );
        // 12:00 local is 10:00 UTC in summer, 11:00 UTC in winter.
        assert_eq!(at(d(2026, 7, 1), 12, 0) % 86_400, 10 * 3600);
        assert_eq!(at(d(2026, 12, 1), 12, 0) % 86_400, 11 * 3600);
        // 02:30 on the forward day does not exist: like jiff's
        // `compatible` it rings at 03:30 local (01:30 UTC).
        let gap = at(d(2026, 3, 29), 2, 30);
        assert_eq!(gap % 86_400, 3600 + 30 * 60);
        let jiff_compatible = jiff::civil::date(2026, 3, 29)
            .at(2, 30, 0, 0)
            .to_zoned(berlin.clone())
            .unwrap();
        assert_eq!(gap, jiff_compatible.timestamp().as_second());
        assert_eq!(jiff_compatible.hour(), 3);
        // 02:30 on the back day happens twice; the first one is meant
        // (00:30 UTC, still summer time).
        assert_eq!(at(d(2026, 10, 25), 2, 30) % 86_400, 30 * 60);
        // A daily alarm at 08:00 keeps its wall-clock time on both sides.
        for day in [d(2026, 3, 28), d(2026, 3, 29), d(2026, 3, 30)] {
            let z = jiff::Timestamp::from_second(at(day, 8, 0))
                .unwrap()
                .to_zoned(berlin.clone());
            assert_eq!((z.hour(), z.minute()), (8, 0), "{day}");
        }
        assert_eq!(d(2026, 1, 1).at_unix(24, 0, 0, &berlin), None);
    }

    #[test]
    fn wall_seconds_to_unix_in_fixed_and_named_zones() {
        let tokyo = fixed_zone(9 * 3600);
        assert_eq!(local_to_unix(9 * 3600, &tokyo), Some(0));
        assert_eq!(local_to_unix(0, &tokyo), Some(-9 * 3600));
        assert_eq!(d(1970, 1, 1).at_unix(9, 0, 0, &tokyo), Some(0));
        assert_eq!(d(1970, 1, 1).at_unix(0, 0, 0, &tokyo), Some(-9 * 3600));
        let kolkata = fixed_zone(5 * 3600 + 1800);
        assert_eq!(d(1970, 1, 1).at_unix(5, 30, 0, &kolkata), Some(0));
        assert_eq!(fixed_zone(i64::MAX), TimeZone::UTC);
        // Wall seconds in Berlin across the spring change.
        let berlin = zone("Europe/Berlin");
        let wall = d(2026, 3, 29).days() * 86_400 + 2 * 3600 + 30 * 60;
        assert_eq!(
            local_to_unix(wall, &berlin),
            d(2026, 3, 29).at_unix(2, 30, 0, &berlin)
        );
        assert_eq!(local_to_unix(i64::MAX, &berlin), None);
        assert_eq!(local_to_unix(i64::MIN, &berlin), None);
    }

    #[test]
    fn zones_with_other_rules_resolve_through_the_same_path() {
        // Southern hemisphere: Sydney's clocks go forward in October.
        let sydney = zone("Australia/Sydney");
        let before = d(2026, 10, 3).at_unix(12, 0, 0, &sydney).unwrap();
        let after = d(2026, 10, 4).at_unix(12, 0, 0, &sydney).unwrap();
        assert_eq!(after - before, 82_800);
        // Kolkata has no daylight saving and a half-hour offset.
        let kolkata = zone("Asia/Kolkata");
        assert_eq!(
            d(2026, 7, 1).at_unix(5, 30, 0, &kolkata),
            d(2026, 7, 1).at_unix(5, 30, 0, &fixed_zone(19_800))
        );
        // New York 2026-03-08 02:30 is in the gap and lands at 03:30 EDT.
        let ny = zone("America/New_York");
        let t = d(2026, 3, 8).at_unix(2, 30, 0, &ny).unwrap();
        assert_eq!(t, d(2026, 3, 8).at_unix(3, 30, 0, &ny).unwrap());
    }

    #[test]
    fn dates_convert_to_and_from_jiff() {
        let j = jiff::civil::date(2026, 12, 9);
        assert_eq!(CivilDate::from(j), d(2026, 12, 9));
        assert_eq!(Date::from(d(2026, 12, 9)), j);
        // Outside years 1 to 9999 the date saturates.
        assert_eq!(CivilDate::from(jiff::civil::date(-5, 1, 1)), CivilDate::MIN);
        for w in Weekday::ALL {
            assert_eq!(Weekday::from(jiff::civil::Weekday::from(w)), w);
        }
        assert_eq!(
            jiff::civil::Weekday::from(Weekday::Sunday),
            jiff::civil::Weekday::Sunday
        );
        assert_eq!(Weekday::from(j.weekday()), Weekday::Wednesday);
        assert_eq!(d(2026, 12, 9).month_end(), d(2026, 12, 31));
        assert_eq!(d(2028, 2, 3).month_end(), d(2028, 2, 29));
    }

    #[test]
    fn language_tags_from_the_environment_form() {
        assert_eq!(language_tag_of("ja_JP.UTF-8").as_deref(), Some("ja-JP"));
        assert_eq!(language_tag_of("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(language_tag_of("en").as_deref(), Some("en"));
        assert_eq!(language_tag_of("C"), None);
        assert_eq!(language_tag_of("C.UTF-8"), None);
        assert_eq!(language_tag_of("POSIX"), None);
        assert_eq!(language_tag_of(""), None);
        assert_eq!(language_tag_of("a b"), None);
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

    /// glibc's own `strftime_l` for `pattern` at `z`, in the named locale;
    /// `None` when the system has no such locale.
    fn glibc_strftime(locale: &str, pattern: &str, z: &Zoned) -> Option<String> {
        let name = std::ffi::CString::new(locale).ok()?;
        let fmt = std::ffi::CString::new(pattern).ok()?;
        let abbr =
            std::ffi::CString::new(z.time_zone().to_offset_info(z.timestamp()).abbreviation())
                .ok()?;
        // SAFETY: `name` is a valid C string; the locale object is freed
        // below and not used afterwards.
        let loc =
            unsafe { libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut()) };
        if loc.is_null() {
            return None;
        }
        // SAFETY: `tm` is plain data; every field glibc reads is set.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = i32::from(z.year()) - 1900;
        tm.tm_mon = i32::from(z.month()) - 1;
        tm.tm_mday = i32::from(z.day());
        tm.tm_hour = i32::from(z.hour());
        tm.tm_min = i32::from(z.minute());
        tm.tm_sec = i32::from(z.second());
        tm.tm_wday = i32::from(z.weekday().to_sunday_zero_offset());
        tm.tm_yday = i32::from(z.day_of_year()) - 1;
        tm.tm_zone = abbr.as_ptr();
        let mut buf = [0u8; 512];
        // SAFETY: `buf` is valid for its length, `fmt` and `abbr` are C
        // strings that outlive the call, `loc` is a live locale object.
        let n =
            unsafe { libc::strftime_l(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr(), &tm, loc) };
        // SAFETY: `loc` came from newlocale.
        unsafe { libc::freelocale(loc) };
        String::from_utf8(buf.get(..n)?.to_vec()).ok()
    }

    /// The conversions compared with glibc; `%z` and `%s` need a
    /// zone offset in `tm` and are covered by the table tests instead.
    const PATTERNS: [&str; 30] = [
        "%a", "%A", "%b", "%B", "%h", "%c", "%C", "%d", "%e", "%m", "%y", "%Y", "%G", "%j", "%u",
        "%w", "%V", "%H", "%I", "%k", "%l", "%M", "%S", "%p", "%P", "%T", "%R", "%r", "%D", "%F",
    ];
    const MORE: [&str; 3] = ["%x", "%X", "%%"];

    #[test]
    fn strftime_table_in_the_c_locale() {
        let at = jiff::civil::date(2026, 3, 5)
            .at(7, 8, 9, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        let c = Locale::posix();
        let expect = [
            ("%a", "Thu"),
            ("%A", "Thursday"),
            ("%b", "Mar"),
            ("%B", "March"),
            ("%c", "Thu Mar  5 07:08:09 2026"),
            ("%C", "20"),
            ("%d", "05"),
            ("%e", " 5"),
            ("%m", "03"),
            ("%y", "26"),
            ("%Y", "2026"),
            ("%G", "2026"),
            ("%j", "064"),
            ("%u", "4"),
            ("%w", "4"),
            ("%V", "10"),
            ("%H", "07"),
            ("%I", "07"),
            ("%k", " 7"),
            ("%l", " 7"),
            ("%M", "08"),
            ("%S", "09"),
            ("%p", "AM"),
            ("%P", "am"),
            ("%r", "07:08:09 AM"),
            ("%x", "2026-03-05"),
            ("%X", "07:08:09"),
            ("%z", "+0100"),
            ("%Z", "CET"),
            ("%s", "1772690889"),
            ("%a, %d %b %Y", "Thu, 05 Mar 2026"),
            ("%Q", "%Q"),
        ];
        for (pattern, want) in expect {
            assert_eq!(c.strftime_zoned(pattern, &at), want, "{pattern}");
        }
        // Afternoon, Sunday and an ISO week that belongs to the old year.
        let later = jiff::civil::date(2027, 1, 3)
            .at(15, 4, 5, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        assert_eq!(
            c.strftime_zoned("%a %G-W%V-%u %w %I %p %l", &later),
            "Sun 2026-W53-7 0 03 PM  3"
        );
        // Summer time shows in %z and %Z.
        let summer = jiff::civil::date(2026, 7, 1)
            .at(12, 0, 0, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        assert_eq!(c.strftime_zoned("%z %Z", &summer), "+0200 CEST");
    }

    #[test]
    fn strftime_table_in_german() {
        // What glibc's de_DE gives: names from LC_TIME, no AM/PM strings.
        let mut de = Locale::posix();
        de.days_short[3] = "Do".into();
        de.days[3] = "Donnerstag".into();
        de.months_short[2] = "Mär".into();
        de.months[2] = "März".into();
        de.date_fmt = "%d.%m.%Y".into();
        de.time_fmt = "%T".into();
        de.datetime_fmt = "%a %d %b %Y %T %Z".into();
        de.am.clear();
        de.pm.clear();
        let at = jiff::civil::date(2026, 3, 5)
            .at(15, 8, 9, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        let expect = [
            ("%a %A", "Do Donnerstag"),
            ("%b %B %h", "Mär März Mär"),
            ("%x", "05.03.2026"),
            ("%X", "15:08:09"),
            ("%c", "Do 05 Mär 2026 15:08:09 CET"),
            ("%p|%P", "|"),
            ("%l:%M", " 3:08"),
        ];
        for (pattern, want) in expect {
            assert_eq!(de.strftime_zoned(pattern, &at), want, "{pattern}");
        }
    }

    #[test]
    fn strftime_matches_glibc() {
        let times = [
            jiff::civil::date(2026, 3, 5).at(7, 8, 9, 0),
            jiff::civil::date(2027, 1, 3).at(15, 4, 5, 0),
            jiff::civil::date(2026, 7, 1).at(0, 0, 0, 0),
            jiff::civil::date(2028, 12, 31).at(23, 59, 59, 0),
        ];
        let mut compared = 0;
        // C always exists; de_DE and en_US only where installed.
        for name in ["C", "en_US.UTF-8", "de_DE.UTF-8", "de_DE"] {
            let Some(ours) = Locale::load(name) else {
                continue;
            };
            for t in &times {
                let z = (*t).in_tz("Europe/Berlin").unwrap();
                for pattern in PATTERNS.iter().chain(MORE.iter()) {
                    let Some(want) = glibc_strftime(name, pattern, &z) else {
                        continue;
                    };
                    assert_eq!(ours.strftime_zoned(pattern, &z), want, "{name} {pattern}");
                    compared += 1;
                }
            }
        }
        assert!(compared > 0, "the C locale is always available");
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
