//! Showing times: world clock rows, the big local time, durations and the
//! timing of the app's own ticks.

use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rot_core::locale::{CivilDate, DateStyle};

use crate::config::TimeFormat;

/// `07:30`, `07:30:05`, `7:30 PM` or `7:30:05 PM`, in the locale's
/// separator and AM/PM names.
pub fn clock_text(h: u8, m: u8, s: u8, fmt: TimeFormat, seconds: bool) -> String {
    rot_core::locale::locale().format_time_in(h, m, seconds.then_some(s), fmt.hour12())
}

/// `Tomorrow, +5 h`, `Today, -3 h 30 min`, `Today, same time`.
pub fn offset_text(diff_secs: i32, day_delta: i64) -> String {
    let day = match day_delta {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        n => format!(
            "{}{}",
            if n > 0 { "+" } else { "-" },
            rot_core::fmt::count(
                usize::try_from(n.unsigned_abs()).unwrap_or(0),
                "day",
                "days"
            )
        ),
    };
    let mins = diff_secs.unsigned_abs() / 60;
    let diff = if mins == 0 {
        "same time".to_owned()
    } else {
        let sign = if diff_secs < 0 { '-' } else { '+' };
        match (mins / 60, mins % 60) {
            (h, 0) => format!("{sign}{h} h"),
            (0, m) => format!("{sign}{m} min"),
            (h, m) => format!("{sign}{h} h {m} min"),
        }
    };
    format!("{day}, {diff}")
}

/// One place at one instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceView {
    pub time: String,
    pub offset: String,
    /// Between 18:00 and 06:00 there.
    pub night: bool,
}

pub fn place_view(
    now: Timestamp,
    local: &TimeZone,
    zone: &TimeZone,
    fmt: TimeFormat,
    seconds: bool,
) -> PlaceView {
    let there = now.to_zoned(zone.clone());
    let here = now.to_zoned(local.clone());
    let day_delta = there
        .date()
        .since(here.date())
        .map_or(0, |s| i64::from(s.get_days()));
    let diff = there.offset().seconds() - here.offset().seconds();
    let (h, m, s) = (
        u8::try_from(there.hour()).unwrap_or(0),
        u8::try_from(there.minute()).unwrap_or(0),
        u8::try_from(there.second()).unwrap_or(0),
    );
    PlaceView {
        time: clock_text(h, m, s, fmt, seconds),
        offset: offset_text(diff, day_delta),
        night: !(6..18).contains(&h),
    }
}

/// `Wednesday, 9 December 2026` in the user's locale.
pub fn date_text(now: Timestamp, zone: &TimeZone) -> String {
    let date = CivilDate::from(now.to_zoned(zone.clone()).date());
    rot_core::locale::format_date(date, DateStyle::Long)
}

/// `0:04:59`: timers count whole seconds.
pub fn hms(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The time from `now_ms` (Unix milliseconds) to the next multiple of
/// `period`: the tick of a clock that shows whole minutes or seconds.
pub fn until_boundary(now_ms: u128, period: Duration) -> Duration {
    let p = period.as_millis().max(1);
    let wait = p - now_ms % p;
    Duration::from_millis(u64::try_from(wait).unwrap_or(1000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_follow_the_format() {
        assert_eq!(clock_text(7, 5, 9, TimeFormat::H24, false), "07:05");
        assert_eq!(clock_text(19, 30, 9, TimeFormat::H24, true), "19:30:09");
        assert_eq!(clock_text(0, 5, 0, TimeFormat::H12, false), "12:05 AM");
        assert_eq!(clock_text(12, 0, 0, TimeFormat::H12, false), "12:00 PM");
        assert_eq!(clock_text(19, 30, 9, TimeFormat::H12, true), "7:30:09 PM");
    }

    #[test]
    fn offsets_read_as_day_and_hours() {
        assert_eq!(offset_text(0, 0), "Today, same time");
        assert_eq!(offset_text(5 * 3600, 1), "Tomorrow, +5 h");
        assert_eq!(
            offset_text(-(3 * 3600 + 1800), -1),
            "Yesterday, -3 h 30 min"
        );
        assert_eq!(offset_text(45 * 60, 0), "Today, +45 min");
        assert_eq!(offset_text(5 * 3600 + 1800, 0), "Today, +5 h 30 min");
        assert_eq!(offset_text(3600, 2), "+2 days, +1 h");
    }

    #[test]
    fn a_place_is_seen_from_here() {
        let now: Timestamp = "2026-12-09T20:00:00Z".parse().unwrap();
        let here = TimeZone::UTC;
        let tokyo = TimeZone::fixed(jiff::tz::offset(9));
        let v = place_view(now, &here, &tokyo, TimeFormat::H24, false);
        assert_eq!(v.time, "05:00");
        assert_eq!(v.offset, "Tomorrow, +9 h");
        assert!(v.night);
        let la = TimeZone::fixed(jiff::tz::offset(-8));
        let v = place_view(now, &here, &la, TimeFormat::H24, true);
        assert_eq!(v.time, "12:00:00");
        assert_eq!(v.offset, "Today, -8 h");
        assert!(!v.night);
    }

    #[test]
    fn places_follow_each_zones_daylight_saving() {
        let (Ok(berlin), Ok(ny)) = (
            TimeZone::get("Europe/Berlin"),
            TimeZone::get("America/New_York"),
        ) else {
            return; // no tz database in this environment
        };
        // Six hours apart on winter and on summer time; between the US
        // change (March 8) and the EU one (March 29) only five.
        let diff = |at: &str| {
            let now: Timestamp = at.parse().unwrap();
            place_view(now, &berlin, &ny, TimeFormat::H24, false).offset
        };
        assert_eq!(diff("2026-01-15T12:00:00Z"), "Today, -6 h");
        assert_eq!(diff("2026-03-20T12:00:00Z"), "Today, -5 h");
        assert_eq!(diff("2026-07-15T12:00:00Z"), "Today, -6 h");
        // Midnight crossing: 23:30 UTC is already tomorrow in Berlin.
        let now: Timestamp = "2026-03-28T23:30:00Z".parse().unwrap();
        let v = place_view(now, &ny, &berlin, TimeFormat::H24, false);
        assert_eq!(v.time, "00:30");
        assert_eq!(v.offset, "Tomorrow, +5 h");
        let day = rot_core::locale::weekday_name(rot_core::locale::Weekday::Sunday, false);
        assert!(
            date_text(now, &berlin).contains(day),
            "{}",
            date_text(now, &berlin)
        );
    }

    #[test]
    fn timers_show_whole_seconds() {
        assert_eq!(hms(0), "0:00:00");
        assert_eq!(hms(299), "0:04:59");
        assert_eq!(hms(3 * 3600 + 61), "3:01:01");
    }

    #[test]
    fn ticks_land_on_the_boundary() {
        let min = Duration::from_secs(60);
        assert_eq!(until_boundary(0, min), Duration::from_secs(60));
        assert_eq!(until_boundary(59_990, min), Duration::from_millis(10));
        assert_eq!(until_boundary(61_500, min), Duration::from_millis(58_500));
        assert_eq!(
            until_boundary(1_234, Duration::from_secs(1)),
            Duration::from_millis(766)
        );
    }
}
