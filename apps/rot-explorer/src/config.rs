//! `explorer.toml` (see `data/explorer.toml` for the documented defaults).

use anyhow::{Result, bail};
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "explorer",
    schema: 2,
    // 0 → 1: files without a `schema` key. 1 → 2: `explorer.terminal`
    // became the Default-applications "Terminal" role (`rot.toml
    // [desktop] terminal`).
    migrations: &[
        |_| {},
        |t| {
            if let Some(e) = t.get_mut("explorer").and_then(|e| e.as_table_mut()) {
                e.remove("terminal");
            }
        },
    ],
};

/// The file name the configuration watch reports.
pub const FILE: &str = "explorer.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub explorer: Explorer,
    /// Command → chord; the standard commands plus [`KEYS`].
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Explorer {
    pub show_hidden: bool,
    pub sort: String,
    pub sort_desc: bool,
    pub folders_first: bool,
    pub single_click: bool,
    /// `list` (details table) or `icons` (icon grid).
    pub view: String,
}

impl Default for Explorer {
    fn default() -> Self {
        Explorer {
            show_hidden: false,
            sort: "name".into(),
            sort_desc: false,
            folders_first: true,
            single_click: false,
            view: "list".into(),
        }
    }
}

/// Explorer's own commands next to the standard ones. The commands that
/// act on the selection are focus-scoped so a text field keeps its own
/// Delete.
pub const KEYS: &[KeyDef] = &[
    KeyDef::global("back", "Alt+Left"),
    KeyDef::global("forward", "Alt+Right"),
    KeyDef::global("up", "Alt+Up"),
    KeyDef::global("home", "Alt+Home"),
    KeyDef::global("location", "Ctrl+L"),
    KeyDef::global("hidden", "Ctrl+H"),
    KeyDef::global("new_folder", "Ctrl+Shift+N"),
    KeyDef::global("properties", "Alt+Return"),
    KeyDef::global("terminal", "F4"),
    KeyDef::global("bookmark", "Ctrl+D"),
    KeyDef::global("view.list", "Ctrl+1"),
    KeyDef::global("view.icons", "Ctrl+2"),
    KeyDef::focused("trash", "Delete"),
    KeyDef::focused("delete", "Shift+Delete"),
];

pub const SORTS: [&str; 4] = ["name", "size", "modified", "type"];
pub const VIEWS: [&str; 2] = ["list", "icons"];

impl Config {
    pub fn validate(&self) -> Result<()> {
        let e = &self.explorer;
        if !SORTS.contains(&e.sort.as_str()) {
            bail!(
                "explorer.sort: {:?} is not one of {}",
                e.sort,
                SORTS.join(", ")
            );
        }
        if !VIEWS.contains(&e.view.as_str()) {
            bail!(
                "explorer.view: {:?} is not one of {}",
                e.view,
                VIEWS.join(", ")
            );
        }
        Ok(())
    }

    /// The icon grid is the configured view.
    pub fn icons(&self) -> bool {
        self.explorer.view == "icons"
    }

    /// Index of the configured sort column (Name, Size, Modified, Type).
    pub fn sort_column(&self) -> usize {
        SORTS
            .iter()
            .position(|s| *s == self.explorer.sort)
            .unwrap_or(0)
    }
}

/// Load `/etc/rot/explorer.toml` and `~/.config/rot/explorer.toml` over the
/// built-in defaults.
pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_defaults_equal_compiled_defaults_and_bind_cleanly() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, include_str!("../data/explorer.toml"))],
        )
        .unwrap();
        assert_eq!(c, Config::default());
        c.validate().unwrap();
        let (_, errors) = c.keys.bindings(KEYS);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let r: Result<Config, _> = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[explorer]\nhidden = true\n")],
        );
        assert!(r.is_err());
        for bad in ["sort = \"colour\"", "view = \"tree\""] {
            let c: Config = rot_core::config::component_from_layers(
                &COMPONENT,
                &[(None, &format!("[explorer]\n{bad}\n"))],
            )
            .unwrap();
            assert!(c.validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn the_old_terminal_key_is_dropped() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "schema = 1\n[explorer]\nterminal = \"xterm\"\n")],
        )
        .unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn rebinding_keeps_old_key_names_working() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[keys]\nhidden = \"Ctrl+Shift+H\"\nrename = \"\"\n")],
        )
        .unwrap();
        let (b, errors) = c.keys.bindings(KEYS);
        assert!(errors.is_empty());
        assert!(
            b.iter()
                .any(|(n, k, _)| n == "hidden" && k == "Ctrl+Shift+H")
        );
        assert!(!b.iter().any(|(n, _, _)| n == "rename"));
    }
}
