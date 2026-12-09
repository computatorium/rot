use rot_core::config::Migrations;
use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/explorer.schema.toml");

pub const MIGRATIONS: Migrations<'static> = &[
    |_| {},
    |t| {
        if let Some(e) = t.get_mut("explorer").and_then(|e| e.as_table_mut()) {
            e.remove("terminal");
        }
    },
];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub explorer: Explorer,
    pub actions: Vec<Action>,

    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Explorer {
    pub show_hidden: bool,
    pub sort: String,
    pub sort_desc: bool,
    pub folders_first: bool,
    pub single_click: bool,
    pub remember_view: bool,
    pub thumbnails: bool,
    pub archive_format: String,
    pub open_new_file: bool,

    pub view: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Action {
    pub name: String,
    pub command: String,
    pub applies: String,
    pub mime: String,
    pub terminal: bool,
}

pub const SORTS: [&str; 4] = ["name", "size", "modified", "type"];

impl Config {
    pub fn icons(&self) -> bool {
        self.explorer.view == "icons"
    }

    pub fn sort_column(&self) -> usize {
        SORTS
            .iter()
            .position(|s| *s == self.explorer.sort)
            .unwrap_or(0)
    }
}
