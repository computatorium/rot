//! `settings.toml` (see `data/settings.toml` for the documented defaults).
//! Settings has no preferences of its own beyond its key bindings.

use anyhow::Result;
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "settings",
    schema: 1,
    // 0 → 1: files without a `schema` key.
    migrations: &[|_| {}],
};

/// The file name the configuration watch reports.
pub const FILE: &str = "settings.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Command → chord; the standard commands plus [`KEYS`].
    pub keys: KeyMap,
}

/// Settings' own commands next to the standard ones.
pub const KEYS: &[KeyDef] = &[
    KeyDef::global("prev-category", "Alt+Up"),
    KeyDef::global("next-category", "Alt+Down"),
];

/// Load `/etc/rot/settings.toml` and `~/.config/rot/settings.toml` over the
/// built-in defaults.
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
            &[(None, include_str!("../data/settings.toml"))],
        )
        .unwrap();
        let (_, errors) = c.keys.bindings(KEYS);
        assert!(errors.is_empty(), "{errors:?}");
        let r: Result<Config, _> =
            rot_core::config::component_from_layers(&COMPONENT, &[(None, "[view]\nx = 1\n")]);
        assert!(r.is_err());
    }
}
