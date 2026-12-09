//! `shell.toml` (see `data/shell.toml` for the documented defaults).

use anyhow::{Result, bail};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "shell",
    schema: 2,
    // 0 → 1: files without a `schema` key. 1 → 2: `tray.icon_theme`
    // became `rot.toml [appearance] icon_theme`, shared by every program.
    migrations: &[
        |_| {},
        |t| {
            if let Some(tray) = t.get_mut("tray").and_then(|v| v.as_table_mut()) {
                tray.remove("icon_theme");
                if tray.is_empty() {
                    t.remove("tray");
                }
            }
        },
    ],
};

/// A bar module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Module {
    Tags,
    Title,
    Clock,
    Battery,
    Volume,
    Network,
    /// StatusNotifierItem icons.
    Tray,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub bar: Bar,
    pub clock: Clock,
    pub battery: Battery,
    pub volume: Volume,
    pub notifications: Notifications,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bar {
    pub left: Vec<Module>,
    pub center: Vec<Module>,
    pub right: Vec<Module>,
}

impl Default for Bar {
    fn default() -> Self {
        Bar {
            left: vec![Module::Tags, Module::Title],
            center: vec![Module::Clock],
            right: vec![
                Module::Tray,
                Module::Volume,
                Module::Network,
                Module::Battery,
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Clock {
    pub format: String,
    /// First column of the calendar popup (a click on the clock).
    pub week_start: WeekStart,
}

/// First day of the week in the calendar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
    Saturday,
}

impl WeekStart {
    pub fn weekday(self) -> rot_core::locale::Weekday {
        use rot_core::locale::Weekday;
        match self {
            WeekStart::Monday => Weekday::Monday,
            WeekStart::Sunday => Weekday::Sunday,
            WeekStart::Saturday => Weekday::Saturday,
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Clock {
            format: "%a %d %b  %H:%M".into(),
            week_start: WeekStart::Monday,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Battery {
    pub warning: u8,
    pub critical: u8,
}

impl Default for Battery {
    fn default() -> Self {
        Battery {
            warning: 20,
            critical: 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Volume {
    pub step: u8,
    pub max: u16,
}

impl Default for Volume {
    fn default() -> Self {
        Volume { step: 2, max: 150 }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notifications {
    pub max_visible: usize,
    pub width: u32,
    pub output: String,
    pub timeout_low: u32,
    pub timeout_normal: u32,
    pub body_lines: usize,
    pub history: usize,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications {
            max_visible: 4,
            width: 360,
            output: "focused".into(),
            timeout_low: 5,
            timeout_normal: 8,
            body_lines: 5,
            history: 100,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let mut seen = Vec::new();
        for (region, list) in [
            ("left", &self.bar.left),
            ("center", &self.bar.center),
            ("right", &self.bar.right),
        ] {
            for m in list {
                if seen.contains(m) {
                    bail!("bar.{region}: module {m:?} is listed twice");
                }
                seen.push(*m);
            }
        }
        let c = &self.clock.format;
        if c.is_empty() || c.len() > 128 || c.contains('\0') {
            bail!("clock.format: must be 1..=128 bytes without NUL");
        }
        let b = &self.battery;
        if b.critical > b.warning || b.warning > 100 {
            bail!("battery: needs critical <= warning <= 100");
        }
        let v = &self.volume;
        if !(1..=20).contains(&v.step) {
            bail!("volume.step: {} is outside 1..=20", v.step);
        }
        if !(100..=200).contains(&v.max) {
            bail!("volume.max: {} is outside 100..=200", v.max);
        }
        let n = &self.notifications;
        if !(1..=10).contains(&n.max_visible) {
            bail!(
                "notifications.max_visible: {} is outside 1..=10",
                n.max_visible
            );
        }
        if !(200..=800).contains(&n.width) {
            bail!("notifications.width: {} is outside 200..=800", n.width);
        }
        if n.output.is_empty() {
            bail!("notifications.output: use \"focused\" or an output name");
        }
        for (k, t) in [
            ("timeout_low", n.timeout_low),
            ("timeout_normal", n.timeout_normal),
        ] {
            if !(1..=600).contains(&t) {
                bail!("notifications.{k}: {t} is outside 1..=600 seconds");
            }
        }
        if !(1..=20).contains(&n.body_lines) {
            bail!(
                "notifications.body_lines: {} is outside 1..=20",
                n.body_lines
            );
        }
        if n.history > 10_000 {
            bail!("notifications.history: {} is above 10000", n.history);
        }
        Ok(())
    }
}

/// Load `/etc/rot/shell.toml` and `~/.config/rot/shell.toml` over the
/// built-in defaults.
pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Config {
        rot_core::config::component_from_layers(&COMPONENT, &[(None, s)]).unwrap()
    }

    #[test]
    fn shipped_defaults_equal_compiled_defaults() {
        let c = parse(include_str!("../data/shell.toml"));
        assert_eq!(c, Config::default());
        c.validate().unwrap();
    }

    #[test]
    fn unknown_keys_modules_and_bad_values_are_rejected() {
        let r: Result<Config, _> =
            rot_core::config::component_from_layers(&COMPONENT, &[(None, "[bar]\nlefty = []\n")]);
        assert!(r.is_err());
        let r: Result<Config, _> = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, "[bar]\nleft = [\"weather\"]\n")],
        );
        assert!(r.is_err());
        assert!(
            parse("[bar]\nleft = [\"clock\"]\n")
                .validate()
                .unwrap_err()
                .to_string()
                .contains("twice")
        );
        for bad in [
            "[battery]\nwarning = 5\ncritical = 9\n",
            "[volume]\nstep = 0\n",
            "[notifications]\nmax_visible = 0\n",
            "[notifications]\nwidth = 50\n",
            "[notifications]\ntimeout_normal = 0\n",
            "[clock]\nformat = \"\"\n",
        ] {
            assert!(parse(bad).validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn the_old_tray_icon_theme_is_dropped() {
        let c = parse("schema = 1\n[tray]\nicon_theme = \"Papirus\"\n");
        assert_eq!(c, Config::default());
    }

    #[test]
    fn modules_can_be_reordered_and_removed() {
        let c = parse("[bar]\nleft = [\"title\"]\ncenter = []\nright = [\"clock\", \"tags\"]\n");
        c.validate().unwrap();
        assert_eq!(c.bar.right, vec![Module::Clock, Module::Tags]);
    }
}
