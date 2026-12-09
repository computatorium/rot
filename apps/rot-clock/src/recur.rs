use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Zoned};

use crate::state::{Alarm, Day};

fn at(a: &Alarm, d: Date, tz: &TimeZone) -> Option<Zoned> {
    let h = i8::try_from(a.hour).ok()?;
    let m = i8::try_from(a.minute).ok()?;
    d.at(h, m, 0, 0).to_zoned(tz.clone()).ok()
}

pub fn next_ring(a: &Alarm, now: &Zoned) -> Option<Zoned> {
    let tz = now.time_zone();
    if a.days.is_empty() {
        return at(a, a.once_date()?, tz).filter(|z| z > now);
    }
    let rule = rot_core::recur::Rule::weekly(days_of(&a.days));
    let start = now.date().to_datetime(
        Time::new(
            i8::try_from(a.hour).ok()?,
            i8::try_from(a.minute).ok()?,
            0,
            0,
        )
        .ok()?,
    );
    let from = now.datetime();
    let to = now
        .date()
        .checked_add(Span::new().days(8))
        .ok()?
        .to_datetime(Time::midnight());
    rot_core::recur::expand(
        &rot_core::recur::Set {
            start,
            rules: &[rule],
            rdates: &[],
            exdates: &[],
        },
        tz,
        from,
        to,
        8,
    )
    .into_iter()
    .find_map(|dt| dt.to_zoned(tz.clone()).ok().filter(|z| z > now))
}

fn days_of(days: &[Day]) -> impl Iterator<Item = jiff::civil::Weekday> + '_ {
    days.iter().map(|d| {
        jiff::civil::Weekday::from(rot_core::locale::Weekday::from_index(d.index() as i64))
    })
}

pub fn missed(a: &Alarm, now: &Zoned) -> bool {
    a.enabled && a.days.is_empty() && next_ring(a, now).is_none()
}

pub fn once_date(hour: u8, minute: u8, now: &Zoned) -> Date {
    let probe = Alarm {
        hour,
        minute,
        date: Some(now.date().to_string()),
        ..Alarm::default()
    };
    if at(&probe, now.date(), now.time_zone()).is_some_and(|z| z > *now) {
        now.date()
    } else {
        now.date().tomorrow().unwrap_or_else(|_| now.date())
    }
}

pub fn repeat_text(days: &[Day]) -> String {
    let mut d = days.to_vec();
    d.sort();
    d.dedup();
    const WEEKDAYS: [Day; 5] = [Day::Mon, Day::Tue, Day::Wed, Day::Thu, Day::Fri];
    const WEEKEND: [Day; 2] = [Day::Sat, Day::Sun];
    match d.as_slice() {
        [] => "Once".into(),
        s if s.len() == 7 => "Every day".into(),
        s if s == WEEKDAYS => "Weekdays".into(),
        s if s == WEEKEND => "Weekends".into(),
        s => s
            .iter()
            .map(|d| day_name(*d, true))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

pub fn day_name(d: Day, short: bool) -> &'static str {
    let w = rot_core::locale::Weekday::from_index(d.index() as i64);
    rot_core::locale::weekday_name(w, short)
}

pub fn until_text(secs: i64) -> String {
    let minutes = u64::try_from(secs.max(0)).unwrap_or(0).div_ceil(60);
    if minutes == 0 {
        "now".into()
    } else {
        format!("in {}", rot_core::fmt::duration(minutes * 60))
    }
}
