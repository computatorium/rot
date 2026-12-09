//! When an alarm rings next, and how its repetition reads.
//!
//! Alarms are local wall-clock times: they follow daylight saving time, like
//! systemd's `OnCalendar=` in the local zone, which is what fires them.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Zoned};

use crate::state::{Alarm, Day};

fn at(a: &Alarm, d: Date, tz: &TimeZone) -> Option<Zoned> {
    let h = i8::try_from(a.hour).ok()?;
    let m = i8::try_from(a.minute).ok()?;
    d.at(h, m, 0, 0).to_zoned(tz.clone()).ok()
}

/// The first moment after `now` at which `a` rings, in `now`'s zone; `None`
/// for a one-shot alarm whose day has passed.
pub fn next_ring(a: &Alarm, now: &Zoned) -> Option<Zoned> {
    let tz = now.time_zone();
    if a.days.is_empty() {
        return at(a, a.once_date()?, tz).filter(|z| z > now);
    }
    (0..=7).find_map(|n| {
        let d = now.date().checked_add(Span::new().days(n)).ok()?;
        if !a.days.contains(&Day::of(d.weekday())) {
            return None;
        }
        at(a, d, tz).filter(|z| z > now)
    })
}

/// An enabled one-shot alarm whose time has passed without it ringing (the
/// machine was off): it can never ring now.
pub fn missed(a: &Alarm, now: &Zoned) -> bool {
    a.enabled && a.days.is_empty() && next_ring(a, now).is_none()
}

/// The day a new or changed one-shot alarm at `hour:minute` rings: today
/// while that time is still ahead, else tomorrow.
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

/// `Once`, `Every day`, `Weekdays`, `Weekends` or `Mon, Wed`.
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

/// The weekday's name in the user's locale.
pub fn day_name(d: Day, short: bool) -> &'static str {
    let w = rot_core::locale::Weekday::from_index(d.index() as i64);
    rot_core::locale::weekday_name(w, short)
}

/// `in 7 h 12 min`: minutes rounded up, so a minute that has begun counts.
pub fn until_text(secs: i64) -> String {
    let minutes = u64::try_from(secs.max(0)).unwrap_or(0).div_ceil(60);
    if minutes == 0 {
        "now".into()
    } else {
        format!("in {}", rot_core::fmt::duration(minutes * 60))
    }
}

