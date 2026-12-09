use std::fmt;
use std::sync::OnceLock;

use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Unit, Zoned};
use rot_sys::locale::{Item, TimeLocale};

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

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(i: i64) -> Weekday {
        Weekday::ALL
            .get(i.rem_euclid(7) as usize)
            .copied()
            .unwrap_or(Weekday::Monday)
    }

    pub fn plus(self, n: i64) -> Weekday {
        Weekday::from_index(self.index() as i64 + n)
    }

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

pub fn days_in_month(year: i32, month: u8) -> u8 {
    CivilDate::new(year, month, 1).map_or(0, CivilDate::days_in_month)
}

pub fn is_leap_year(year: i32) -> bool {
    CivilDate::new(year, 1, 1).is_some_and(CivilDate::is_leap_year)
}

const EPOCH: Date = Date::constant(1970, 1, 1);

impl CivilDate {
    pub const MIN: CivilDate = CivilDate(Date::constant(1, 1, 1));
    pub const MAX: CivilDate = CivilDate(Date::constant(9999, 12, 31));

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

    pub fn month(self) -> u8 {
        self.0.month().unsigned_abs()
    }

    pub fn day(self) -> u8 {
        self.0.day().unsigned_abs()
    }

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

    pub fn ordinal(self) -> u16 {
        u16::try_from(self.0.day_of_year()).unwrap_or(1)
    }

    pub fn add_days(self, n: i64) -> CivilDate {
        CivilDate::from_days(self.days().saturating_add(n))
    }

    pub fn add_months(self, n: i32) -> CivilDate {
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

    pub fn add_years(self, n: i32) -> CivilDate {
        self.add_months(n.saturating_mul(12))
    }

    pub fn month_start(self) -> CivilDate {
        CivilDate(self.0.first_of_month())
    }

    pub fn month_end(self) -> CivilDate {
        CivilDate(self.0.last_of_month())
    }

    pub fn week_start(self, first: Weekday) -> CivilDate {
        self.add_days(-(self.weekday().days_since(first) as i64))
    }

    pub fn iso_week(self) -> (i32, u8) {
        let w = self.0.iso_week_date();
        (i32::from(w.year()), w.week().unsigned_abs())
    }

    pub fn of_unix(secs: i64, offset: i64) -> CivilDate {
        CivilDate::from_days(secs.saturating_add(offset).div_euclid(86_400))
    }

    pub fn today() -> CivilDate {
        CivilDate::from(Zoned::now().date())
    }

    pub fn at_unix(self, h: u8, m: u8, s: u8, tz: &TimeZone) -> Option<i64> {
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

pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

pub fn fixed_zone(secs: i64) -> TimeZone {
    i32::try_from(secs)
        .ok()
        .and_then(|s| Offset::from_seconds(s).ok())
        .map_or(TimeZone::UTC, TimeZone::fixed)
}

pub fn language_tag() -> Option<String> {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let raw = get("LC_ALL")
        .or_else(|| get("LC_CTYPE"))
        .or_else(|| get("LANG"))?;
    language_tag_of(&raw)
}

fn language_tag_of(raw: &str) -> Option<String> {
    let base = raw.split(['.', '@']).next().unwrap_or("");
    let valid = !base.is_empty()
        && base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (valid && !matches!(base, "C" | "POSIX")).then(|| base.replace('_', "-"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateStyle {
    Short,

    Long,

    Iso,

    MonthYear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Mdy,
    Dmy,
    Ymd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locale {
    months: [String; 12],
    months_short: [String; 12],

    days: [String; 7],
    days_short: [String; 7],

    date_fmt: String,

    time_fmt: String,

    datetime_fmt: String,

    time12_fmt: String,
    am: String,
    pm: String,
    first_weekday: Weekday,
}

impl Locale {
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

    pub fn from_env() -> Locale {
        Locale::load("").unwrap_or_else(Locale::posix)
    }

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

    pub fn first_weekday(&self) -> Weekday {
        self.first_weekday
    }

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

    pub fn format_time(&self, h: u8, m: u8, s: Option<u8>) -> String {
        self.format_time_in(h, m, s, !self.uses_24h())
    }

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

struct Fields<'a> {
    date: Option<CivilDate>,
    time: Option<(u8, u8, u8)>,
    zone: Option<&'a Zoned>,
}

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

fn fallback_cycle(fallback: &[String], sunday_first: bool) -> impl Iterator<Item = String> + '_ {
    let n = fallback.len();
    (0..n).map(move |i| {
        let j = if sunday_first { (i + 6) % 7 } else { i };
        fallback.get(j).cloned().unwrap_or_default()
    })
}

static LOCALE: OnceLock<Locale> = OnceLock::new();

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

pub fn strftime(at: &Zoned, pattern: &str) -> String {
    locale().strftime_zoned(pattern, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u8, day: u8) -> CivilDate {
        CivilDate::new(y, m, day).unwrap()
    }

    fn german() -> Locale {
        let mut l = Locale::posix();
        l.date_fmt = "%d.%m.%Y".into();
        l.months[11] = "Dezember".into();
        l.days[2] = "Mittwoch".into();
        l
    }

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
        let start = d(2026, 1, 31);
        let days: Vec<u8> = (0..12).map(|n| start.add_months(n).day()).collect();
        assert_eq!(days, [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]);

        let weekly: Vec<CivilDate> = (0..4).map(|n| d(2026, 12, 16).add_days(7 * n)).collect();
        assert!(weekly.iter().all(|x| x.weekday() == Weekday::Wednesday));
        assert_eq!(weekly[3], d(2027, 1, 6));
    }

    #[test]
    fn week_starts_and_iso_weeks() {
        let w = d(2026, 12, 9);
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
        let t = d(2026, 12, 9).days() * 86_400 + 23 * 3600 + 30 * 60;
        assert_eq!(CivilDate::of_unix(t, 0), d(2026, 12, 9));
        assert_eq!(CivilDate::of_unix(t, 3600), d(2026, 12, 10));
        assert_eq!(CivilDate::of_unix(t, 14 * 3600), d(2026, 12, 10));
        assert_eq!(CivilDate::of_unix(t, -5 * 3600), d(2026, 12, 9));
        let early = d(2026, 12, 9).days() * 86_400 + 30 * 60;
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

        assert_eq!(midnight(d(2026, 6, 1)) - midnight(d(2026, 5, 31)), 86_400);
        assert_eq!(midnight(d(2026, 3, 30)) - midnight(d(2026, 3, 29)), 82_800);
        assert_eq!(
            midnight(d(2026, 10, 26)) - midnight(d(2026, 10, 25)),
            90_000
        );

        assert_eq!(at(d(2026, 7, 1), 12, 0) % 86_400, 10 * 3600);
        assert_eq!(at(d(2026, 12, 1), 12, 0) % 86_400, 11 * 3600);

        let gap = at(d(2026, 3, 29), 2, 30);
        assert_eq!(gap % 86_400, 3600 + 30 * 60);
        let jiff_compatible = jiff::civil::date(2026, 3, 29)
            .at(2, 30, 0, 0)
            .to_zoned(berlin.clone())
            .unwrap();
        assert_eq!(gap, jiff_compatible.timestamp().as_second());
        assert_eq!(jiff_compatible.hour(), 3);

        assert_eq!(at(d(2026, 10, 25), 2, 30) % 86_400, 30 * 60);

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
        let sydney = zone("Australia/Sydney");
        let before = d(2026, 10, 3).at_unix(12, 0, 0, &sydney).unwrap();
        let after = d(2026, 10, 4).at_unix(12, 0, 0, &sydney).unwrap();
        assert_eq!(after - before, 82_800);

        let kolkata = zone("Asia/Kolkata");
        assert_eq!(
            d(2026, 7, 1).at_unix(5, 30, 0, &kolkata),
            d(2026, 7, 1).at_unix(5, 30, 0, &fixed_zone(19_800))
        );

        let ny = zone("America/New_York");
        let t = d(2026, 3, 8).at_unix(2, 30, 0, &ny).unwrap();
        assert_eq!(t, d(2026, 3, 8).at_unix(3, 30, 0, &ny).unwrap());
    }

    #[test]
    fn dates_convert_to_and_from_jiff() {
        let j = jiff::civil::date(2026, 12, 9);
        assert_eq!(CivilDate::from(j), d(2026, 12, 9));
        assert_eq!(Date::from(d(2026, 12, 9)), j);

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

        assert_eq!(l.strftime("%Y", None, time), "%Y");
    }

    fn glibc_strftime(locale: &str, pattern: &str, z: &Zoned) -> Option<String> {
        let abbr = z.time_zone().to_offset_info(z.timestamp());
        rot_sys::locale::strftime_l(
            locale,
            pattern,
            &rot_sys::locale::Tm {
                year: i32::from(z.year()),
                month: i32::from(z.month()),
                day: i32::from(z.day()),
                hour: i32::from(z.hour()),
                minute: i32::from(z.minute()),
                second: i32::from(z.second()),
                weekday: i32::from(z.weekday().to_sunday_zero_offset()),
                day_of_year: i32::from(z.day_of_year()),
                zone: abbr.abbreviation(),
            },
        )
    }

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

        let later = jiff::civil::date(2027, 1, 3)
            .at(15, 4, 5, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        assert_eq!(
            c.strftime_zoned("%a %G-W%V-%u %w %I %p %l", &later),
            "Sun 2026-W53-7 0 03 PM  3"
        );

        let summer = jiff::civil::date(2026, 7, 1)
            .at(12, 0, 0, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        assert_eq!(c.strftime_zoned("%z %Z", &summer), "+0200 CEST");
    }

    #[test]
    fn strftime_table_in_german() {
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
        let c = Locale::load("C").unwrap();
        assert_eq!(c.month_name(1, false), "January");
        assert_eq!(c.weekday_name(Weekday::Monday, true), "Mon");
        assert!(c.uses_24h());
        assert!(Locale::load("xx_NOWHERE.nothing").is_none());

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
