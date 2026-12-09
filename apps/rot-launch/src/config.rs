//! `launch.toml` (see `data/launch.toml` for the documented defaults).

use anyhow::{Result, bail};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "launch",
    schema: 2,
    // 0 → 1: files without a `schema` key. 1 → 2: `launcher.terminal`
    // became the Default-applications "Terminal" role (`rot.toml
    // [desktop] terminal`).
    migrations: &[
        |_| {},
        |t| {
            if let Some(l) = t.get_mut("launcher").and_then(|l| l.as_table_mut()) {
                l.remove("terminal");
            }
        },
    ],
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub launcher: Launcher,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Launcher {
    pub rows: usize,
    pub history_size: usize,
    pub width_fraction: f32,
    pub min_width: u32,
    pub max_width: u32,
}

impl Default for Launcher {
    fn default() -> Self {
        Launcher {
            rows: 8,
            history_size: 200,
            width_fraction: 0.4,
            min_width: 360,
            max_width: 760,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let l = &self.launcher;
        if !(1..=50).contains(&l.rows) {
            bail!("launcher.rows: {} is outside 1..=50", l.rows);
        }
        if !(0.1..=1.0).contains(&l.width_fraction) {
            bail!(
                "launcher.width_fraction: {} is outside 0.1..=1.0",
                l.width_fraction
            );
        }
        if l.min_width > l.max_width {
            bail!("launcher.min_width is larger than launcher.max_width");
        }
        Ok(())
    }
}

/// Load `/etc/rot/launch.toml` and `~/.config/rot/launch.toml` over the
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
            &[(None, include_str!("../data/launch.toml"))],
        )
        .unwrap();
        assert_eq!(c, Config::default());
        c.validate().unwrap();
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let r: Result<Config, _> = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[launcher]\nrowz = 3\n")],
        );
        assert!(r.is_err());
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[launcher]\nrows = 0\n")],
        )
        .unwrap();
        assert!(c.validate().is_err());
    }

    #[test]
    fn the_old_terminal_key_is_dropped() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "schema = 1\n[launcher]\nterminal = [\"xterm\"]\n")],
        )
        .unwrap();
        assert_eq!(c, Config::default());
    }
}
