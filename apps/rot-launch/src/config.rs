use rot_core::config::Migrations;
use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/launch.schema.toml");

pub const MIGRATIONS: Migrations<'static> = &[
    |_| {},
    |t| {
        if let Some(l) = t.get_mut("launcher").and_then(|l| l.as_table_mut()) {
            l.remove("terminal");
        }
    },
];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub launcher: Launcher,

    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Launcher {
    pub rows: usize,
    pub history_size: usize,
    pub width_fraction: f32,
    pub min_width: u32,
    pub max_width: u32,
}
