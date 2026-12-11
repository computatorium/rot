use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/clock.schema.toml");

rot_ui::named! {
    pub enum Page {
        World = "world",
        Alarms = "alarms",
        Timers = "timers",
        Stopwatch = "stopwatch",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub clock: Clock,

    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Clock {
    pub page: String,
    pub seconds: bool,
    pub format: String,
    pub sound: String,
    pub ring_minutes: u32,
    pub snooze_minutes: u32,
    pub wake_system: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeFormat {
    #[default]
    Locale,
    H24,
    H12,
}

impl TimeFormat {
    pub fn hour12(self) -> bool {
        match self {
            TimeFormat::Locale => !rot_core::locale::uses_24h(),
            TimeFormat::H24 => false,
            TimeFormat::H12 => true,
        }
    }

    pub fn widget(self) -> rot_ui::Clock {
        match self {
            TimeFormat::Locale => rot_ui::Clock::Locale,
            TimeFormat::H24 => rot_ui::Clock::H24,
            TimeFormat::H12 => rot_ui::Clock::H12,
        }
    }
}

impl Config {
    pub fn time_format(&self) -> TimeFormat {
        match self.clock.format.as_str() {
            "24h" => TimeFormat::H24,
            "12h" => TimeFormat::H12,
            _ => TimeFormat::Locale,
        }
    }
}
