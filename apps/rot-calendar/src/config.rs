use rot_core::locale::{self, Weekday};
use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/calendar.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub calendar: Calendar,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Calendar {
    pub view: String,
    pub week_numbers: bool,
    pub first_weekday: String,
    pub day_start: u8,
    pub agenda_days: u32,
    pub default_duration_min: u32,
    pub default_reminder_min: i32,
    pub reminders: bool,
    pub sync_minutes: u32,
}

impl Config {
    pub fn first_weekday(&self) -> Weekday {
        match self.calendar.first_weekday.as_str() {
            "monday" => Weekday::Monday,
            "sunday" => Weekday::Sunday,
            "saturday" => Weekday::Saturday,
            _ => locale::first_weekday(),
        }
    }
}
