use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::OwnedValue;

use crate::abus::{block_on_bus, uncached};
use crate::upower::{self, Battery, BatteryState};

pub const PPD: &str = "net.hadess.PowerProfiles";
const PPD_PATH: &str = "/net/hadess/PowerProfiles";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Profiles {
    pub available: Vec<String>,
    pub active: String,
    pub degraded: Option<String>,
}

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

pub fn profile_label(p: &str) -> String {
    match p {
        "performance" => "Performance".into(),
        "balanced" => "Balanced".into(),
        "power-saver" => "Power saver".into(),
        other => other.to_string(),
    }
}

pub fn profile_names(list: &[HashMap<String, OwnedValue>]) -> Vec<String> {
    list.iter()
        .filter_map(|m| String::try_from(m.get("Profile")?.try_clone().ok()?).ok())
        .collect()
}

pub async fn read_profiles(conn: &Connection) -> Result<Profiles, String> {
    let e = |e: zbus::Error| e.to_string();
    let p = uncached(conn, PPD, PPD_PATH, PPD).await.map_err(e)?;
    let list: Vec<HashMap<String, OwnedValue>> = p.get_property("Profiles").await.map_err(e)?;
    let degraded = p
        .get_property::<String>("PerformanceDegraded")
        .await
        .ok()
        .filter(|s| !s.is_empty());
    Ok(Profiles {
        available: profile_names(&list),
        active: p.get_property("ActiveProfile").await.map_err(e)?,
        degraded,
    })
}

pub async fn set_profile(conn: &Connection, name: &str) -> Result<(), String> {
    let p = uncached(conn, PPD, PPD_PATH, PPD)
        .await
        .map_err(|e| format!("power-profiles-daemon: {e}"))?;
    p.set_property("ActiveProfile", name)
        .await
        .map_err(|e| format!("power-profiles-daemon: {e}"))
}

pub fn rule(sender: &'static str) -> Result<zbus::MatchRule<'static>, String> {
    Ok(zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(sender)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .map_err(|e| e.to_string())?
        .build())
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Overview {
    pub profiles: Option<Profiles>,
    pub profiles_error: Option<String>,
    pub battery: Option<BatteryView>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct BatteryView {
    pub percent: u8,
    pub state: &'static str,
    pub seconds: Option<u64>,
    pub text: String,
}

fn state_name(s: BatteryState) -> &'static str {
    match s {
        BatteryState::Charging => "charging",
        BatteryState::Discharging => "discharging",
        BatteryState::Full => "full",
        BatteryState::Idle => "idle",
    }
}

pub fn overview() -> Result<Overview, String> {
    block_on_bus(true, async |conn| {
        let battery = upower::read(conn)
            .await
            .map_err(|e| format!("UPower: {e}"))?
            .map(|b| BatteryView {
                percent: b.percent,
                state: state_name(b.state),
                seconds: b.seconds,
                text: battery_text(&b),
            });
        let (profiles, profiles_error) = match read_profiles(conn).await {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        Ok(Overview {
            profiles,
            profiles_error,
            battery,
        })
    })
}

pub fn set_profile_now(name: &str) -> Result<(), String> {
    block_on_bus(true, async |conn| set_profile(conn, name).await)
}
