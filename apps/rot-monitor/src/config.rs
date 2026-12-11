use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/monitor.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub monitor: Monitor,
    pub processes: Processes,
    pub logs: Logs,

    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Monitor {
    pub tab: String,
    pub refresh_secs: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Processes {
    pub tree: bool,
    pub pss: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Logs {
    pub buffer: usize,
    pub initial_lines: usize,
}

rot_ui::named! {
    pub enum Tab {
        Processes = "processes",
        Resources = "resources",
        Services = "services",
        Logs = "logs",
    }
}
