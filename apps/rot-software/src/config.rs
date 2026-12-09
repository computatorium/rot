//! `software.toml` (see `data/software.toml` for the documented defaults).

use anyhow::Result;
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "software",
    schema: 1,
    // 0 → 1: files without a `schema` key.
    migrations: &[|_| {}],
};

/// The file name the configuration watch reports.
pub const FILE: &str = "software.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Command → chord; the standard commands plus [`KEYS`].
    pub keys: KeyMap,
}

/// Software's own commands next to the standard ones.
pub const KEYS: &[KeyDef] = &[
    KeyDef::global("view.groups", "Ctrl+1"),
    KeyDef::global("view.search", "Ctrl+2"),
    KeyDef::global("view.installed", "Ctrl+3"),
    KeyDef::global("view.updates", "Ctrl+4"),
];

/// Load `/etc/rot/software.toml` and `~/.config/rot/software.toml` over
/// the built-in defaults.
pub fn load() -> Result<Config> {
    rot_core::config::load_component(&COMPONENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_defaults_bind_cleanly() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, include_str!("../data/software.toml"))],
        )
        .unwrap();
        let (_, errors) = c.keys.bindings(KEYS);
        assert!(errors.is_empty(), "{errors:?}");
        let r: Result<Config, _> =
            rot_core::config::component_from_layers(&COMPONENT, &[(None, "[view]\nx = 1\n")]);
        assert!(r.is_err());
    }
}
