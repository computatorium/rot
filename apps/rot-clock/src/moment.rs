use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rot_core::locale::{CivilDate, DateStyle};

use crate::config::TimeFormat;

pub fn clock_text(h: u8, m: u8, s: u8, fmt: TimeFormat, seconds: bool) -> String {
    rot_core::locale::locale().format_time_in(h, m, seconds.then_some(s), fmt.hour12())
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceView {
    pub time: String,
    pub offset: String,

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

pub fn date_text(now: Timestamp, zone: &TimeZone) -> String {
    let date = CivilDate::from(now.to_zoned(zone.clone()).date());
    rot_core::locale::format_date(date, DateStyle::Long)
}

pub fn hms(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

pub fn until_boundary(now_ms: u128, period: Duration) -> Duration {
    let p = period.as_millis().max(1);
    let wait = p - now_ms % p;
    Duration::from_millis(u64::try_from(wait).unwrap_or(1000))
}
