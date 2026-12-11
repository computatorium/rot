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

pub fn unix_to_local(unix_secs: i64) -> (CivilDate, u8, u8, u8) {
    let t = Zoned::new(
        jiff::Timestamp::from_second(unix_secs).unwrap_or_default(),
        system_zone(),
    );
    (
        CivilDate::from(t.date()),
        t.hour().unsigned_abs(),
        t.minute().unsigned_abs(),
        t.second().unsigned_abs(),
    )
}

pub fn local_to_unix_at(date: CivilDate, h: u8, m: u8, s: u8) -> Option<i64> {
    date.at_unix(h, m, s, &system_zone())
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

    Medium,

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
            DateStyle::Medium => {
                let month = self.month_name(d.month(), true);
                match self.order() {
                    Order::Mdy => format!("{month} {}, {}", d.day(), d.year()),
                    Order::Dmy => format!("{} {month} {}", d.day(), d.year()),
                    Order::Ymd => format!("{} {month} {}", d.year(), d.day()),
                }
            }
            DateStyle::Long => match self.order() {
                Order::Mdy => format!("{wd}, {month} {}, {}", d.day(), d.year()),
                Order::Dmy => format!("{wd}, {} {month} {}", d.day(), d.year()),
                Order::Ymd => format!("{} {month} {}, {wd}", d.year(), d.day()),
            },
        }
    }

    fn month_named(&self, word: &str) -> Option<u8> {
        let word = word.to_lowercase();
        (1..=12u8).find(|m| {
            [true, false]
                .iter()
                .any(|short| self.month_name(*m, *short).to_lowercase() == word)
        })
    }

    fn parse_named(&self, s: &str) -> Option<CivilDate> {
        let words: Vec<&str> = s
            .split(|c: char| !c.is_alphanumeric())
            .filter(|g| !g.is_empty())
            .collect();
        let month = words.iter().find_map(|w| {
            w.chars()
                .all(char::is_alphabetic)
                .then(|| self.month_named(w))?
        })?;
        let nums: Vec<&str> = words
            .iter()
            .copied()
            .filter(|w| w.chars().all(|c| c.is_ascii_digit()))
            .collect();
        let [a, b] = nums[..] else {
            return None;
        };
        let (ys, ds) = if a.len() >= 3 || (b.len() < 3 && self.order() == Order::Ymd) {
            (a, b)
        } else {
            (b, a)
        };
        let year = ys.parse::<i32>().ok()?;
        let year = if ys.len() <= 2 { 2000 + year } else { year };
        CivilDate::new(year, month, ds.parse::<u8>().ok()?)
    }

    pub fn parse_date(&self, s: &str) -> Option<CivilDate> {
        if let Some(d) = self.parse_named(s) {
            return Some(d);
        }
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

pub fn unix_millis() -> u64 {
    u64::try_from(jiff::Timestamp::now().as_millisecond()).unwrap_or(0)
}

pub fn utc_stamp() -> String {
    strftime(
        &jiff::Timestamp::now().to_zoned(TimeZone::UTC),
        "%Y%m%dT%H%M%S",
    )
}

pub fn timezones() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<String> = jiff::tz::db()
            .available()
            .map(|n| n.as_str().to_string())
            .filter(|n| n.contains('/') || n == "UTC")
            .collect();
        names.sort();
        names
    })
}
