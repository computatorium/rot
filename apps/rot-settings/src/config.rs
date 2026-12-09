use anyhow::Result;
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "settings",
        schema: 1,

        migrations: &[|_| {}],
    };

pub const FILE: &str = "settings.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub keys: KeyMap,
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::global("prev-category", "Alt+Up"),
    KeyDef::global("next-category", "Alt+Down"),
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
            &[(None, include_str!("../data/settings.toml"))],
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
