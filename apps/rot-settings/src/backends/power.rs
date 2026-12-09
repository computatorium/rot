//! Power: power-profiles-daemon (profiles) and UPower (battery) over the
//! system bus, on the one D-Bus worker ([`super::bus`]).

use std::collections::HashMap;

use futures_lite::future;
use rot_desktop::abus::{uncached, watch};
use rot_desktop::backend::Reporter;
use rot_desktop::upower;
pub use rot_desktop::upower::{Battery, BatteryState};
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use crate::live::{Op, Update};

// The `net.hadess` name is served by every power-profiles-daemon release;
// newer ones also answer on org.freedesktop.UPower.PowerProfiles.
const PPD: &str = "net.hadess.PowerProfiles";
const PPD_PATH: &str = "/net/hadess/PowerProfiles";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profiles {
    /// In the daemon's order, e.g. `power-saver`, `balanced`, `performance`.
    pub available: Vec<String>,
    pub active: String,
    /// Why performance is throttled, when it is ("lap-detected", …).
    pub degraded: Option<String>,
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

async fn read_profiles(conn: &Connection) -> Result<Profiles, String> {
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

fn rule(sender: &'static str) -> Result<zbus::MatchRule<'static>, String> {
    Ok(zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(sender)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .map_err(|e| e.to_string())?
        .build())
}

/// The Power page's two feeds on the shared system-bus connection.
pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    let profiles = async {
        let mut rep = Reporter::new("rot-settings", "power profiles");
        watch(
            conn,
            &mut rep,
            PPD,
            vec![rule(PPD)?],
            async |c: &Connection| read_profiles(c).await,
            |p| {
                waker.send_latest(
                    "profiles",
                    Update::Profiles(
                        p.ok_or_else(|| "power-profiles-daemon is not running".to_string()),
                    ),
                )
            },
        )
        .await
    };
    let battery = upower::watch_battery(conn, "rot-settings", "battery", |b| {
        waker.send_latest("battery", Update::Battery(b))
    });
    future::try_zip(profiles, battery).await.map(|_| ())
}

pub async fn act(conn: &Connection, op: &Op) -> Result<(), String> {
    let Op::Profile(name) = op else {
        return Ok(());
    };
    let p = uncached(conn, PPD, PPD_PATH, PPD)
        .await
        .map_err(|e| format!("power-profiles-daemon: {e}"))?;
    p.set_property("ActiveProfile", name.as_str())
        .await
        .map_err(|e| format!("power-profiles-daemon: {e}"))
}

