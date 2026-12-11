use rot_core::config::Migrations;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/shell.schema.toml");

pub const MIGRATIONS: Migrations<'static> = &[|t| {
    if let Some(tray) = t.get_mut("tray").and_then(|v| v.as_table_mut()) {
        tray.remove("icon_theme");
        if tray.is_empty() {
            t.remove("tray");
        }
    }
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Module {
    Tags,
    Title,
    Clock,
    Battery,
    Volume,
    Network,
    Bluetooth,

    Tray,
    Taskbar,
    Launcher,
    Power,
    Brightness,
    Media,
    Keyboard,
    Notifications,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub bar: Bar,
    pub clock: Clock,
    pub battery: Battery,
    pub network: Network,
    pub volume: Volume,
    pub notifications: Notifications,
    pub launcher: Launcher,
    pub power: Power,
    pub brightness: Brightness,
    pub osd: Osd,
    pub switcher: Switcher,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Brightness {
    pub step: u8,
    pub floor: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Osd {
    pub timeout: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Switcher {
    pub width: u32,
    pub previews: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Launcher {
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Power {
    pub lock: String,
    pub suspend: String,
    pub reboot: String,
    pub poweroff: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bar {
    pub position: Position,
    pub autohide: bool,
    pub autohide_delay: u32,
    pub floating: bool,
    pub outputs: Vec<String>,
    pub left: Vec<Module>,
    pub center: Vec<Module>,
    pub right: Vec<Module>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Clock {
    pub format: String,

    pub week_start: WeekStart,
}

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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Battery {
    pub warning: u8,
    pub critical: u8,
    pub charge_limit: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Network {
    pub captive_portal: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Volume {
    pub step: u8,
    pub max: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notifications {
    pub max_visible: usize,
    pub width: u32,
    pub output: String,
    pub timeout_low: u32,
    pub timeout_normal: u32,
    pub body_lines: usize,
    pub history: usize,
    pub muted: Vec<String>,
}

impl Config {
    pub fn reconcile(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let mut seen: Vec<Module> = Vec::new();
        for (region, list) in [
            ("left", &mut self.bar.left),
            ("center", &mut self.bar.center),
            ("right", &mut self.bar.right),
        ] {
            list.retain(|m| {
                let fresh = !seen.contains(m);
                if fresh {
                    seen.push(*m);
                } else {
                    notes.push(format!(
                        "bar.{region}: module {m:?} is listed twice; dropped"
                    ));
                }
                fresh
            });
        }
        let b = &mut self.battery;
        if b.critical > b.warning {
            notes.push("battery.critical: above battery.warning; lowered to it".into());
            b.critical = b.warning;
        }
        notes
    }
}
