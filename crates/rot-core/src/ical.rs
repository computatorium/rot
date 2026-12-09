use std::fmt::Write as _;

use anyhow::{Result, bail};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, Zoned};

use crate::recur;

const FOLD: usize = 75;
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    pub name: String,
    pub params: Vec<Param>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Component>,
}

impl Prop {
    pub fn new(name: &str, value: impl Into<String>) -> Prop {
        Prop {
            name: name.to_ascii_uppercase(),
            params: Vec::new(),
            value: value.into(),
        }
    }

    pub fn text(name: &str, value: &str) -> Prop {
        Prop::new(name, escape(value))
    }

    pub fn with_param(mut self, name: &str, value: &str) -> Prop {
        self.params.retain(|p| !p.name.eq_ignore_ascii_case(name));
        self.params.push(Param {
            name: name.to_ascii_uppercase(),
            values: vec![value.to_owned()],
        });
        self
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .and_then(|p| p.values.first())
            .map(String::as_str)
    }

    pub fn unescaped(&self) -> String {
        unescape(&self.value)
    }

    pub fn list(&self) -> Vec<String> {
        split_list(&self.value)
    }
}

impl Component {
    pub fn new(name: &str) -> Component {
        Component {
            name: name.to_ascii_uppercase(),
            props: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn calendar() -> Component {
        let mut c = Component::new("VCALENDAR");
        c.props.push(Prop::new("VERSION", "2.0"));
        c.props.push(Prop::new("PRODID", "-//Rot//Calendar//EN"));
        c.props.push(Prop::new("CALSCALE", "GREGORIAN"));
        c
    }

    pub fn get(&self, name: &str) -> Option<&Prop> {
        self.props
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Prop> {
        self.props
            .iter()
            .filter(move |p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.get(name).map(Prop::unescaped)
    }

    pub fn remove(&mut self, name: &str) {
        self.props.retain(|p| !p.name.eq_ignore_ascii_case(name));
    }

    pub fn set(&mut self, prop: Prop) {
        let at = self
            .props
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&prop.name));
        self.remove(&prop.name);
        match at {
            Some(i) if i <= self.props.len() => self.props.insert(i, prop),
            _ => self.props.push(prop),
        }
    }

    pub fn child(&self, name: &str) -> Option<&Component> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Component> {
        self.children
            .iter()
            .filter(move |c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn write(&self) -> String {
        let mut out = String::new();
        self.write_into(&mut out);
        out
    }

    fn write_into(&self, out: &mut String) {
        fold_into(out, &format!("BEGIN:{}", self.name));
        for p in &self.props {
            let mut line = p.name.clone();
            for param in &p.params {
                let values: Vec<String> = param.values.iter().map(|v| quote_param(v)).collect();
                let _ = write!(line, ";{}={}", param.name, values.join(","));
            }
            line.push(':');
            line.push_str(&p.value);
            fold_into(out, &line);
        }
        for c in &self.children {
            c.write_into(out);
        }
        fold_into(out, &format!("END:{}", self.name));
    }
}

fn quote_param(v: &str) -> String {
    let clean: String = v.chars().filter(|c| *c != '"' && !c.is_control()).collect();
    if clean.contains([',', ';', ':']) {
        format!("\"{clean}\"")
    } else {
        clean
    }
}

fn fold_into(out: &mut String, line: &str) {
    let mut width = 0;
    for ch in line.chars() {
        let n = ch.len_utf8();
        if width + n > FOLD {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += n;
    }
    out.push_str("\r\n");
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

pub fn split_list(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            cur.push('\\');
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ',' {
            parts.push(unescape(&cur));
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    parts.push(unescape(&cur));
    parts
}

fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(raw.to_owned()),
        }
    }
    lines.retain(|l| !l.trim().is_empty());
    lines
}

fn parse_line(line: &str) -> Result<Prop> {
    let mut quoted = false;
    let mut split = None;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let Some(colon) = split else {
        bail!("not a content line: {line:?}");
    };
    let (head, value) = (
        line.get(..colon).unwrap_or_default(),
        line.get(colon + 1..).unwrap_or_default(),
    );
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in head.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            ';' if !quoted => segments.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    segments.push(cur);
    let mut it = segments.into_iter();
    let name = it.next().unwrap_or_default().trim().to_ascii_uppercase();
    if name.is_empty() {
        bail!("content line without a name: {line:?}");
    }
    let mut params = Vec::new();
    for seg in it {
        let Some((n, v)) = seg.split_once('=') else {
            continue;
        };
        let mut values = Vec::new();
        let mut cur = String::new();
        let mut quoted = false;
        for ch in v.chars() {
            match ch {
                '"' => quoted = !quoted,
                ',' if !quoted => values.push(std::mem::take(&mut cur)),
                c => cur.push(c),
            }
        }
        values.push(cur);
        params.push(Param {
            name: n.trim().to_ascii_uppercase(),
            values,
        });
    }
    Ok(Prop {
        name,
        params,
        value: value.to_owned(),
    })
}

pub fn parse(text: &str) -> Result<Vec<Component>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut stack: Vec<Component> = Vec::new();
    let mut done = Vec::new();
    for (n, line) in unfold(text).iter().enumerate() {
        let prop = parse_line(line).map_err(|e| anyhow::anyhow!("line {}: {e}", n + 1))?;
        match prop.name.as_str() {
            "BEGIN" => {
                if stack.len() >= MAX_DEPTH {
                    bail!("line {}: components are nested too deeply", n + 1);
                }
                stack.push(Component::new(prop.value.trim()));
            }
            "END" => {
                let Some(c) = stack.pop() else {
                    bail!("line {}: END without BEGIN", n + 1);
                };
                if !c.name.eq_ignore_ascii_case(prop.value.trim()) {
                    bail!(
                        "line {}: END:{} closes {}",
                        n + 1,
                        prop.value.trim(),
                        c.name
                    );
                }
                match stack.last_mut() {
                    Some(parent) => parent.children.push(c),
                    None => done.push(c),
                }
            }
            _ => match stack.last_mut() {
                Some(c) => c.props.push(prop),
                None => bail!("line {}: property outside a component", n + 1),
            },
        }
    }
    if let Some(open) = stack.last() {
        bail!("{} is not closed", open.name);
    }
    Ok(done)
}

pub fn parse_date(s: &str) -> Option<Date> {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Date::new(
        s.get(0..4)?.parse().ok()?,
        s.get(4..6)?.parse().ok()?,
        s.get(6..8)?.parse().ok()?,
    )
    .ok()
}

pub fn parse_datetime(s: &str) -> Option<(DateTime, bool)> {
    let (body, utc) = match s.strip_suffix(['Z', 'z']) {
        Some(b) => (b, true),
        None => (s, false),
    };
    let (d, t) = body.split_once(['T', 't'])?;
    let date = parse_date(d)?;
    if t.len() != 6 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let second: i8 = t.get(4..6)?.parse().ok()?;
    let time = Time::new(
        t.get(0..2)?.parse().ok()?,
        t.get(2..4)?.parse().ok()?,
        second.min(59),
        0,
    )
    .ok()?;
    Some((date.to_datetime(time), utc))
}

pub fn format_date(d: Date) -> String {
    format!("{:04}{:02}{:02}", d.year(), d.month(), d.day())
}

pub fn format_datetime(dt: DateTime, utc: bool) -> String {
    format!(
        "{}T{:02}{:02}{:02}{}",
        format_date(dt.date()),
        dt.hour(),
        dt.minute(),
        dt.second(),
        if utc { "Z" } else { "" }
    )
}

pub fn parse_duration(s: &str) -> Option<i64> {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let rest = rest.strip_prefix(['P', 'p'])?;
    let mut total: i64 = 0;
    let mut num = String::new();
    let mut seen = false;
    for ch in rest.chars() {
        let unit = match ch.to_ascii_uppercase() {
            c if c.is_ascii_digit() => {
                num.push(c);
                continue;
            }
            'T' => continue,
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3_600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total = total.checked_add(num.parse::<i64>().ok()?.checked_mul(unit)?)?;
        num.clear();
        seen = true;
    }
    (seen && num.is_empty()).then_some(if neg { -total } else { total })
}

pub fn format_duration(secs: i64) -> String {
    let sign = if secs < 0 { "-" } else { "" };
    let s = secs.unsigned_abs();
    if s == 0 {
        return "PT0S".into();
    }
    if s.is_multiple_of(604_800) {
        return format!("{sign}P{}W", s / 604_800);
    }
    let (d, h, m, sec) = (s / 86_400, s / 3_600 % 24, s / 60 % 60, s % 60);
    let mut out = format!("{sign}P");
    if d > 0 {
        let _ = write!(out, "{d}D");
    }
    if h + m + sec > 0 {
        out.push('T');
        for (n, u) in [(h, 'H'), (m, 'M'), (sec, 'S')] {
            if n > 0 {
                let _ = write!(out, "{n}{u}");
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    Date(Date),
    Floating(DateTime),
    Utc(DateTime),
    Zoned(DateTime, String),
}

impl When {
    pub fn parse_value(value: &str, tzid: Option<&str>, date_only: bool) -> Option<When> {
        let value = value.trim();
        if date_only || value.len() == 8 {
            return parse_date(value).map(When::Date);
        }
        let (dt, utc) = parse_datetime(value)?;
        Some(match (utc, tzid) {
            (true, _) => When::Utc(dt),
            (false, Some(id)) => When::Zoned(dt, id.to_owned()),
            (false, None) => When::Floating(dt),
        })
    }

    pub fn parse(p: &Prop) -> Option<When> {
        When::parse_value(
            &p.value,
            p.param("TZID"),
            p.param("VALUE")
                .is_some_and(|v| v.eq_ignore_ascii_case("DATE")),
        )
    }

    pub fn parse_all(p: &Prop) -> Vec<When> {
        p.value
            .split(',')
            .filter_map(|v| {
                When::parse_value(
                    v,
                    p.param("TZID"),
                    p.param("VALUE")
                        .is_some_and(|v| v.eq_ignore_ascii_case("DATE")),
                )
            })
            .collect()
    }

    pub fn civil(&self) -> DateTime {
        match self {
            When::Date(d) => d.to_datetime(Time::midnight()),
            When::Floating(dt) | When::Utc(dt) | When::Zoned(dt, _) => *dt,
        }
    }

    pub fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }

    pub fn tzid(&self) -> Option<&str> {
        match self {
            When::Zoned(_, id) => Some(id),
            _ => None,
        }
    }

    pub fn same_kind(&self, civil: DateTime) -> When {
        match self {
            When::Date(_) => When::Date(civil.date()),
            When::Floating(_) => When::Floating(civil),
            When::Utc(_) => When::Utc(civil),
            When::Zoned(_, id) => When::Zoned(civil, id.clone()),
        }
    }

    pub fn zone(&self, cal: Option<&Component>, floating: &TimeZone) -> TimeZone {
        match self {
            When::Utc(_) => TimeZone::UTC,
            When::Zoned(_, id) => resolve_zone(id, cal).unwrap_or_else(|| floating.clone()),
            _ => floating.clone(),
        }
    }

    pub fn zoned(&self, cal: Option<&Component>, floating: &TimeZone) -> Option<Zoned> {
        self.civil().to_zoned(self.zone(cal, floating)).ok()
    }

    pub fn prop(&self, name: &str) -> Prop {
        match self {
            When::Date(d) => Prop::new(name, format_date(*d)).with_param("VALUE", "DATE"),
            When::Floating(dt) => Prop::new(name, format_datetime(*dt, false)),
            When::Utc(dt) => Prop::new(name, format_datetime(*dt, true)),
            When::Zoned(dt, id) => {
                Prop::new(name, format_datetime(*dt, false)).with_param("TZID", id)
            }
        }
    }
}

pub fn parse_offset(s: &str) -> Option<Offset> {
    let (sign, rest) = match s.trim().split_at_checked(1)? {
        ("+", r) => (1, r),
        ("-", r) => (-1, r),
        _ => return None,
    };
    if !(rest.len() == 4 || rest.len() == 6) || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i32 = rest.get(0..2)?.parse().ok()?;
    let m: i32 = rest.get(2..4)?.parse().ok()?;
    let sec: i32 = rest.get(4..6).map_or(Some(0), |v| v.parse().ok())?;
    Offset::from_seconds(sign * (h * 3600 + m * 60 + sec)).ok()
}

pub fn format_offset(o: Offset) -> String {
    let s = o.seconds();
    let a = s.abs();
    format!(
        "{}{:02}{:02}",
        if s < 0 { '-' } else { '+' },
        a / 3600,
        a / 60 % 60
    )
}

pub fn resolve_zone(tzid: &str, cal: Option<&Component>) -> Option<TimeZone> {
    let id = tzid.trim().trim_matches('"');
    if let Ok(tz) = TimeZone::get(id) {
        return Some(tz);
    }
    let parts: Vec<&str> = id.split('/').filter(|p| !p.is_empty()).collect();
    for take in [2, 1] {
        if parts.len() > take
            && let Some(tail) = parts.get(parts.len() - take..)
            && let Ok(tz) = TimeZone::get(&tail.join("/"))
        {
            return Some(tz);
        }
    }
    if let Some(iana) = alias_of(id)
        && let Ok(tz) = TimeZone::get(iana)
    {
        return Some(tz);
    }
    let vtz = cal?.children_named("VTIMEZONE").find(|c| {
        c.text("TZID")
            .is_some_and(|t| t.trim().trim_matches('"') == id)
    })?;
    if let Some(loc) = vtz.text("X-LIC-LOCATION")
        && let Ok(tz) = TimeZone::get(loc.trim())
    {
        return Some(tz);
    }
    zone_from_rules(vtz)
}

const ALIASES: &[(&str, &str)] = &[
    ("UTC", "UTC"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Romance Standard Time", "Europe/Paris"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("India Standard Time", "Asia/Kolkata"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Mountain Standard Time", "America/Denver"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("Central Standard Time", "America/Chicago"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Eastern Standard Time", "America/New_York"),
    ("US Eastern Standard Time", "America/Indianapolis"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("Eastern", "America/New_York"),
    ("Central", "America/Chicago"),
    ("Mountain", "America/Denver"),
    ("Pacific", "America/Los_Angeles"),
    ("US/Eastern", "America/New_York"),
    ("US/Central", "America/Chicago"),
    ("US/Mountain", "America/Denver"),
    ("US/Pacific", "America/Los_Angeles"),
];

fn alias_of(id: &str) -> Option<&'static str> {
    ALIASES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(id))
        .map(|(_, iana)| *iana)
}

struct Transition {
    offset: Offset,
    month: i8,
    week: i8,
    day: u8,
    time: Time,
    start: DateTime,
}

fn transition_of(c: &Component) -> Option<Transition> {
    let start = c.get("DTSTART").and_then(When::parse)?.civil();
    let offset = c.get("TZOFFSETTO").and_then(|p| parse_offset(&p.value))?;
    let rule = c
        .get("RRULE")
        .and_then(|p| recur::Rule::parse(&p.value).ok())?;
    if rule.freq != recur::Freq::Yearly || rule.interval != 1 {
        return None;
    }
    let (Some(&month), [by_day]) = (rule.by_month.first(), rule.by_day.as_slice()) else {
        return None;
    };
    let week = match by_day.nth {
        n @ 1..=4 => n,
        -1 => 5,
        _ => return None,
    };
    let day = u8::try_from(by_day.day.to_sunday_zero_offset()).ok()?;
    Some(Transition {
        offset,
        month: i8::try_from(month).ok()?,
        week,
        day,
        time: start.time(),
        start,
    })
}

fn posix_offset(o: Offset) -> String {
    let s = -o.seconds();
    let a = s.abs();
    format!(
        "{}{}:{:02}:{:02}",
        if s < 0 { "-" } else { "" },
        a / 3600,
        a / 60 % 60,
        a % 60
    )
}

fn posix_name(o: Offset) -> String {
    format!("<{}>", format_offset(o))
}

fn posix_rule(t: &Transition) -> String {
    format!(
        "M{}.{}.{}/{}:{:02}:{:02}",
        t.month,
        t.week,
        t.day,
        t.time.hour(),
        t.time.minute(),
        t.time.second()
    )
}

fn zone_from_rules(vtz: &Component) -> Option<TimeZone> {
    let latest = |name: &str| {
        vtz.children_named(name)
            .filter_map(transition_of)
            .max_by_key(|t| t.start)
    };
    if let (Some(std), Some(dst)) = (latest("STANDARD"), latest("DAYLIGHT")) {
        let posix = format!(
            "{}{}{}{},{},{}",
            posix_name(std.offset),
            posix_offset(std.offset),
            posix_name(dst.offset),
            posix_offset(dst.offset),
            posix_rule(&dst),
            posix_rule(&std)
        );
        if let Ok(tz) = TimeZone::posix(&posix) {
            return Some(tz);
        }
    }
    let fixed = vtz
        .children
        .iter()
        .filter(|c| c.name == "STANDARD" || c.name == "DAYLIGHT")
        .filter_map(|c| {
            let start = c.get("DTSTART").and_then(When::parse)?.civil();
            let off = c.get("TZOFFSETTO").and_then(|p| parse_offset(&p.value))?;
            Some((c.name == "STANDARD", start, off))
        })
        .max_by_key(|(std, start, _)| (*std, *start))?;
    Some(TimeZone::fixed(fixed.2))
}

pub fn vtimezone(tzid: &str, tz: &TimeZone, year: i16) -> Option<Component> {
    let mut vtz = Component::new("VTIMEZONE");
    vtz.props.push(Prop::new("TZID", tzid));
    let begin = Date::new(year, 1, 1)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .ok()?
        .timestamp();
    let end = Date::new(year.checked_add(1)?, 1, 1)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .ok()?
        .timestamp();
    let transitions: Vec<_> = tz
        .following(begin)
        .take_while(|t| t.timestamp() < end)
        .collect();
    if transitions.is_empty() {
        let off = tz.to_offset(begin);
        let mut std = Component::new("STANDARD");
        std.props.push(Prop::new("DTSTART", "19700101T000000"));
        std.props
            .push(Prop::new("TZOFFSETFROM", format_offset(off)));
        std.props.push(Prop::new("TZOFFSETTO", format_offset(off)));
        vtz.children.push(std);
        return Some(vtz);
    }
    for t in transitions {
        let before_ts = Timestamp::from_second(t.timestamp().as_second() - 1).ok()?;
        let before = tz.to_offset(before_ts);
        let local = before.to_datetime(t.timestamp());
        let d = local.date();
        let nth = if d.day() + 7 > d.days_in_month() {
            -1
        } else {
            (d.day() - 1) / 7 + 1
        };
        let mut c = Component::new(if t.dst().is_dst() {
            "DAYLIGHT"
        } else {
            "STANDARD"
        });
        c.props
            .push(Prop::new("DTSTART", format_datetime(local, false)));
        c.props
            .push(Prop::new("TZOFFSETFROM", format_offset(before)));
        c.props
            .push(Prop::new("TZOFFSETTO", format_offset(t.offset())));
        c.props.push(Prop::new(
            "RRULE",
            format!(
                "FREQ=YEARLY;BYMONTH={};BYDAY={}{}",
                d.month(),
                nth,
                recur::weekday_code(d.weekday())
            ),
        ));
        c.props.push(Prop::new("TZNAME", t.abbreviation()));
        vtz.children.push(c);
    }
    Some(vtz)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    Relative { secs: i64, from_end: bool },
    Absolute(Timestamp),
}

impl Trigger {
    pub fn parse(p: &Prop) -> Option<Trigger> {
        if p.param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"))
        {
            let (dt, _) = parse_datetime(p.value.trim())?;
            return Some(Trigger::Absolute(
                dt.to_zoned(TimeZone::UTC).ok()?.timestamp(),
            ));
        }
        Some(Trigger::Relative {
            secs: parse_duration(p.value.trim())?,
            from_end: p
                .param("RELATED")
                .is_some_and(|v| v.eq_ignore_ascii_case("END")),
        })
    }

    pub fn prop(&self) -> Prop {
        match self {
            Trigger::Relative { secs, from_end } => {
                let p = Prop::new("TRIGGER", format_duration(*secs));
                if *from_end {
                    p.with_param("RELATED", "END")
                } else {
                    p
                }
            }
            Trigger::Absolute(ts) => Prop::new(
                "TRIGGER",
                format_datetime(ts.to_zoned(TimeZone::UTC).datetime(), true),
            )
            .with_param("VALUE", "DATE-TIME"),
        }
    }
}
