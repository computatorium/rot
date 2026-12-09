//! `monitor.toml` (see `data/monitor.toml` for the documented defaults).

use anyhow::{Result, bail};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "monitor",
    schema: 1,
    // 0 → 1: files without a `schema` key.
    migrations: &[|_| {}],
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub monitor: Monitor,
    pub processes: Processes,
    pub logs: Logs,
    pub keys: Keys,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Monitor {
    pub tab: String,
    pub refresh_secs: u64,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor {
            tab: "processes".into(),
            refresh_secs: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Processes {
    pub tree: bool,
    pub pss: bool,
}

impl Default for Processes {
    fn default() -> Self {
        Processes {
            tree: false,
            pss: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Logs {
    pub buffer: usize,
    pub initial_lines: usize,
}

impl Default for Logs {
    fn default() -> Self {
        Logs {
            buffer: 20_000,
            initial_lines: 500,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Keys {
    pub quit: String,
    pub find: String,
    pub refresh: String,
    pub copy: String,
    pub processes: String,
    pub resources: String,
    pub services: String,
    pub logs: String,
}

impl Default for Keys {
    fn default() -> Self {
        Keys {
            quit: "Ctrl+Q".into(),
            find: "Ctrl+F".into(),
            refresh: "F5".into(),
            copy: "Ctrl+C".into(),
            processes: "Ctrl+1".into(),
            resources: "Ctrl+2".into(),
            services: "Ctrl+3".into(),
            logs: "Ctrl+4".into(),
        }
    }
}

pub const TABS: [&str; 4] = ["processes", "resources", "services", "logs"];

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !TABS.contains(&self.monitor.tab.as_str()) {
            bail!(
                "monitor.tab: {:?} is not one of {}",
                self.monitor.tab,
                TABS.join(", ")
            );
        }
        if !(1..=60).contains(&self.monitor.refresh_secs) {
            bail!(
                "monitor.refresh_secs: {} is outside 1..=60",
                self.monitor.refresh_secs
            );
        }
        let l = &self.logs;
        if !(100..=1_000_000).contains(&l.buffer) {
            bail!("logs.buffer: {} is outside 100..=1000000", l.buffer);
        }
        if l.initial_lines > l.buffer {
            bail!("logs.initial_lines is larger than logs.buffer");
        }
        Ok(())
    }
}

/// Load `/etc/rot/monitor.toml` and `~/.config/rot/monitor.toml` over the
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
            &[(None, include_str!("../data/monitor.toml"))],
        )
        .unwrap();
        assert_eq!(c, Config::default());
        c.validate().unwrap();
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let r: Result<Config, _> = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[monitor]\nrefresh = 3\n")],
        );
        assert!(r.is_err());
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[monitor]\nrefresh_secs = 0\n")],
        )
        .unwrap();
        assert!(c.validate().is_err());
    }
}
