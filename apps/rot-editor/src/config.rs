use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/editor.schema.toml");

pub const MIGRATIONS: rot_core::config::Migrations<'static> = &[|t| {
    if let Some(e) = t.get_mut("editor").and_then(|e| e.as_table_mut()) {
        e.remove("toolbar");
    }
}];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub editor: Editor,
    pub languages: Vec<Language>,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Editor {
    pub wrap: bool,
    pub line_numbers: bool,
    pub highlight_line: bool,
    pub show_whitespace: bool,
    pub margin: u16,
    pub tab_width: u8,
    pub insert_spaces: bool,
    pub auto_indent: bool,
    pub auto_close_brackets: bool,
    pub trim_trailing_whitespace: bool,
    pub final_newline: bool,
    pub use_editorconfig: bool,
    pub restore_session: bool,
    pub side_panel: bool,
    pub max_file_mb: u32,
    pub highlight_max_kb: u32,
    pub reload_unmodified: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Language {
    pub name: String,
    pub tab_width: u8,
    pub insert_spaces: String,
    pub wrap: String,
    pub comment: String,
}

impl Language {
    pub fn tab_width(&self) -> Option<u8> {
        Some(self.tab_width).filter(|w| *w != 0)
    }

    pub fn insert_spaces(&self) -> Option<bool> {
        match self.insert_spaces.as_str() {
            "spaces" => Some(true),
            "tabs" => Some(false),
            _ => None,
        }
    }

    pub fn wrap(&self) -> Option<bool> {
        match self.wrap.as_str() {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        }
    }

    pub fn comment(&self) -> Option<&str> {
        Some(self.comment.as_str()).filter(|c| !c.is_empty())
    }
}

impl Config {
    pub fn language(&self, name: &str) -> Option<&Language> {
        let name = name.to_lowercase();
        self.languages
            .iter()
            .find(|l| l.name.to_lowercase() == name)
    }
}
