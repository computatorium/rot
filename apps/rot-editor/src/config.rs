use std::collections::BTreeMap;

use anyhow::{Result, bail};
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "editor",
        schema: 1,

        migrations: &[|_| {}],
    };

pub const FILE: &str = "editor.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub editor: Editor,
    pub languages: BTreeMap<String, Language>,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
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
    pub toolbar: bool,
    pub side_panel: bool,
    pub max_file_mb: u32,
    pub highlight_max_kb: u32,
    pub reload_unmodified: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Editor {
            wrap: false,
            line_numbers: true,
            highlight_line: true,
            show_whitespace: false,
            margin: 0,
            tab_width: 4,
            insert_spaces: true,
            auto_indent: true,
            auto_close_brackets: true,
            trim_trailing_whitespace: false,
            final_newline: true,
            use_editorconfig: true,
            restore_session: true,
            toolbar: true,
            side_panel: false,
            max_file_mb: 64,
            highlight_max_kb: 2048,
            reload_unmodified: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Language {
    pub tab_width: Option<u8>,
    pub insert_spaces: Option<bool>,
    pub wrap: Option<bool>,
    pub comment: Option<String>,
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::global("new", "Ctrl+N"),
    KeyDef::global("open", "Ctrl+O"),
    KeyDef::global("save", "Ctrl+S"),
    KeyDef::global("save_as", "Ctrl+Shift+S"),
    KeyDef::global("save_all", "Ctrl+Alt+S"),
    KeyDef::global("reload", ""),
    KeyDef::global("reopen_closed", "Ctrl+Shift+T"),
    KeyDef::global("next_tab", "Ctrl+PageDown|Ctrl+Tab"),
    KeyDef::global("previous_tab", "Ctrl+PageUp|Ctrl+Shift+Tab"),
    KeyDef::global("find", "Ctrl+F"),
    KeyDef::global("find_replace", "Ctrl+H"),
    KeyDef::global("find_next", "F3"),
    KeyDef::global("find_previous", "Shift+F3"),
    KeyDef::global("find_in_files", "Ctrl+Shift+F"),
    KeyDef::global("goto_line", "Ctrl+G"),
    KeyDef::global("toggle_comment", "Ctrl+/"),
    KeyDef::global("toggle_block_comment", "Ctrl+Shift+/"),
    KeyDef::global("duplicate_line", "Ctrl+D"),
    KeyDef::global("delete_line", "Ctrl+Shift+K"),
    KeyDef::global("move_line_up", "Alt+Up"),
    KeyDef::global("move_line_down", "Alt+Down"),
    KeyDef::global("join_lines", "Ctrl+J"),
    KeyDef::global("select_line", "Ctrl+L"),
    KeyDef::global("insert_line_below", "Ctrl+Enter"),
    KeyDef::global("insert_line_above", "Ctrl+Shift+Enter"),
    KeyDef::global("indent", "Ctrl+]"),
    KeyDef::global("outdent", "Ctrl+["),
    KeyDef::global("uppercase", "Ctrl+U"),
    KeyDef::global("lowercase", "Ctrl+Shift+U"),
    KeyDef::global("capitalize", "Ctrl+Alt+U"),
    KeyDef::global("sort_lines", ""),
    KeyDef::global("complete", "Ctrl+Space"),
    KeyDef::global("zoom_in", "Ctrl+=|Ctrl++"),
    KeyDef::global("zoom_out", "Ctrl+-"),
    KeyDef::global("zoom_reset", "Ctrl+0"),
    KeyDef::global("side_panel", "F9"),
    KeyDef::global("split", "F8"),
    KeyDef::global("wrap", "Alt+Z"),
    KeyDef::global("fullscreen", "F11"),
];

impl Config {
    pub fn validate(&self) -> Result<()> {
        let e = &self.editor;
        if !(1..=16).contains(&e.tab_width) {
            bail!("editor.tab_width: {} is outside 1..=16", e.tab_width);
        }
        if e.margin > 1000 {
            bail!("editor.margin: {} is outside 0..=1000", e.margin);
        }
        if !(1..=4096).contains(&e.max_file_mb) {
            bail!("editor.max_file_mb: {} is outside 1..=4096", e.max_file_mb);
        }
        for (name, l) in &self.languages {
            if name.to_lowercase() != *name {
                bail!("languages.{name}: names are lowercase");
            }
            if let Some(w) = l.tab_width
                && !(1..=16).contains(&w)
            {
                bail!("languages.{name}.tab_width: {w} is outside 1..=16");
            }
        }
        Ok(())
    }

    pub fn language(&self, name: &str) -> Option<&Language> {
        self.languages.get(&name.to_lowercase())
    }
}

pub fn check(text: &str) -> Result<(), rot_core::config::Invalid> {
    let c: Config = rot_core::config::legacy_component_from_layers(&COMPONENT, &[(None, text)])?;
    c.validate().map_err(|e| {
        rot_core::config::Invalid(vec![rot_core::config::Diagnostic {
            file: None,
            key: String::new(),
            message: format!("{e:#}"),
        }])
    })
}

pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_legacy_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}

pub fn set(key: &str, value: &str) -> Result<()> {
    let file = rot_sys::fsutil::xdg_config_home()?.join("rot/editor.toml");
    rot_core::config::set_key(
        &file,
        &format!("editor.{key}"),
        rot_core::config::parse_value(value),
        COMPONENT.schema,
        &check,
    )
}
