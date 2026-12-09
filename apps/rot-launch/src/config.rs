use anyhow::{Result, bail};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "launch",
        schema: 2,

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

pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_legacy_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}
