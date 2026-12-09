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

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn utc(y: i16, m: i8, d: i8, h: i8, mi: i8) -> Zoned {
        date(y, m, d)
            .at(h, mi, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
    }

    fn alarm(h: u8, m: u8, days: &[Day]) -> Alarm {
        Alarm {
            id: "1".into(),
            hour: h,
            minute: m,
            days: days.to_vec(),
            ..Alarm::default()
        }
    }

    #[test]
    fn a_daily_alarm_rings_today_or_tomorrow() {
        let every = Day::ALL;
        let a = alarm(7, 30, &every);
        // 2026-12-09 is a Wednesday.
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 9, 6, 0)),
            Some(utc(2026, 12, 9, 7, 30))
        );
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 9, 7, 30)),
            Some(utc(2026, 12, 10, 7, 30))
        );
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 9, 23, 59)),
            Some(utc(2026, 12, 10, 7, 30))
        );
    }

    #[test]
    fn weekly_alarms_skip_to_their_days() {
        let a = alarm(7, 30, &[Day::Mon, Day::Fri]);
        // Wednesday → Friday; Friday after the time → Monday.
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 9, 12, 0)),
            Some(utc(2026, 12, 11, 7, 30))
        );
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 11, 8, 0)),
            Some(utc(2026, 12, 14, 7, 30))
        );
        // The same weekday a week on is still found.
        let w = alarm(7, 30, &[Day::Wed]);
        assert_eq!(
            next_ring(&w, &utc(2026, 12, 9, 8, 0)),
            Some(utc(2026, 12, 16, 7, 30))
        );
    }

    #[test]
    fn a_one_shot_alarm_rings_on_its_date_only() {
        let mut a = alarm(6, 0, &[]);
        a.date = Some("2026-12-10".into());
        assert_eq!(
            next_ring(&a, &utc(2026, 12, 9, 12, 0)),
            Some(utc(2026, 12, 10, 6, 0))
        );
        assert_eq!(next_ring(&a, &utc(2026, 12, 10, 6, 1)), None);
        assert!(missed(&a, &utc(2026, 12, 10, 6, 1)));
        assert!(!missed(&a, &utc(2026, 12, 10, 5, 59)));
        a.date = None;
        assert_eq!(next_ring(&a, &utc(2026, 12, 9, 12, 0)), None);
    }

    #[test]
    fn a_new_one_shot_alarm_picks_today_or_tomorrow() {
        let now = utc(2026, 12, 9, 12, 0);
        assert_eq!(once_date(13, 0, &now), date(2026, 12, 9));
        assert_eq!(once_date(12, 0, &now), date(2026, 12, 10));
        assert_eq!(once_date(11, 59, &now), date(2026, 12, 10));
        let eve = utc(2026, 12, 31, 23, 59);
        assert_eq!(once_date(0, 0, &eve), date(2027, 1, 1));
    }

    #[test]
    fn alarms_follow_the_wall_clock_across_a_dst_change() {
        // Europe/Berlin leaves summer time on 2026-10-25: 07:30 stays 07:30.
        let Ok(tz) = TimeZone::get("Europe/Berlin") else {
            return; // no tz database in this environment
        };
        let a = alarm(7, 30, &Day::ALL);
        let now = date(2026, 10, 24)
            .at(8, 0, 0, 0)
            .to_zoned(tz.clone())
            .unwrap();
        let next = next_ring(&a, &now).unwrap();
        assert_eq!(next.date(), date(2026, 10, 25));
        assert_eq!((next.hour(), next.minute()), (7, 30));
        assert_eq!(next.offset().seconds(), 3600);
        assert_eq!(now.offset().seconds(), 7200);
    }

    #[test]
    fn an_alarm_inside_the_spring_gap_rings_after_it_and_the_day_after_normally() {
        let Ok(tz) = TimeZone::get("Europe/Berlin") else {
            return; // no tz database in this environment
        };
        // 02:30 does not exist on 2026-03-29 in Berlin: jiff's compatible
        // rule rings at 03:30; the next day it is 02:30 again.
        let a = alarm(2, 30, &Day::ALL);
        let now = date(2026, 3, 28)
            .at(12, 0, 0, 0)
            .to_zoned(tz.clone())
            .unwrap();
        let before = next_ring(&a, &now).unwrap();
        assert_eq!(before.date(), date(2026, 3, 29));
        assert_eq!((before.hour(), before.minute()), (3, 30));
        assert_eq!(before.offset().seconds(), 7200);
        let after = next_ring(&a, &before).unwrap();
        assert_eq!(after.date(), date(2026, 3, 30));
        assert_eq!((after.hour(), after.minute()), (2, 30));
        // 03:30 to 02:30 the next day is 23 hours of real time.
        assert_eq!(
            after.timestamp().as_second() - before.timestamp().as_second(),
            23 * 3600
        );
    }

    #[test]
    fn an_alarm_in_the_repeated_autumn_hour_rings_at_its_first_reading() {
        let Ok(tz) = TimeZone::get("Europe/Berlin") else {
            return;
        };
        // 02:30 happens twice on 2026-10-25; the first (summer) one rings.
        let a = alarm(2, 30, &Day::ALL);
        let now = date(2026, 10, 25).at(0, 0, 0, 0).to_zoned(tz).unwrap();
        let ring = next_ring(&a, &now).unwrap();
        assert_eq!((ring.hour(), ring.minute()), (2, 30));
        assert_eq!(ring.offset().seconds(), 7200);
        let next = next_ring(&a, &ring).unwrap();
        assert_eq!(next.date(), date(2026, 10, 26));
        assert_eq!(next.offset().seconds(), 3600);
    }

    #[test]
    fn weekly_alarms_in_another_zone_use_that_zones_weekdays() {
        let Ok(tokyo) = TimeZone::get("Asia/Tokyo") else {
            return;
        };
        // 2026-12-09 20:00 UTC is already Thursday 05:00 in Tokyo.
        let now = utc(2026, 12, 9, 20, 0).with_time_zone(tokyo);
        assert_eq!(now.weekday(), jiff::civil::Weekday::Thursday);
        let a = alarm(7, 30, &[Day::Wed, Day::Thu]);
        let ring = next_ring(&a, &now).unwrap();
        assert_eq!(ring.date(), date(2026, 12, 10));
        assert_eq!((ring.hour(), ring.minute()), (7, 30));
    }

    #[test]
    fn repetition_reads_naturally() {
        assert_eq!(repeat_text(&[]), "Once");
        assert_eq!(repeat_text(&Day::ALL), "Every day");
        assert_eq!(
            repeat_text(&[Day::Fri, Day::Mon, Day::Wed, Day::Tue, Day::Thu]),
            "Weekdays"
        );
        assert_eq!(repeat_text(&[Day::Sun, Day::Sat]), "Weekends");
        assert!(repeat_text(&[Day::Wed, Day::Mon]).starts_with("Mon"));
        assert!(repeat_text(&[Day::Wed, Day::Mon]).contains(", "));
    }

    #[test]
    fn countdown_text_rounds_minutes_up() {
        assert_eq!(until_text(0), "now");
        assert_eq!(until_text(-5), "now");
        assert_eq!(until_text(1), "in 1 min");
        assert_eq!(until_text(60), "in 1 min");
        assert_eq!(until_text(61), "in 2 min");
        assert_eq!(until_text(7 * 3600 + 11 * 60 + 30), "in 7 h 12 min");
        assert_eq!(until_text(3600), "in 1 h");
    }
}
