use anyhow::Result;
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "software",
        schema: 1,

        migrations: &[|_| {}],
    };

pub const FILE: &str = "software.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub keys: KeyMap,
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::global("view.groups", "Ctrl+1"),
    KeyDef::global("view.search", "Ctrl+2"),
    KeyDef::global("view.installed", "Ctrl+3"),
    KeyDef::global("view.updates", "Ctrl+4"),
];

pub fn load() -> Result<Config> {
    rot_core::config::load_legacy_component(&COMPONENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_defaults_bind_cleanly() {
        let c: Config = rot_core::config::legacy_component_from_layers(
            &COMPONENT,
            &[(None, include_str!("../data/software.toml"))],
        )
        .unwrap();
        let (_, errors) = c.keys.bindings(KEYS);
        assert!(errors.is_empty(), "{errors:?}");
        let r: Result<Config, _> = rot_core::config::legacy_component_from_layers(
            &COMPONENT,
            &[(None, "[view]\nx = 1\n")],
        );
        assert!(r.is_err());
    }
}
