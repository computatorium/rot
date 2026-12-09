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
    pub servers: Vec<Server>,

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
    pub group: String,
    pub columns: Vec<String>,
    pub new_tab_here: bool,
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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    pub name: String,
    pub url: String,
}

pub const SORTS: [&str; 6] = ["name", "size", "modified", "type", "permissions", "owner"];

pub const COLUMN_TITLES: [&str; 6] = ["Name", "Size", "Modified", "Type", "Permissions", "Owner"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    List,
    Icons,
    Compact,
}

impl View {
    pub fn id(self) -> &'static str {
        match self {
            View::List => "list",
            View::Icons => "icons",
            View::Compact => "compact",
        }
    }

    pub fn parse(s: &str) -> Option<View> {
        match s {
            "list" => Some(View::List),
            "icons" => Some(View::Icons),
            "compact" => Some(View::Compact),
            _ => None,
        }
    }
}

impl Config {
    pub fn view(&self) -> View {
        View::parse(&self.explorer.view).unwrap_or(View::List)
    }

    pub fn group(&self) -> crate::model::Group {
        crate::model::Group::parse(&self.explorer.group)
    }

    pub fn columns(&self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        for id in &self.explorer.columns {
            if let Some(i) = SORTS.iter().position(|s| s == id)
                && let Ok(i) = u8::try_from(i)
                && !out.contains(&i)
            {
                out.push(i);
            }
        }
        if out.is_empty() {
            out.push(0);
        }
        out
    }

    pub fn sort_column(&self) -> usize {
        SORTS
            .iter()
            .position(|s| *s == self.explorer.sort)
            .unwrap_or(0)
    }
}
