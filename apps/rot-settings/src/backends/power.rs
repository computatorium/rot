//! Power: power-profiles-daemon (profiles) and UPower (battery) over the
//! system bus, through the shared D-Bus supervisor.

use std::collections::HashMap;
use std::thread;

use rot_desktop::backend::{dbus_backend, supervise, uncached};
use rot_ui::Waker;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use crate::live::{Op, Update};

// The `net.hadess` name is served by every power-profiles-daemon release;
// newer ones also answer on org.freedesktop.UPower.PowerProfiles.
const PPD: &str = "net.hadess.PowerProfiles";
const PPD_PATH: &str = "/net/hadess/PowerProfiles";
const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const I_DEVICE: &str = "org.freedesktop.UPower.Device";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profiles {
    /// In the daemon's order, e.g. `power-saver`, `balanced`, `performance`.
    pub available: Vec<String>,
    pub active: String,
    /// Why performance is throttled, when it is ("lap-detected", …).
    pub degraded: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub state: BatteryState,
    /// Seconds until empty or full, when UPower knows.
    pub seconds: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    Idle,
}

impl BatteryState {
    /// `UPowerDeviceState`.
    pub fn from_upower(s: u32) -> BatteryState {
        match s {
            1 | 5 => BatteryState::Charging,
            2 | 6 => BatteryState::Discharging,
            4 => BatteryState::Full,
            _ => BatteryState::Idle,
        }
    }
}

/// "Charging", "Discharging, 2 h 5 min left", …
pub fn battery_text(b: &Battery) -> String {
    let when = |s: u64, what: &str| {
        let (h, m) = (s / 3600, (s % 3600) / 60);
        match (h, m) {
            (0, 0) => String::new(),
            (0, m) => format!(", {m} min {what}"),
            (h, m) => format!(", {h} h {m} min {what}"),
        }
    };
    let state = match b.state {
        BatteryState::Charging => "Charging",
        BatteryState::Discharging => "Discharging",
        BatteryState::Full => "Fully charged",
        BatteryState::Idle => "Not charging",
    };
    let extra = match (b.state, b.seconds) {
        (BatteryState::Charging, Some(s)) => when(s, "to full"),
        (BatteryState::Discharging, Some(s)) => when(s, "left"),
        _ => String::new(),
    };
    format!("{}%, {state}{extra}", b.percent)
}

/// A profile's label.
pub fn profile_label(p: &str) -> String {
    match p {
        "performance" => "Performance".into(),
        "balanced" => "Balanced".into(),
        "power-saver" => "Power saver".into(),
        other => other.to_string(),
    }
}

/// `Profiles` property → names, in order.
pub fn profile_names(list: &[HashMap<String, OwnedValue>]) -> Vec<String> {
    list.iter()
        .filter_map(|m| String::try_from(m.get("Profile")?.try_clone().ok()?).ok())
        .collect()
}

fn read_profiles(conn: &Connection) -> Result<Profiles, String> {
    let p = uncached(conn, PPD, PPD_PATH, PPD).map_err(|e| e.to_string())?;
    let list: Vec<HashMap<String, OwnedValue>> =
        p.get_property("Profiles").map_err(|e| e.to_string())?;
    let degraded = p
        .get_property::<String>("PerformanceDegraded")
        .ok()
        .filter(|s| !s.is_empty());
    Ok(Profiles {
        available: profile_names(&list),
        active: p.get_property("ActiveProfile").map_err(|e| e.to_string())?,
        degraded,
    })
}

fn read_battery(conn: &Connection) -> Result<Option<Battery>, String> {
    let d = uncached(conn, UPOWER, DISPLAY_DEVICE, I_DEVICE).map_err(|e| e.to_string())?;
    let e = |e: zbus::Error| e.to_string();
    if !d.get_property::<bool>("IsPresent").map_err(e)? {
        return Ok(None);
    }
    let state = BatteryState::from_upower(d.get_property("State").map_err(e)?);
    let key = if state == BatteryState::Charging {
        "TimeToFull"
    } else {
        "TimeToEmpty"
    };
    let seconds = d
        .get_property::<i64>(key)
        .ok()
        .and_then(|s| u64::try_from(s).ok())
        .filter(|s| *s > 0);
    let pct: f64 = d.get_property("Percentage").map_err(e)?;
    Ok(Some(Battery {
        percent: pct.round().clamp(0.0, 100.0) as u8,
        state,
        seconds,
    }))
}

fn rule(
    sender: &'static str,
    path: Option<&'static str>,
) -> Result<zbus::MatchRule<'static>, String> {
    let b = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(sender)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .map_err(|e| e.to_string())?;
    Ok(match path {
        Some(p) => b.path(p).map_err(|e| e.to_string())?.build(),
        None => b.build(),
    })
}

pub fn spawn(waker: Waker) {
    let w = waker.clone();
    thread::spawn(move || {
        let hide = || {
            w.send(Update::Profiles(Err(
                "power-profiles-daemon is not running".into(),
            )))
        };
        supervise("rot-settings", "power profiles", hide, |rep| {
            dbus_backend(rep, PPD, rule(PPD, None)?, read_profiles, |p| {
                w.send(Update::Profiles(p.ok_or_else(|| {
                    "power-profiles-daemon is not running".to_string()
                })))
            })
        });
    });
    thread::spawn(move || {
        let hide = || waker.send(Update::Battery(None));
        supervise("rot-settings", "battery", hide, |rep| {
            dbus_backend(
                rep,
                UPOWER,
                rule(UPOWER, Some(DISPLAY_DEVICE))?,
                read_battery,
                |b| waker.send(Update::Battery(b.flatten())),
            )
        });
    });
}

pub fn act(op: &Op) -> Result<(), String> {
    let Op::Profile(name) = op else {
        return Ok(());
    };
    let conn = Connection::system().map_err(|e| format!("system bus unavailable ({e})"))?;
    let p =
        uncached(&conn, PPD, PPD_PATH, PPD).map_err(|e| format!("power-profiles-daemon: {e}"))?;
    p.set_property("ActiveProfile", name.as_str())
        .map_err(|e| format!("power-profiles-daemon: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> HashMap<String, OwnedValue> {
        HashMap::from([
            (
                "Profile".to_string(),
                OwnedValue::try_from(zbus::zvariant::Value::from(name)).unwrap(),
            ),
            (
                "Driver".to_string(),
                OwnedValue::try_from(zbus::zvariant::Value::from("placeholder")).unwrap(),
            ),
        ])
    }

    #[test]
    fn profile_names_come_in_daemon_order() {
        let l = [
            profile("power-saver"),
            profile("balanced"),
            profile("performance"),
        ];
        assert_eq!(
            profile_names(&l),
            ["power-saver", "balanced", "performance"]
        );
        assert_eq!(profile_label("power-saver"), "Power saver");
        assert_eq!(profile_label("custom"), "custom");
    }

    #[test]
    fn battery_summary_text() {
        let b = |state, seconds| Battery {
            percent: 82,
            state,
            seconds,
        };
        assert_eq!(
            battery_text(&b(BatteryState::Discharging, Some(7500))),
            "82%, Discharging, 2 h 5 min left"
        );
        assert_eq!(
            battery_text(&b(BatteryState::Charging, Some(1800))),
            "82%, Charging, 30 min to full"
        );
        assert_eq!(
            battery_text(&b(BatteryState::Full, None)),
            "82%, Fully charged"
        );
        assert_eq!(BatteryState::from_upower(1), BatteryState::Charging);
        assert_eq!(BatteryState::from_upower(2), BatteryState::Discharging);
        assert_eq!(BatteryState::from_upower(0), BatteryState::Idle);
    }
}
