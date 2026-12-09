//! `explorer.toml` (see `data/explorer.toml` for the documented defaults).

use anyhow::{Result, bail};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "explorer",
    schema: 1,
    // 0 → 1: files without a `schema` key.
    migrations: &[|_| {}],
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub explorer: Explorer,
    pub keys: Keys,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Explorer {
    pub show_hidden: bool,
    pub sort: String,
    pub sort_desc: bool,
    pub folders_first: bool,
    pub single_click: bool,
    pub terminal: String,
}

impl Default for Explorer {
    fn default() -> Self {
        Explorer {
            show_hidden: false,
            sort: "name".into(),
            sort_desc: false,
            folders_first: true,
            single_click: false,
            terminal: "foot".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Keys {
    pub quit: String,
    pub back: String,
    pub forward: String,
    pub up: String,
    pub home: String,
    pub location: String,
    pub hidden: String,
    pub refresh: String,
    pub copy: String,
    pub cut: String,
    pub paste: String,
    pub rename: String,
    pub new_folder: String,
    pub trash: String,
    pub delete: String,
    pub properties: String,
    pub terminal: String,
    pub bookmark: String,
}

impl Default for Keys {
    fn default() -> Self {
        let s = |x: &str| x.to_string();
        Keys {
            quit: s("Ctrl+Q"),
            back: s("Alt+Left"),
            forward: s("Alt+Right"),
            up: s("Alt+Up"),
            home: s("Alt+Home"),
            location: s("Ctrl+L"),
            hidden: s("Ctrl+H"),
            refresh: s("F5"),
            copy: s("Ctrl+C"),
            cut: s("Ctrl+X"),
            paste: s("Ctrl+V"),
            rename: s("F2"),
            new_folder: s("Ctrl+Shift+N"),
            trash: s("Delete"),
            delete: s("Shift+Delete"),
            properties: s("Alt+Return"),
            terminal: s("F4"),
            bookmark: s("Ctrl+D"),
        }
    }
}

pub const SORTS: [&str; 4] = ["name", "size", "modified", "type"];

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
        if e.terminal.trim().is_empty() || e.terminal.contains(char::is_whitespace) {
            bail!("explorer.terminal: give one program name or path (Explorer adds the arguments)");
        }
        Ok(())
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
    fn shipped_defaults_equal_compiled_defaults() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, include_str!("../data/explorer.toml"))],
        )
        .unwrap();
        assert_eq!(c, Config::default());
        c.validate().unwrap();
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let r: Result<Config, _> = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[explorer]\nhidden = true\n")],
        );
        assert!(r.is_err());
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[explorer]\nsort = \"colour\"\n")],
        )
        .unwrap();
        assert!(c.validate().is_err());
    }
}
