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

use std::fmt;
use std::sync::OnceLock;

use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Unit, Zoned};
use rot_sys::locale::{Item, TimeLocale};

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
        let loc = TimeLocale::load(name)?;
        let item = |i: Item| loc.langinfo(i);
        let base = Locale::posix();
        let names = |item_of: fn(u8) -> Item, n: u8, sunday_first: bool, fallback: &[String]| {
            let mut v: Vec<String> = (0..n)
                .map(|i| item(item_of(i)).filter(|s| !s.is_empty()))
                .zip(fallback_cycle(fallback, sunday_first))
                .map(|(got, fb)| got.unwrap_or(fb))
                .collect();
            if sunday_first {
                // nl_langinfo lists Sunday first; Weekday is Monday first.
                v.rotate_left(1);
            }
            v
        };
        let text = |i: Item, fallback: &String| {
            item(i)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback.clone())
        };
        Some(Locale {
            months: to_array(names(Item::Month, 12, false, &base.months)),
            months_short: to_array(names(Item::MonthShort, 12, false, &base.months_short)),
            days: to_array(names(Item::Day, 7, true, &base.days)),
            days_short: to_array(names(Item::DayShort, 7, true, &base.days_short)),
            date_fmt: text(Item::DateFormat, &base.date_fmt),
            time_fmt: text(Item::TimeFormat, &base.time_fmt),
            time12_fmt: text(Item::Time12Format, &base.time12_fmt),
            datetime_fmt: text(Item::DateTimeFormat, &base.datetime_fmt),
            am: item(Item::Am).unwrap_or(base.am.clone()),
            pm: item(Item::Pm).unwrap_or(base.pm.clone()),
            first_weekday: {
                let (fw, w1) = loc.week_info();
                first_weekday_of(fw, w1).unwrap_or(base.first_weekday)
            },
        })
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

