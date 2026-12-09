//! UPower's display device (the combined battery) on a shared system-bus
//! connection, signal-driven through [`crate::abus::watch`] (rot-shell's
//! battery module, Settings' Power page).

use zbus::Connection;

use crate::abus::{uncached, watch};
use crate::backend::Reporter;

pub const UPOWER: &str = "org.freedesktop.UPower";
pub const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const I_DEVICE: &str = "org.freedesktop.UPower.Device";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub state: BatteryState,
    /// Seconds until empty (discharging) or full (charging), when UPower
    /// knows.
    pub seconds: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    /// On AC power and not charging.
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

    /// Running on battery power.
    pub fn on_battery(self) -> bool {
        self == BatteryState::Discharging
    }
}

/// The display device; `None` when the machine has no battery.
pub async fn read(conn: &Connection) -> zbus::Result<Option<Battery>> {
    let d = uncached(conn, UPOWER, DISPLAY_DEVICE, I_DEVICE).await?;
    if !d.get_property::<bool>("IsPresent").await? {
        return Ok(None);
    }
    let state = BatteryState::from_upower(d.get_property("State").await?);
    let key = match state {
        BatteryState::Charging => "TimeToFull",
        _ => "TimeToEmpty",
    };
    let seconds = d
        .get_property::<i64>(key)
        .await
        .ok()
        .and_then(|s| u64::try_from(s).ok())
        .filter(|s| *s > 0);
    let pct: f64 = d.get_property("Percentage").await?;
    Ok(Some(Battery {
        percent: rot_base::px(pct, 1.0).clamp(0, 100) as u8,
        state,
        seconds,
    }))
}

/// Watch the battery: `send` gets every change (`None`: no battery, or
/// UPower is not running); returns `Err` when the connection is gone,
/// `Ok` once `send` returns false.
pub async fn watch_battery(
    conn: &Connection,
    program: &'static str,
    label: &'static str,
    send: impl Fn(Option<Battery>) -> bool,
) -> Result<(), String> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(UPOWER)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path(DISPLAY_DEVICE))
        .map_err(|e| e.to_string())?
        .build();
    let mut rep = Reporter::new(program, label);
    watch(
        conn,
        &mut rep,
        UPOWER,
        vec![rule],
        async |c: &Connection| read(c).await.map_err(|e| e.to_string()),
        |b| send(b.flatten()),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_states() {
        assert_eq!(BatteryState::from_upower(1), BatteryState::Charging);
        assert_eq!(BatteryState::from_upower(5), BatteryState::Charging);
        assert_eq!(BatteryState::from_upower(2), BatteryState::Discharging);
        assert_eq!(BatteryState::from_upower(4), BatteryState::Full);
        assert_eq!(BatteryState::from_upower(0), BatteryState::Idle);
        assert!(BatteryState::Discharging.on_battery());
        assert!(!BatteryState::Full.on_battery());
    }
}
