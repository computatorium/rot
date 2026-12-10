use std::fmt;

use anyhow::{Result, bail};
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

use crate::ical;

const MAX_PERIODS: i64 = 100_000;
const MAX_WORK: usize = 20_000_000;
const MAX_PER_PERIOD: usize = 10_000;
const MAX_LIST: usize = 366;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    fn name(self) -> &'static str {
        match self {
            Freq::Secondly => "SECONDLY",
            Freq::Minutely => "MINUTELY",
            Freq::Hourly => "HOURLY",
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    }

    fn parse(s: &str) -> Option<Freq> {
        Some(match s {
            "SECONDLY" => Freq::Secondly,
            "MINUTELY" => Freq::Minutely,
            "HOURLY" => Freq::Hourly,
            "DAILY" => Freq::Daily,
            "WEEKLY" => Freq::Weekly,
            "MONTHLY" => Freq::Monthly,
            "YEARLY" => Freq::Yearly,
            _ => return None,
        })
    }

    fn unit_secs(self) -> i64 {
        match self {
            Freq::Hourly => 3600,
            Freq::Minutely => 60,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Date(Date),
    Local(DateTime),
    Utc(Timestamp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayRule {
    pub nth: i8,
    pub day: Weekday,
}

const DAY_CODES: [(&str, Weekday); 7] = [
    ("MO", Weekday::Monday),
    ("TU", Weekday::Tuesday),
    ("WE", Weekday::Wednesday),
    ("TH", Weekday::Thursday),
    ("FR", Weekday::Friday),
    ("SA", Weekday::Saturday),
    ("SU", Weekday::Sunday),
];

pub fn weekday_code(w: Weekday) -> &'static str {
    DAY_CODES
        .iter()
        .find(|(_, d)| *d == w)
        .map_or("MO", |(c, _)| *c)
}

pub fn weekday_of_code(s: &str) -> Option<Weekday> {
    DAY_CODES.iter().find(|(c, _)| *c == s).map(|(_, d)| *d)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Until>,
    pub by_second: Vec<u8>,
    pub by_minute: Vec<u8>,
    pub by_hour: Vec<u8>,
    pub by_day: Vec<DayRule>,
    pub by_month_day: Vec<i8>,
    pub by_year_day: Vec<i16>,
    pub by_week_no: Vec<i8>,
    pub by_month: Vec<u8>,
    pub by_set_pos: Vec<i16>,
    pub wkst: Weekday,
}

impl Rule {
    pub fn new(freq: Freq) -> Rule {
        Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
            by_second: Vec::new(),
            by_minute: Vec::new(),
            by_hour: Vec::new(),
            by_day: Vec::new(),
            by_month_day: Vec::new(),
            by_year_day: Vec::new(),
            by_week_no: Vec::new(),
            by_month: Vec::new(),
            by_set_pos: Vec::new(),
            wkst: Weekday::Monday,
        }
    }

    pub fn weekly(days: impl IntoIterator<Item = Weekday>) -> Rule {
        let mut r = Rule::new(Freq::Weekly);
        r.by_day = days
            .into_iter()
            .map(|day| DayRule { nth: 0, day })
            .collect();
        r
    }

    pub fn parse(text: &str) -> Result<Rule> {
        let mut rule = Rule::new(Freq::Daily);
        let mut freq = None;
        for part in text.split(';').filter(|p| !p.trim().is_empty()) {
            let Some((name, value)) = part.split_once('=') else {
                bail!("RRULE part {part:?} has no value");
            };
            let name = name.trim().to_ascii_uppercase();
            let value = value.trim();
            match name.as_str() {
                "FREQ" => {
                    freq = Some(
                        Freq::parse(&value.to_ascii_uppercase())
                            .ok_or_else(|| anyhow::anyhow!("unknown FREQ {value:?}"))?,
                    )
                }
                "INTERVAL" => rule.interval = value.parse::<u32>()?.max(1),
                "COUNT" => rule.count = Some(value.parse()?),
                "UNTIL" => rule.until = Some(parse_until(value)?),
                "BYSECOND" => rule.by_second = list(value, 0, 60)?,
                "BYMINUTE" => rule.by_minute = list(value, 0, 59)?,
                "BYHOUR" => rule.by_hour = list(value, 0, 23)?,
                "BYDAY" => rule.by_day = day_list(value)?,
                "BYMONTHDAY" => rule.by_month_day = signed_list(value, 31)?,
                "BYYEARDAY" => rule.by_year_day = signed_list(value, 366)?,
                "BYWEEKNO" => rule.by_week_no = signed_list(value, 53)?,
                "BYMONTH" => rule.by_month = list(value, 1, 12)?,
                "BYSETPOS" => rule.by_set_pos = signed_list(value, 366)?,
                "WKST" => {
                    rule.wkst = weekday_of_code(&value.to_ascii_uppercase())
                        .ok_or_else(|| anyhow::anyhow!("unknown WKST {value:?}"))?
                }
                _ => bail!("unknown RRULE part {name}"),
            }
        }
        rule.freq = freq.ok_or_else(|| anyhow::anyhow!("RRULE has no FREQ"))?;
        Ok(rule)
    }
}

fn list(value: &str, lo: u8, hi: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for v in value.split(',') {
        if out.len() >= MAX_LIST {
            bail!("too many values");
        }
        let n: u8 = v.trim().parse()?;
        if n < lo || n > hi {
            bail!("{n} is outside {lo}..={hi}");
        }
        out.push(n);
    }
    Ok(out)
}

fn signed_list<T: TryFrom<i32>>(value: &str, max: i32) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for v in value.split(',') {
        if out.len() >= MAX_LIST {
            bail!("too many values");
        }
        let n: i32 = v.trim().parse()?;
        if n == 0 || n.unsigned_abs() > max.unsigned_abs() {
            bail!("{n} is outside the allowed range");
        }
        out.push(T::try_from(n).map_err(|_| anyhow::anyhow!("{n} is out of range"))?);
    }
    Ok(out)
}

fn day_list(value: &str) -> Result<Vec<DayRule>> {
    let mut out = Vec::new();
    for v in value.split(',') {
        let v = v.trim().to_ascii_uppercase();
        if v.len() < 2 || !v.is_char_boundary(v.len() - 2) {
            bail!("bad BYDAY {v:?}");
        }
        let (n, code) = v.split_at(v.len() - 2);
        let day = weekday_of_code(code).ok_or_else(|| anyhow::anyhow!("bad BYDAY {v:?}"))?;
        let nth: i8 = if n.is_empty() { 0 } else { n.parse()? };
        if nth.unsigned_abs() > 53 {
            bail!("bad BYDAY {v:?}");
        }
        out.push(DayRule { nth, day });
    }
    Ok(out)
}

fn parse_until(value: &str) -> Result<Until> {
    if let Some(d) = ical::parse_date(value) {
        return Ok(Until::Date(d));
    }
    match ical::parse_datetime(value) {
        Some((dt, true)) => Ok(Until::Utc(dt.to_zoned(TimeZone::UTC)?.timestamp())),
        Some((dt, false)) => Ok(Until::Local(dt)),
        None => bail!("bad UNTIL {value:?}"),
    }
}

fn join<T: fmt::Display>(v: &[T]) -> String {
    v.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

impl fmt::Display for DayRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.nth != 0 {
            write!(f, "{}", self.nth)?;
        }
        f.write_str(weekday_code(self.day))
    }
}

impl fmt::Display for Until {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Until::Date(d) => f.write_str(&ical::format_date(*d)),
            Until::Local(dt) => f.write_str(&ical::format_datetime(*dt, false)),
            Until::Utc(ts) => f.write_str(&ical::format_datetime(
                ts.to_zoned(TimeZone::UTC).datetime(),
                true,
            )),
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FREQ={}", self.freq.name())?;
        if self.interval > 1 {
            write!(f, ";INTERVAL={}", self.interval)?;
        }
        if let Some(c) = self.count {
            write!(f, ";COUNT={c}")?;
        }
        if let Some(u) = &self.until {
            write!(f, ";UNTIL={u}")?;
        }
        for (name, v) in [
            ("BYSECOND", join(&self.by_second)),
            ("BYMINUTE", join(&self.by_minute)),
            ("BYHOUR", join(&self.by_hour)),
            ("BYDAY", join(&self.by_day)),
            ("BYMONTHDAY", join(&self.by_month_day)),
            ("BYYEARDAY", join(&self.by_year_day)),
            ("BYWEEKNO", join(&self.by_week_no)),
            ("BYMONTH", join(&self.by_month)),
            ("BYSETPOS", join(&self.by_set_pos)),
        ] {
            if !v.is_empty() {
                write!(f, ";{name}={v}")?;
            }
        }
        if self.wkst != Weekday::Monday {
            write!(f, ";WKST={}", weekday_code(self.wkst))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Ignore,
    Month,
    Year,
}

fn add_days(d: Date, n: i64) -> Option<Date> {
    d.checked_add(Span::new().days(n)).ok()
}

fn days_between(a: Date, b: Date) -> i64 {
    i64::from(b.since(a).map_or(0, |s| s.get_days()))
}

fn week_start(d: Date, wkst: Weekday) -> Option<Date> {
    add_days(d, -i64::from(d.weekday().since(wkst)))
}

fn week_one(year: i16, wkst: Weekday) -> Option<Date> {
    week_start(Date::new(year, 1, 4).ok()?, wkst)
}

fn week_of(d: Date, wkst: Weekday) -> Option<(i64, i64)> {
    let mut y = d.year();
    if d >= week_one(y.checked_add(1)?, wkst)? {
        y = y.checked_add(1)?;
    } else if d < week_one(y, wkst)? {
        y = y.checked_sub(1)?;
    }
    let w1 = week_one(y, wkst)?;
    let total = days_between(w1, week_one(y.checked_add(1)?, wkst)?) / 7;
    Some((days_between(w1, d) / 7 + 1, total))
}

fn signed_matches<T: Copy + Into<i64>>(list: &[T], value: i64, total: i64) -> bool {
    list.iter().any(|&n| {
        let n: i64 = n.into();
        n == value || (n < 0 && total + n + 1 == value)
    })
}

fn date_matches(rule: &Rule, d: Date, scope: Scope) -> bool {
    let day = i64::from(d.day());
    let in_month = i64::from(d.days_in_month());
    let in_year = i64::from(d.days_in_year());
    let yday = i64::from(d.day_of_year());
    if !rule.by_month.is_empty()
        && !rule
            .by_month
            .iter()
            .any(|&m| i8::try_from(m) == Ok(d.month()))
    {
        return false;
    }
    if !rule.by_month_day.is_empty() && !signed_matches(&rule.by_month_day, day, in_month) {
        return false;
    }
    if !rule.by_year_day.is_empty() && !signed_matches(&rule.by_year_day, yday, in_year) {
        return false;
    }
    if !rule.by_week_no.is_empty() {
        let Some((week, total)) = week_of(d, rule.wkst) else {
            return false;
        };
        if !signed_matches(&rule.by_week_no, week, total) {
            return false;
        }
    }
    if !rule.by_day.is_empty() {
        let (pos, total) = match scope {
            Scope::Ignore => (0, 0),
            Scope::Month => (day, in_month),
            Scope::Year => (yday, in_year),
        };
        let nth = (pos - 1) / 7 + 1;
        let from_end = (total - pos) / 7 + 1;
        let ok = rule.by_day.iter().any(|r| {
            r.day == d.weekday()
                && (r.nth == 0
                    || scope == Scope::Ignore
                    || i64::from(r.nth) == nth
                    || i64::from(r.nth) == -from_end)
        });
        if !ok {
            return false;
        }
    }
    true
}

fn secs(dt: DateTime) -> i64 {
    dt.to_zoned(TimeZone::UTC)
        .map_or(0, |z| z.timestamp().as_second())
}

fn from_secs(s: i64) -> Option<DateTime> {
    Timestamp::from_second(s)
        .ok()
        .map(|t| t.to_zoned(TimeZone::UTC).datetime())
}

fn effective(rule: &Rule, start: DateTime) -> (Rule, Scope) {
    let mut r = rule.clone();
    let mut scope = Scope::Ignore;
    match rule.freq {
        Freq::Yearly => {
            if r.by_month_day.is_empty()
                && r.by_day.is_empty()
                && r.by_year_day.is_empty()
                && r.by_week_no.is_empty()
            {
                r.by_month_day = vec![start.day()];
                if r.by_month.is_empty() {
                    r.by_month = vec![start.month().unsigned_abs()];
                }
            } else if r.by_day.is_empty() && r.by_month_day.is_empty() && r.by_year_day.is_empty() {
                r.by_day = vec![DayRule {
                    nth: 0,
                    day: start.weekday(),
                }];
            }
            scope = if rule.by_month.is_empty() {
                Scope::Year
            } else {
                Scope::Month
            };
        }
        Freq::Monthly => {
            if r.by_month_day.is_empty() && r.by_day.is_empty() && r.by_year_day.is_empty() {
                r.by_month_day = vec![start.day()];
            }
            scope = Scope::Month;
        }
        Freq::Weekly if r.by_day.is_empty() => {
            r.by_day = vec![DayRule {
                nth: 0,
                day: start.weekday(),
            }];
        }
        _ => {}
    }
    (r, scope)
}

fn month_step(start: Date, months: i64) -> Option<(i16, i8)> {
    let idx = i64::from(start.year()) * 12 + i64::from(start.month()) - 1 + months;
    let year = i16::try_from(idx.div_euclid(12)).ok()?;
    let month = i8::try_from(idx.rem_euclid(12) + 1).ok()?;
    Some((year, month))
}

fn run(first: Date, n: i64) -> Vec<Date> {
    (0..n).filter_map(|i| add_days(first, i)).collect()
}

fn period_pool(rule: &Rule, start: Date, k: i64) -> Option<Vec<Date>> {
    let step = i64::from(rule.interval).checked_mul(k)?;
    Some(match rule.freq {
        Freq::Yearly => {
            let year = i16::try_from(i64::from(start.year()) + step).ok()?;
            let (first, last) = if rule.by_week_no.is_empty() {
                (Date::new(year, 1, 1).ok()?, Date::new(year, 12, 31).ok()?)
            } else {
                (
                    week_one(year, rule.wkst)?,
                    add_days(week_one(year.checked_add(1)?, rule.wkst)?, -1)?,
                )
            };
            run(first, days_between(first, last) + 1)
        }
        Freq::Monthly => {
            let (year, month) = month_step(start, step)?;
            let first = Date::new(year, month, 1).ok()?;
            run(first, i64::from(first.days_in_month()))
        }
        Freq::Weekly => run(add_days(week_start(start, rule.wkst)?, step * 7)?, 7),
        _ => vec![add_days(start, step)?],
    })
}

fn period_start(rule: &Rule, start: DateTime, k: i64) -> Option<DateTime> {
    if matches!(rule.freq, Freq::Hourly | Freq::Minutely | Freq::Secondly) {
        let off = k
            .checked_mul(i64::from(rule.interval))?
            .checked_mul(rule.freq.unit_secs())?;
        return from_secs(secs(start).checked_add(off)?);
    }
    let first = period_pool(rule, start.date(), k)?.first().copied()?;
    Some(first.to_datetime(Time::midnight()))
}

fn day_times(rule: &Rule, start: DateTime) -> Vec<Time> {
    let pick = |v: &[u8], default: i8| -> Vec<i8> {
        let mut out: Vec<i8> = if v.is_empty() {
            vec![default]
        } else {
            v.iter().filter_map(|&n| i8::try_from(n).ok()).collect()
        };
        out.sort_unstable();
        out.dedup();
        out
    };
    let mut out = Vec::new();
    for h in pick(&rule.by_hour, start.hour()) {
        for m in pick(&rule.by_minute, start.minute()) {
            for s in pick(&rule.by_second, start.second()) {
                if out.len() >= MAX_PER_PERIOD {
                    return out;
                }
                if let Ok(t) = Time::new(h, m, s, 0) {
                    out.push(t);
                }
            }
        }
    }
    out
}

fn sub_daily(
    rule: &Rule,
    scope: Scope,
    start: DateTime,
    k: i64,
    work: &mut usize,
) -> Vec<DateTime> {
    let Some(base) = period_start(rule, start, k) else {
        return Vec::new();
    };
    let pick = |v: &[u8], default: i8| -> Vec<i8> {
        if v.is_empty() {
            vec![default]
        } else {
            v.iter().filter_map(|&n| i8::try_from(n).ok()).collect()
        }
    };
    let minutes = if rule.freq == Freq::Hourly {
        pick(&rule.by_minute, base.minute())
    } else {
        vec![base.minute()]
    };
    let seconds = if rule.freq == Freq::Secondly {
        vec![base.second()]
    } else {
        pick(&rule.by_second, base.second())
    };
    *work = work.saturating_add(minutes.len().saturating_mul(seconds.len()));
    let mut out = Vec::new();
    for &m in &minutes {
        for &s in &seconds {
            if out.len() >= MAX_PER_PERIOD {
                return out;
            }
            let Ok(t) = Time::new(base.hour(), m, s, 0) else {
                continue;
            };
            let dt = base.date().to_datetime(t);
            let hour_ok = rule.by_hour.is_empty()
                || rule
                    .by_hour
                    .iter()
                    .any(|&h| i8::try_from(h) == Ok(dt.hour()));
            let minute_ok = rule.freq == Freq::Hourly
                || rule.by_minute.is_empty()
                || rule
                    .by_minute
                    .iter()
                    .any(|&v| i8::try_from(v) == Ok(dt.minute()));
            if hour_ok && minute_ok && date_matches(rule, dt.date(), scope) {
                out.push(dt);
            }
        }
    }
    out
}

fn set_pos(rule: &Rule, v: Vec<DateTime>) -> Vec<DateTime> {
    if rule.by_set_pos.is_empty() {
        return v;
    }
    let n = i64::try_from(v.len()).unwrap_or(0);
    let mut picked: Vec<DateTime> = rule
        .by_set_pos
        .iter()
        .filter_map(|&p| {
            let p = i64::from(p);
            let i = if p > 0 { p - 1 } else { n + p };
            usize::try_from(i).ok().and_then(|i| v.get(i).copied())
        })
        .collect();
    picked.sort_unstable();
    picked.dedup();
    picked
}

fn first_period(rule: &Rule, start: DateTime, from: DateTime) -> i64 {
    let (a, b) = (start.date(), from.date());
    let units = match rule.freq {
        Freq::Yearly => i64::from(b.year()) - i64::from(a.year()),
        Freq::Monthly => {
            (i64::from(b.year()) - i64::from(a.year())) * 12 + i64::from(b.month())
                - i64::from(a.month())
        }
        Freq::Weekly => {
            let w = |d: Date| week_start(d, rule.wkst).unwrap_or(d);
            days_between(w(a), w(b)) / 7
        }
        Freq::Daily => days_between(a, b),
        f => (secs(from) - secs(start)) / f.unit_secs(),
    };
    (units / i64::from(rule.interval) - 1).max(0)
}

fn past_until(rule: &Rule, c: DateTime, tz: &TimeZone) -> bool {
    match rule.until {
        None => false,
        Some(Until::Date(d)) => c.date() > d,
        Some(Until::Local(u)) => c > u,
        Some(Until::Utc(u)) => c.to_zoned(tz.clone()).is_ok_and(|z| z.timestamp() > u),
    }
}

fn instances(
    rule: &Rule,
    start: DateTime,
    tz: &TimeZone,
    from: DateTime,
    to: DateTime,
    cap: usize,
) -> Vec<DateTime> {
    let (eff, scope) = effective(rule, start);
    let times = day_times(&eff, start);
    let sub = matches!(eff.freq, Freq::Hourly | Freq::Minutely | Freq::Secondly);
    let mut k = if eff.count.is_none() && from > start {
        first_period(&eff, start, from)
    } else {
        0
    };
    let mut out = Vec::new();
    let mut seen: u32 = 0;
    let mut work: usize = 0;
    for _ in 0..MAX_PERIODS {
        if work > MAX_WORK {
            break;
        }
        let Some(ps) = period_start(&eff, start, k) else {
            break;
        };
        let bound = if eff.freq == Freq::Yearly {
            ps.date()
                .checked_sub(Span::new().days(7))
                .map_or(ps, |d| d.to_datetime(Time::midnight()))
        } else {
            ps
        };
        if bound >= to {
            break;
        }
        let mut cands: Vec<DateTime> = if sub {
            sub_daily(&eff, scope, start, k, &mut work)
        } else {
            let pool = period_pool(&eff, start.date(), k).unwrap_or_default();
            work = work.saturating_add(pool.len());
            pool.into_iter()
                .filter(|d| date_matches(&eff, *d, scope))
                .flat_map(|d| times.iter().map(move |t| d.to_datetime(*t)))
                .take(MAX_PER_PERIOD)
                .collect()
        };
        work = work.saturating_add(cands.len() + 1);
        cands.sort_unstable();
        for c in set_pos(&eff, cands) {
            if c < start {
                continue;
            }
            if past_until(&eff, c, tz) {
                return out;
            }
            seen = seen.saturating_add(1);
            if eff.count.is_some_and(|n| seen > n) || c >= to {
                return out;
            }
            if c >= from {
                out.push(c);
                if out.len() >= cap {
                    return out;
                }
            }
        }
        k += 1;
    }
    out
}

#[derive(Clone, Debug)]
pub struct Set<'a> {
    pub start: DateTime,
    pub rules: &'a [Rule],
    pub rdates: &'a [DateTime],
    pub exdates: &'a [DateTime],
}

pub fn expand(
    set: &Set<'_>,
    tz: &TimeZone,
    from: DateTime,
    to: DateTime,
    limit: usize,
) -> Vec<DateTime> {
    let cap = limit.saturating_add(set.exdates.len());
    let mut all: Vec<DateTime> = Vec::new();
    if set.rules.is_empty() && set.start >= from && set.start < to {
        all.push(set.start);
    }
    for rule in set.rules {
        all.extend(instances(rule, set.start, tz, from, to, cap));
    }
    all.extend(set.rdates.iter().copied().filter(|d| *d >= from && *d < to));
    all.sort_unstable();
    all.dedup();
    all.retain(|d| !set.exdates.contains(d));
    all.truncate(limit);
    all
}
