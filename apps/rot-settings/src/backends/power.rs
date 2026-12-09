//! Power: power-profiles-daemon (profiles) and UPower (battery) over the
//! system bus, on the one D-Bus worker ([`super::bus`]).

use std::collections::HashMap;

use futures_lite::future;
use rot_desktop::abus::{uncached, watch};
use rot_desktop::backend::Reporter;
use rot_ui::Waker;
use zbus::Connection;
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

async fn read_battery(conn: &Connection) -> Result<Option<Battery>, String> {
    let e = |e: zbus::Error| e.to_string();
    let d = uncached(conn, UPOWER, DISPLAY_DEVICE, I_DEVICE)
        .await
        .map_err(e)?;
    if !d.get_property::<bool>("IsPresent").await.map_err(e)? {
        return Ok(None);
    }
    let state = BatteryState::from_upower(d.get_property("State").await.map_err(e)?);
    let key = if state == BatteryState::Charging {
        "TimeToFull"
    } else {
        "TimeToEmpty"
    };
    let seconds = d
        .get_property::<i64>(key)
        .await
        .ok()
        .and_then(|s| u64::try_from(s).ok())
        .filter(|s| *s > 0);
    let pct: f64 = d.get_property("Percentage").await.map_err(e)?;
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

/// The Power page's two feeds on the shared system-bus connection.
pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    let profiles = async {
        let mut rep = Reporter::new("rot-settings", "power profiles");
        watch(
            conn,
            &mut rep,
            PPD,
            vec![rule(PPD, None)?],
            async |c: &Connection| read_profiles(c).await,
            |p| {
                waker.send(Update::Profiles(
                    p.ok_or_else(|| "power-profiles-daemon is not running".to_string()),
                ))
            },
        )
        .await
    };
    let battery = async {
        let mut rep = Reporter::new("rot-settings", "battery");
        watch(
            conn,
            &mut rep,
            UPOWER,
            vec![rule(UPOWER, Some(DISPLAY_DEVICE))?],
            async |c: &Connection| read_battery(c).await,
            |b| waker.send(Update::Battery(b.flatten())),
        )
        .await
    };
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

    struct FakePpd(std::sync::Mutex<String>);

    #[zbus::interface(name = "net.hadess.PowerProfiles")]
    impl FakePpd {
        #[zbus(property)]
        fn profiles(&self) -> Vec<HashMap<String, OwnedValue>> {
            vec![profile("power-saver"), profile("balanced")]
        }
        #[zbus(property)]
        fn active_profile(&self) -> String {
            self.0.lock().unwrap().clone()
        }
        #[zbus(property)]
        fn set_active_profile(&self, p: String) {
            *self.0.lock().unwrap() = p;
        }
        #[zbus(property)]
        fn performance_degraded(&self) -> String {
            String::new()
        }
    }

    struct FakeUpower;

    #[zbus::interface(name = "org.freedesktop.UPower.Device")]
    impl FakeUpower {
        #[zbus(property)]
        fn is_present(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn state(&self) -> u32 {
            2
        }
        #[zbus(property)]
        fn percentage(&self) -> f64 {
            81.6
        }
        #[zbus(property)]
        fn time_to_empty(&self) -> i64 {
            7500
        }
    }

    /// The async readers and the action, against fake services on a
    /// private bus (never the real system bus).
    #[test]
    fn profiles_and_battery_are_read_and_set_over_a_private_bus() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let Ok(mut daemon) = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let mut addr = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut addr)
            .unwrap();
        let addr = addr.trim().to_string();
        let r = async_io::block_on(async {
            let build = |b: zbus::connection::Builder<'static>| b.internal_executor(false);
            let ppd = build(zbus::connection::Builder::address(addr.as_str()).unwrap())
                .serve_at(PPD_PATH, FakePpd(std::sync::Mutex::new("balanced".into())))
                .unwrap()
                .name(PPD)
                .unwrap()
                .build()
                .await
                .unwrap();
            let up = build(zbus::connection::Builder::address(addr.as_str()).unwrap())
                .serve_at(DISPLAY_DEVICE, FakeUpower)
                .unwrap()
                .name(UPOWER)
                .unwrap()
                .build()
                .await
                .unwrap();
            let me = build(zbus::connection::Builder::address(addr.as_str()).unwrap())
                .build()
                .await
                .unwrap();
            let scenario = async {
                let p = read_profiles(&me).await.unwrap();
                assert_eq!(p.available, ["power-saver", "balanced"]);
                assert_eq!((p.active.as_str(), p.degraded), ("balanced", None));
                let b = read_battery(&me).await.unwrap().unwrap();
                assert_eq!(
                    (b.percent, b.state, b.seconds),
                    (82, BatteryState::Discharging, Some(7500))
                );
                act(&me, &Op::Profile("power-saver".into())).await.unwrap();
                assert_eq!(read_profiles(&me).await.unwrap().active, "power-saver");
                Ok::<(), String>(())
            };
            future::or(
                scenario,
                future::or(
                    rot_desktop::abus::drive(&ppd),
                    future::or(rot_desktop::abus::drive(&up), rot_desktop::abus::drive(&me)),
                ),
            )
            .await
        });
        let _ = daemon.kill();
        let _ = daemon.wait();
        r.unwrap();
    }
}
