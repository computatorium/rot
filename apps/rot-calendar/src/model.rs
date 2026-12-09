use std::path::PathBuf;

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};
use rot_core::ical::{self, Component, Prop, Trigger, When};
use rot_core::recur::{self, DayRule, Freq, Rule, Set, Until};

pub const DAY: i64 = 86_400;

pub const REMINDERS: [(i64, &str); 10] = [
    (0, "At the start"),
    (300, "5 minutes before"),
    (600, "10 minutes before"),
    (900, "15 minutes before"),
    (1_800, "30 minutes before"),
    (3_600, "1 hour before"),
    (7_200, "2 hours before"),
    (DAY, "1 day before"),
    (2 * DAY, "2 days before"),
    (7 * DAY, "1 week before"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Confirmed,
    Tentative,
    Cancelled,
}

impl Status {
    pub const ALL: [Status; 3] = [Status::Confirmed, Status::Tentative, Status::Cancelled];

    pub fn label(self) -> &'static str {
        match self {
            Status::Confirmed => "Confirmed",
            Status::Tentative => "Tentative",
            Status::Cancelled => "Cancelled",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Status::Confirmed => "CONFIRMED",
            Status::Tentative => "TENTATIVE",
            Status::Cancelled => "CANCELLED",
        }
    }

    fn parse(s: &str) -> Status {
        match s.to_ascii_uppercase().as_str() {
            "TENTATIVE" => Status::Tentative,
            "CANCELLED" => Status::Cancelled,
            _ => Status::Confirmed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Never,
    Daily,
    Weekdays,
    Weekly,
    MonthlyDay,
    MonthlyNth,
    Yearly,
    Custom,
}

impl Choice {
    pub const ALL: [Choice; 8] = [
        Choice::Never,
        Choice::Daily,
        Choice::Weekdays,
        Choice::Weekly,
        Choice::MonthlyDay,
        Choice::MonthlyNth,
        Choice::Yearly,
        Choice::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Choice::Never => "Does not repeat",
            Choice::Daily => "Daily",
            Choice::Weekdays => "Every weekday",
            Choice::Weekly => "Weekly",
            Choice::MonthlyDay => "Monthly on the same date",
            Choice::MonthlyNth => "Monthly on the same weekday",
            Choice::Yearly => "Yearly",
            Choice::Custom => "Custom (kept as it is)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ends {
    Never,
    After(u32),
    On(Date),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repeat {
    pub choice: Choice,
    pub interval: u32,
    pub days: Vec<Weekday>,
    pub ends: Ends,
    pub custom: Option<Rule>,
}

const WEEKDAYS: [Weekday; 5] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
];

fn nth_of(d: Date) -> i8 {
    let n = (d.day() - 1) / 7 + 1;
    if n >= 5 { -1 } else { n }
}

impl Repeat {
    pub fn never() -> Repeat {
        Repeat {
            choice: Choice::Never,
            interval: 1,
            days: Vec::new(),
            ends: Ends::Never,
            custom: None,
        }
    }

    pub fn of_rule(rule: &Rule, start: Date) -> Repeat {
        let ends = match (rule.count, rule.until) {
            (Some(n), _) => Ends::After(n),
            (None, Some(Until::Date(d))) => Ends::On(d),
            (None, Some(Until::Local(d))) => Ends::On(d.date()),
            (None, Some(Until::Utc(t))) => Ends::On(t.to_zoned(TimeZone::UTC).date()),
            (None, None) => Ends::Never,
        };
        let plain = rule.by_second.is_empty()
            && rule.by_minute.is_empty()
            && rule.by_hour.is_empty()
            && rule.by_year_day.is_empty()
            && rule.by_week_no.is_empty()
            && rule.by_set_pos.is_empty()
            && rule.wkst == Weekday::Monday;
        let mut repeat = Repeat {
            choice: Choice::Custom,
            interval: rule.interval,
            days: Vec::new(),
            ends,
            custom: Some(rule.clone()),
        };
        let plain_days = rule.by_day.iter().all(|d| d.nth == 0);
        let choice = match rule.freq {
            Freq::Daily
                if plain
                    && rule.by_day.is_empty()
                    && rule.by_month_day.is_empty()
                    && rule.by_month.is_empty() =>
            {
                Some(Choice::Daily)
            }
            Freq::Weekly
                if plain
                    && plain_days
                    && rule.by_month_day.is_empty()
                    && rule.by_month.is_empty() =>
            {
                let mut days: Vec<Weekday> = rule.by_day.iter().map(|d| d.day).collect();
                if days.is_empty() {
                    days.push(start.weekday());
                }
                days.sort_by_key(|d| d.to_monday_zero_offset());
                days.dedup();
                repeat.days = days.clone();
                Some(if days == WEEKDAYS && rule.interval == 1 {
                    Choice::Weekdays
                } else {
                    Choice::Weekly
                })
            }
            Freq::Monthly if plain && rule.by_month.is_empty() => {
                match (rule.by_day.as_slice(), rule.by_month_day.as_slice()) {
                    ([], []) => Some(Choice::MonthlyDay),
                    ([], [d]) if start.day() == *d => Some(Choice::MonthlyDay),
                    ([d], []) if d.day == start.weekday() && d.nth == nth_of(start) => {
                        Some(Choice::MonthlyNth)
                    }
                    _ => None,
                }
            }
            Freq::Yearly
                if plain
                    && rule.by_day.is_empty()
                    && rule.by_month_day.is_empty()
                    && (rule.by_month.is_empty()
                        || rule.by_month == [start.month().unsigned_abs()]) =>
            {
                Some(Choice::Yearly)
            }
            _ => None,
        };
        if let Some(c) = choice {
            repeat.choice = c;
            repeat.custom = None;
        }
        repeat
    }

    pub fn rule(&self, start: Date) -> Option<Rule> {
        let mut r = match self.choice {
            Choice::Never => return None,
            Choice::Custom => return self.custom.clone(),
            Choice::Daily => Rule::new(Freq::Daily),
            Choice::Weekdays => Rule::weekly(WEEKDAYS),
            Choice::Weekly => Rule::weekly(if self.days.is_empty() {
                vec![start.weekday()]
            } else {
                self.days.clone()
            }),
            Choice::MonthlyDay => {
                let mut r = Rule::new(Freq::Monthly);
                r.by_month_day = vec![start.day()];
                r
            }
            Choice::MonthlyNth => {
                let mut r = Rule::new(Freq::Monthly);
                r.by_day = vec![DayRule {
                    nth: nth_of(start),
                    day: start.weekday(),
                }];
                r
            }
            Choice::Yearly => Rule::new(Freq::Yearly),
        };
        if self.choice != Choice::Weekdays {
            r.interval = self.interval.max(1);
        }
        match self.ends {
            Ends::Never => {}
            Ends::After(n) => r.count = Some(n.max(1)),
            Ends::On(d) => r.until = Some(Until::Date(d)),
        }
        Some(r)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub summary: String,
    pub location: String,
    pub description: String,
    pub all_day: bool,
    pub start: DateTime,
    pub end: DateTime,
    pub tzid: String,
    pub status: Status,
    pub repeat: Repeat,
    pub reminders: Vec<i64>,
    pub calendar: usize,
}

pub fn local_tzid(local: &TimeZone) -> String {
    local.iana_name().unwrap_or("UTC").to_owned()
}

pub fn midnight(d: Date) -> DateTime {
    d.to_datetime(Time::midnight())
}

pub fn plus_days(d: Date, n: i64) -> Date {
    d.checked_add(Span::new().days(n)).unwrap_or(d)
}

fn plus_secs(dt: DateTime, secs: i64) -> DateTime {
    dt.checked_add(SignedDuration::from_secs(secs))
        .unwrap_or(dt)
}

fn secs_between(a: DateTime, b: DateTime) -> i64 {
    b.duration_since(a).as_secs()
}

pub fn now_utc() -> String {
    ical::format_datetime(Timestamp::now().to_zoned(TimeZone::UTC).datetime(), true)
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub cal: Component,
}

pub fn is_event(c: &Component) -> bool {
    c.name == "VEVENT"
}

impl Item {
    pub fn uid(&self) -> String {
        self.master()
            .and_then(|m| m.text("UID"))
            .or_else(|| self.cal.children.iter().find_map(|c| c.text("UID")))
            .unwrap_or_default()
    }

    pub fn master(&self) -> Option<&Component> {
        self.cal
            .children
            .iter()
            .find(|c| is_event(c) && c.get("RECURRENCE-ID").is_none())
    }

    fn master_mut(&mut self) -> Option<&mut Component> {
        self.cal
            .children
            .iter_mut()
            .find(|c| is_event(c) && c.get("RECURRENCE-ID").is_none())
    }

    pub fn overrides(&self) -> impl Iterator<Item = &Component> {
        self.cal
            .children
            .iter()
            .filter(|c| is_event(c) && c.get("RECURRENCE-ID").is_some())
    }

    pub fn has_events(&self) -> bool {
        self.cal.children.iter().any(is_event)
    }

    pub fn recurring(&self) -> bool {
        self.master()
            .is_some_and(|m| m.get("RRULE").is_some() || m.get("RDATE").is_some())
    }

    pub fn from_text(path: PathBuf, text: &str) -> anyhow::Result<Item> {
        let mut cals = ical::parse(text)?;
        let cal = cals
            .drain(..)
            .find(|c| c.name == "VCALENDAR")
            .ok_or_else(|| anyhow::anyhow!("no VCALENDAR"))?;
        Ok(Item { path, cal })
    }

    pub fn text(&self) -> String {
        self.cal.write()
    }

    fn rid_zone(&self) -> TimeZone {
        self.master()
            .and_then(|m| m.get("DTSTART"))
            .and_then(When::parse)
            .map_or(TimeZone::UTC, |s| s.zone(Some(&self.cal), &TimeZone::UTC))
    }

    fn rid_of(&self, c: &Component) -> Option<DateTime> {
        rid_in(c, &self.rid_zone())
    }

    fn override_at(&self, rid: DateTime) -> Option<&Component> {
        let tz = self.rid_zone();
        self.overrides().find(|c| rid_in(c, &tz) == Some(rid))
    }

    pub fn component_at(&self, rid: Option<DateTime>) -> Option<&Component> {
        rid.and_then(|r| self.override_at(r))
            .or_else(|| self.master())
    }

    pub fn is_override(&self, rid: DateTime) -> bool {
        self.override_at(rid).is_some()
    }

    pub fn form(&self, comp: &Component, inst: Option<DateTime>, local: &TimeZone) -> Form {
        let start_when = comp.get("DTSTART").and_then(When::parse);
        let all_day = start_when.as_ref().is_some_and(When::is_date);
        let start = start_when
            .as_ref()
            .map_or_else(|| midnight(Date::constant(1970, 1, 1)), When::civil);
        let dur = span_of(comp, start_when.as_ref(), &self.cal, local);
        let is_master = self.master().is_some_and(|m| std::ptr::eq(m, comp));
        let start = match inst {
            Some(i) if is_master => i,
            _ => start,
        };
        let (start, end) = if all_day {
            let last = plus_days(start.date(), (dur / DAY).max(1) - 1);
            (midnight(start.date()), midnight(last))
        } else {
            (start, plus_secs(start, dur))
        };
        let tzid = start_when
            .as_ref()
            .and_then(|w| w.tzid().map(str::to_owned))
            .unwrap_or_else(|| {
                if matches!(start_when, Some(When::Utc(_))) {
                    "UTC".to_owned()
                } else {
                    local_tzid(local)
                }
            });
        let repeat = if inst.is_some() && self.master().is_some_and(|m| !std::ptr::eq(m, comp)) {
            Repeat::never()
        } else {
            comp.all("RRULE")
                .next()
                .and_then(|p| Rule::parse(&p.value).ok())
                .map_or_else(Repeat::never, |r| Repeat::of_rule(&r, start.date()))
        };
        let reminders = comp
            .children
            .iter()
            .filter_map(preset_of)
            .map(|(secs, _)| secs)
            .collect();
        Form {
            summary: comp.text("SUMMARY").unwrap_or_default(),
            location: comp.text("LOCATION").unwrap_or_default(),
            description: comp.text("DESCRIPTION").unwrap_or_default(),
            all_day,
            start,
            end,
            tzid,
            status: comp
                .text("STATUS")
                .map_or(Status::Confirmed, |s| Status::parse(&s)),
            repeat,
            reminders,
            calendar: 0,
        }
    }

    pub fn new_event(uid: &str, form: &Form) -> Item {
        let mut cal = Component::calendar();
        let mut ev = Component::new("VEVENT");
        ev.props.push(Prop::new("UID", uid));
        apply(&mut ev, form, true);
        cal.children.push(ev);
        sync_zones(&mut cal, &form.tzid);
        Item {
            path: PathBuf::new(),
            cal,
        }
    }

    pub fn save_all(&mut self, form: &Form) {
        let tzid = form.tzid.clone();
        if let Some(m) = self.master_mut() {
            apply(m, form, true);
        }
        sync_zones(&mut self.cal, &tzid);
    }

    pub fn save_this(&mut self, rid: DateTime, form: &Form) {
        let Some(master) = self.master().cloned() else {
            return;
        };
        let when = master
            .get("DTSTART")
            .and_then(When::parse)
            .map(|w| w.same_kind(rid));
        let tz = self.rid_zone();
        let existing = self
            .cal
            .children
            .iter()
            .position(|c| is_event(c) && rid_in(c, &tz) == Some(rid));
        let mut ov = match existing.and_then(|i| self.cal.children.get(i).cloned()) {
            Some(c) => c,
            None => {
                let mut c = master;
                for n in ["RRULE", "RDATE", "EXDATE", "EXRULE"] {
                    c.remove(n);
                }
                c.children.retain(|a| a.name == "VALARM");
                c
            }
        };
        if let Some(w) = when {
            ov.set(w.prop("RECURRENCE-ID"));
        }
        apply(&mut ov, form, false);
        match existing {
            Some(i) => {
                if let Some(slot) = self.cal.children.get_mut(i) {
                    *slot = ov;
                }
            }
            None => self.cal.children.push(ov),
        }
        sync_zones(&mut self.cal, &form.tzid);
    }

    pub fn delete_this(&mut self, rid: DateTime) {
        let tz = self.rid_zone();
        self.cal
            .children
            .retain(|c| !(is_event(c) && rid_in(c, &tz) == Some(rid)));
        let Some(m) = self.master_mut() else { return };
        let when = m
            .get("DTSTART")
            .and_then(When::parse)
            .map(|w| w.same_kind(rid));
        if let Some(w) = when {
            m.props.push(w.prop("EXDATE"));
        }
    }

    pub fn split_at(&self, rid: DateTime, local: &TimeZone) -> Option<Item> {
        let master = self.master()?.clone();
        let start = master.get("DTSTART").and_then(When::parse)?;
        let tz = start.zone(Some(&self.cal), local);
        let rules = rules_of(&master);
        let earlier = recur::expand(
            &Set {
                start: start.civil(),
                rules: &rules,
                rdates: &[],
                exdates: &[],
            },
            &tz,
            start.civil(),
            rid,
            100_000,
        );
        let mut tail = self.clone();
        tail.path = PathBuf::new();
        let tail_uid = new_uid();
        if let Some(m) = tail.master_mut() {
            m.set(Prop::new("UID", tail_uid));
            m.set(start.same_kind(rid).prop("DTSTART"));
            if let Some(end) = master.get("DTEND").and_then(When::parse) {
                let shift = secs_between(start.civil(), rid);
                m.set(end.same_kind(plus_secs(end.civil(), shift)).prop("DTEND"));
            }
            m.remove("EXDATE");
            m.remove("RRULE");
            for mut r in rules.iter().cloned() {
                if let Some(n) = r.count {
                    let before = u32::try_from(earlier.len()).unwrap_or(0);
                    r.count = Some(n.saturating_sub(before).max(1));
                }
                m.props.push(Prop::new("RRULE", r.to_string()));
            }
        }
        tail.cal
            .children
            .retain(|c| !(is_event(c) && c.get("RECURRENCE-ID").is_some()));
        Some(tail)
    }

    fn truncate_before(&mut self, rid: DateTime, start: &When) {
        let tz = self.rid_zone();
        let until = plus_secs(rid, -1);
        let until_prop = if start.is_date() {
            Until::Date(plus_days(rid.date(), -1))
        } else {
            match start {
                When::Utc(_) => Until::Utc(
                    until
                        .to_zoned(TimeZone::UTC)
                        .map_or(Timestamp::UNIX_EPOCH, |z| z.timestamp()),
                ),
                When::Zoned(..) => until
                    .to_zoned(start.zone(Some(&self.cal), &TimeZone::UTC))
                    .map_or(Until::Local(until), |z| Until::Utc(z.timestamp())),
                _ => Until::Local(until),
            }
        };
        self.cal
            .children
            .retain(|c| !(is_event(c) && rid_in(c, &tz).is_some_and(|r| r >= rid)));
        if let Some(m) = self.master_mut() {
            let rules = rules_of(m);
            m.remove("RRULE");
            for mut r in rules {
                r.count = None;
                r.until = Some(until_prop);
                m.props.push(Prop::new("RRULE", r.to_string()));
            }
            let keep: Vec<Prop> = m
                .all("EXDATE")
                .filter(|p| When::parse_all(p).iter().all(|w| w.civil() < rid))
                .cloned()
                .collect();
            m.remove("EXDATE");
            m.props.extend(keep);
        }
    }

    pub fn truncate(&mut self, rid: DateTime) -> bool {
        let Some(start) = self
            .master()
            .and_then(|m| m.get("DTSTART"))
            .and_then(When::parse)
        else {
            return true;
        };
        if rid <= start.civil() {
            return true;
        }
        self.truncate_before(rid, &start);
        false
    }
}

fn rules_of(c: &Component) -> Vec<Rule> {
    c.all("RRULE")
        .filter_map(|p| Rule::parse(&p.value).ok())
        .collect()
}

pub fn new_uid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{hex}@rot-calendar")
}

fn preset_of(c: &Component) -> Option<(i64, usize)> {
    if c.name != "VALARM" {
        return None;
    }
    let t = c.get("TRIGGER").and_then(Trigger::parse)?;
    let Trigger::Relative {
        secs,
        from_end: false,
    } = t
    else {
        return None;
    };
    let before = -secs;
    REMINDERS
        .iter()
        .position(|(s, _)| *s == before)
        .map(|i| (before, i))
}

fn when_for(form: &Form, civil: DateTime) -> When {
    if form.all_day {
        When::Date(civil.date())
    } else if form.tzid == "UTC" {
        When::Utc(civil)
    } else {
        When::Zoned(civil, form.tzid.clone())
    }
}

fn apply(ev: &mut Component, form: &Form, with_rule: bool) {
    ev.set(Prop::text("SUMMARY", &form.summary));
    for (name, value) in [
        ("LOCATION", &form.location),
        ("DESCRIPTION", &form.description),
    ] {
        if value.trim().is_empty() {
            ev.remove(name);
        } else {
            ev.set(Prop::text(name, value));
        }
    }
    ev.set(Prop::new("STATUS", form.status.code()));
    let start_civil = if form.all_day {
        midnight(form.start.date())
    } else {
        form.start
    };
    let end_civil = if form.all_day {
        midnight(plus_days(form.end.date().max(form.start.date()), 1))
    } else {
        form.end.max(form.start)
    };
    ev.set(when_for(form, start_civil).prop("DTSTART"));
    ev.remove("DURATION");
    ev.set(when_for(form, end_civil).prop("DTEND"));
    let stamp = now_utc();
    ev.set(Prop::new("DTSTAMP", stamp.clone()));
    ev.set(Prop::new("LAST-MODIFIED", stamp));
    if with_rule {
        ev.remove("RRULE");
        if let Some(r) = form.repeat.rule(form.start.date()) {
            ev.props.push(Prop::new("RRULE", r.to_string()));
        }
    }
    ev.children.retain(|c| preset_of(c).is_none());
    for secs in &form.reminders {
        let mut a = Component::new("VALARM");
        a.props.push(Prop::new("ACTION", "DISPLAY"));
        a.props.push(Prop::text("DESCRIPTION", &form.summary));
        a.props.push(
            Trigger::Relative {
                secs: -secs,
                from_end: false,
            }
            .prop(),
        );
        ev.children.push(a);
    }
}

fn sync_zones(cal: &mut Component, tzid: &str) {
    if tzid == "UTC" || tzid.is_empty() {
        return;
    }
    let Ok(tz) = TimeZone::get(tzid) else { return };
    let year = cal
        .children
        .iter()
        .filter(|c| is_event(c))
        .filter_map(|c| c.get("DTSTART").and_then(When::parse))
        .map(|w| w.civil().year())
        .min()
        .unwrap_or(2000);
    cal.children
        .retain(|c| !(c.name == "VTIMEZONE" && c.text("TZID").as_deref() == Some(tzid)));
    if let Some(v) = ical::vtimezone(tzid, &tz, year) {
        cal.children.insert(0, v);
    }
}

pub fn span_of(c: &Component, start: Option<&When>, cal: &Component, local: &TimeZone) -> i64 {
    let Some(start) = start else { return 0 };
    if let Some(end) = c.get("DTEND").and_then(When::parse) {
        if start.is_date() {
            let a = start.civil().date();
            let b = end.civil().date();
            return (i64::from(b.since(a).map_or(1, |s| s.get_days())).max(1)) * DAY;
        }
        return match (start.zoned(Some(cal), local), end.zoned(Some(cal), local)) {
            (Some(a), Some(b)) => (b.timestamp().as_second() - a.timestamp().as_second()).max(0),
            _ => 0,
        };
    }
    if let Some(d) = c
        .get("DURATION")
        .and_then(|p| ical::parse_duration(p.value.trim()))
    {
        return if start.is_date() {
            d.max(DAY)
        } else {
            d.max(0)
        };
    }
    if start.is_date() { DAY } else { 0 }
}

#[derive(Clone, Debug)]
pub struct Occ {
    pub cal: usize,
    pub item: usize,
    pub rid: Option<DateTime>,
    pub start: DateTime,
    pub end: DateTime,
    pub all_day: bool,
    pub summary: String,
    pub location: String,
    pub recurring: bool,
    pub status: Status,
}

impl Occ {
    pub fn first_day(&self) -> Date {
        self.start.date()
    }

    pub fn last_day(&self) -> Date {
        let end = self.end;
        if end > self.start && end.time() == Time::midnight() {
            plus_days(end.date(), -1)
        } else {
            end.date()
        }
    }
}

fn rid_in(c: &Component, tz: &TimeZone) -> Option<DateTime> {
    c.get("RECURRENCE-ID")
        .and_then(When::parse)
        .map(|w| in_zone(&w, tz))
}

fn in_zone(w: &When, tz: &TimeZone) -> DateTime {
    match w {
        When::Utc(dt) => dt
            .to_zoned(TimeZone::UTC)
            .map_or(*dt, |z| z.with_time_zone(tz.clone()).datetime()),
        other => other.civil(),
    }
}

fn to_local(civil: DateTime, tz: &TimeZone, local: &TimeZone, all_day: bool) -> DateTime {
    if all_day {
        return civil;
    }
    civil
        .to_zoned(tz.clone())
        .map_or(civil, |z| z.with_time_zone(local.clone()).datetime())
}

fn occ_of(
    comp: &Component,
    item: &Item,
    ids: (usize, usize),
    rid: Option<DateTime>,
    inst: DateTime,
    local: &TimeZone,
) -> Option<Occ> {
    let start_when = comp.get("DTSTART").and_then(When::parse)?;
    let all_day = start_when.is_date();
    let tz = start_when.zone(Some(&item.cal), local);
    let dur = span_of(comp, Some(&start_when), &item.cal, local);
    let start = to_local(inst, &tz, local, all_day);
    let end = if all_day {
        midnight(plus_days(inst.date(), (dur / DAY).max(1)))
    } else {
        let z = inst.to_zoned(tz.clone()).ok()?;
        let e = z.checked_add(SignedDuration::from_secs(dur)).ok()?;
        e.with_time_zone(local.clone()).datetime()
    };
    Some(Occ {
        cal: ids.0,
        item: ids.1,
        rid,
        start,
        end,
        all_day,
        summary: comp.text("SUMMARY").unwrap_or_default(),
        location: comp.text("LOCATION").unwrap_or_default(),
        recurring: item.recurring(),
        status: comp
            .text("STATUS")
            .map_or(Status::Confirmed, |s| Status::parse(&s)),
    })
}

fn overlaps(o: &Occ, from: Date, to: Date) -> bool {
    let (a, b) = (midnight(from), midnight(to));
    if o.end > o.start {
        o.end > a && o.start < b
    } else {
        o.start >= a && o.start < b
    }
}

pub fn item_occurrences(
    item: &Item,
    ids: (usize, usize),
    from: Date,
    to: Date,
    local: &TimeZone,
    out: &mut Vec<Occ>,
) {
    let Some(master) = item.master() else {
        for c in item.overrides() {
            if let Some(w) = c.get("DTSTART").and_then(When::parse)
                && let Some(o) = occ_of(c, item, ids, item.rid_of(c), w.civil(), local)
                && overlaps(&o, from, to)
            {
                out.push(o);
            }
        }
        return;
    };
    let Some(start) = master.get("DTSTART").and_then(When::parse) else {
        return;
    };
    let tz = start.zone(Some(&item.cal), local);
    let dur = span_of(master, Some(&start), &item.cal, local);
    let rules = rules_of(master);
    let rdates: Vec<DateTime> = master
        .all("RDATE")
        .flat_map(When::parse_all)
        .map(|w| in_zone(&w, &tz))
        .collect();
    let exdates: Vec<DateTime> = master
        .all("EXDATE")
        .flat_map(When::parse_all)
        .map(|w| in_zone(&w, &tz))
        .collect();
    let lo = midnight(plus_days(from, -2))
        .checked_sub(SignedDuration::from_secs(dur))
        .unwrap_or(midnight(from));
    let hi = midnight(plus_days(to, 2));
    let overridden: Vec<DateTime> = item.overrides().filter_map(|c| rid_in(c, &tz)).collect();
    let recurring = !rules.is_empty() || !rdates.is_empty();
    let set = Set {
        start: start.civil(),
        rules: &rules,
        rdates: &rdates,
        exdates: &exdates,
    };
    for inst in recur::expand(&set, &tz, lo, hi, 4000) {
        if overridden.contains(&inst) {
            continue;
        }
        if let Some(mut o) = occ_of(master, item, ids, recurring.then_some(inst), inst, local)
            && overlaps(&o, from, to)
        {
            o.recurring = recurring;
            out.push(o);
        }
    }
    for c in item.overrides() {
        if let Some(w) = c.get("DTSTART").and_then(When::parse)
            && let Some(o) = occ_of(c, item, ids, item.rid_of(c), w.civil(), local)
            && overlaps(&o, from, to)
        {
            out.push(o);
        }
    }
}
