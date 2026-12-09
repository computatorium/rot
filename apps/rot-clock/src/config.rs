//! `clock.toml` (see `data/clock.toml` for the documented defaults).

use anyhow::{Result, bail};
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::Component<'static> = rot_core::config::Component {
    name: "clock",
    schema: 1,
    // 0 → 1: files without a `schema` key.
    migrations: &[|_| {}],
};

/// The file name the configuration watch reports.
pub const FILE: &str = "clock.toml";

pub const PAGES: [&str; 4] = ["world", "alarms", "timers", "stopwatch"];
pub const FORMATS: [&str; 3] = ["locale", "24h", "12h"];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub clock: Clock,
    /// Command → chord; the standard commands plus [`KEYS`].
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Clock {
    pub page: String,
    pub seconds: bool,
    pub format: String,
    pub sound: String,
    pub ring_minutes: u32,
    pub snooze_minutes: u32,
    pub wake_system: bool,
}

impl Default for Clock {
    fn default() -> Self {
        Clock {
            page: "world".into(),
            seconds: false,
            format: "locale".into(),
            sound: "/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga".into(),
            ring_minutes: 5,
            snooze_minutes: 10,
            wake_system: false,
        }
    }
}

/// Clock's own commands next to the standard ones (`rot_ui::STANDARD_KEYS`).
/// Keys a focused widget may want (Space on a button, `l` in a text field,
/// Delete in a text field) are focus-scoped.
pub const KEYS: &[KeyDef] = &[
    KeyDef::global("page.world", "Ctrl+1"),
    KeyDef::global("page.alarms", "Ctrl+2"),
    KeyDef::global("page.timers", "Ctrl+3"),
    KeyDef::global("page.stopwatch", "Ctrl+4"),
    KeyDef::global("new", "Ctrl+N"),
    KeyDef::global("toggle", "Ctrl+E"),
    KeyDef::global("reset", "Ctrl+R"),
    KeyDef::focused("delete", "Delete"),
    KeyDef::focused("start_stop", "Space"),
    KeyDef::focused("lap", "l"),
    KeyDef::focused("move_up", "Alt+Up"),
    KeyDef::focused("move_down", "Alt+Down"),
];

/// How times are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeFormat {
    #[default]
    Locale,
    H24,
    H12,
}

impl TimeFormat {
    /// Whether this format uses AM and PM.
    pub fn hour12(self) -> bool {
        match self {
            TimeFormat::Locale => !rot_core::locale::uses_24h(),
            TimeFormat::H24 => false,
            TimeFormat::H12 => true,
        }
    }

    /// The toolkit's name for the same choice (time fields).
    pub fn widget(self) -> rot_ui::Clock {
        match self {
            TimeFormat::Locale => rot_ui::Clock::Locale,
            TimeFormat::H24 => rot_ui::Clock::H24,
            TimeFormat::H12 => rot_ui::Clock::H12,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let c = &self.clock;
        if !PAGES.contains(&c.page.as_str()) {
            bail!(
                "clock.page: {:?} is not one of {}",
                c.page,
                PAGES.join(", ")
            );
        }
        if !FORMATS.contains(&c.format.as_str()) {
            bail!(
                "clock.format: {:?} is not one of {}",
                c.format,
                FORMATS.join(", ")
            );
        }
        for (key, v) in [
            ("ring_minutes", c.ring_minutes),
            ("snooze_minutes", c.snooze_minutes),
        ] {
            if !(1..=60).contains(&v) {
                bail!("clock.{key}: {v} is outside 1..=60");
            }
        }
        Ok(())
    }

    pub fn time_format(&self) -> TimeFormat {
        match self.clock.format.as_str() {
            "24h" => TimeFormat::H24,
            "12h" => TimeFormat::H12,
            _ => TimeFormat::Locale,
        }
    }
}

/// Parse and check the complete text of a `clock.toml` layer (what
/// `set_key` validates before it replaces the file).
pub fn check(text: &str) -> Result<(), rot_core::config::Invalid> {
    let c: Config = rot_core::config::component_from_layers(&COMPONENT, &[(None, text)])?;
    c.validate().map_err(|e| {
        rot_core::config::Invalid(vec![rot_core::config::Diagnostic {
            file: None,
            key: String::new(),
            message: format!("{e:#}"),
        }])
    })
}

/// Load `/etc/rot/clock.toml` and `~/.config/rot/clock.toml` over the
/// built-in defaults.
pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}

/// Write one `[clock]` key to `~/.config/rot/clock.toml`; the watch then
/// reloads it like any external edit.
pub fn set(key: &str, value: &str) -> Result<()> {
    let file = rot_sys::fsutil::xdg_config_home()?.join("rot/clock.toml");
    rot_core::config::set_key(&file, &format!("clock.{key}"), value, &check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_defaults_equal_compiled_defaults() {
        let c: Config = rot_core::config::component_from_layers(
            &COMPONENT,
            &[(None, include_str!("../data/clock.toml"))],
        )
        .unwrap();
        assert_eq!(c, Config::default());
        c.validate().unwrap();
        assert!(c.keys.bindings(KEYS).1.is_empty());
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let r: Result<Config, _> =
            rot_core::config::component_from_layers(&COMPONENT, &[(None, "[clock]\nring = 3\n")]);
        assert!(r.is_err());
        assert!(check("[clock]\nring_minutes = 0\n").is_err());
        assert!(check("[clock]\nformat = \"13h\"\n").is_err());
        assert!(check("[clock]\npage = \"alarms\"\n").is_ok());
    }

    #[test]
    fn formats_map_to_hour_cycles() {
        let mut c = Config::default();
        c.clock.format = "12h".into();
        assert!(c.time_format().hour12());
        c.clock.format = "24h".into();
        assert!(!c.time_format().hour12());
    }
}
