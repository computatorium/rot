//! Network: NetworkManager over the system bus, on the one D-Bus worker
//! ([`super::bus`]), signal-driven through `abus::watch`.
//!
//! Wi-Fi secrets go to NetworkManager in the one call that creates the
//! connection (`AddAndActivateConnection`) and nowhere else: not logged, not
//! stored by Settings, not part of any model type.

use std::collections::HashMap;

use rot_desktop::abus::{uncached, watch};
use rot_desktop::backend::Reporter;
use rot_sys::secret::Secret;
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::live::{Op, Update};

type Proxy<'a> = zbus::Proxy<'a>;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const I_NM: &str = "org.freedesktop.NetworkManager";
const I_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const I_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const I_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const I_IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
const I_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const I_SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const I_CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevKind {
    Ethernet,
    Wifi,
    Modem,
    Bluetooth,
    WireGuard,
}

impl DevKind {
    /// `NMDeviceType`; kinds Settings has no row for (loopback, bridges,
    /// veth, …) are `None`.
    pub fn from_nm(t: u32) -> Option<DevKind> {
        match t {
            1 => Some(DevKind::Ethernet),
            2 => Some(DevKind::Wifi),
            5 => Some(DevKind::Bluetooth),
            8 => Some(DevKind::Modem),
            29 => Some(DevKind::WireGuard),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DevKind::Ethernet => "Wired",
            DevKind::Wifi => "Wi-Fi",
            DevKind::Modem => "Mobile broadband",
            DevKind::Bluetooth => "Bluetooth",
            DevKind::WireGuard => "WireGuard",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevState {
    Unmanaged,
    Unavailable,
    Disconnected,
    Connecting,
    NeedsAuth,
    Connected,
    Disconnecting,
    Failed,
    Unknown,
}

impl DevState {
    /// `NMDeviceState`.
    pub fn from_nm(s: u32) -> DevState {
        match s {
            10 => DevState::Unmanaged,
            20 => DevState::Unavailable,
            30 => DevState::Disconnected,
            40..=50 | 70..=90 => DevState::Connecting,
            60 => DevState::NeedsAuth,
            100 => DevState::Connected,
            110 => DevState::Disconnecting,
            120 => DevState::Failed,
            _ => DevState::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DevState::Unmanaged => "Not managed",
            DevState::Unavailable => "Unavailable",
            DevState::Disconnected => "Not connected",
            DevState::Connecting => "Connecting\u{2026}",
            DevState::NeedsAuth => "Needs authentication",
            DevState::Connected => "Connected",
            DevState::Disconnecting => "Disconnecting\u{2026}",
            DevState::Failed => "Failed",
            DevState::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    Wep,
    /// WPA or WPA2 with a pre-shared key.
    WpaPsk,
    /// WPA3 personal.
    Sae,
    /// Opportunistic wireless encryption (no password).
    Owe,
    Enterprise,
}

impl Security {
    const PRIVACY: u32 = 0x1;
    const KEY_MGMT_PSK: u32 = 0x100;
    const KEY_MGMT_8021X: u32 = 0x200;
    const KEY_MGMT_SAE: u32 = 0x400;
    const KEY_MGMT_OWE: u32 = 0x800;

    /// From an access point's `Flags`, `WpaFlags` and `RsnFlags`.
    pub fn from_flags(flags: u32, wpa: u32, rsn: u32) -> Security {
        let all = wpa | rsn;
        if all & Security::KEY_MGMT_8021X != 0 {
            Security::Enterprise
        } else if all & Security::KEY_MGMT_PSK != 0 {
            Security::WpaPsk
        } else if all & Security::KEY_MGMT_SAE != 0 {
            Security::Sae
        } else if all & Security::KEY_MGMT_OWE != 0 {
            Security::Owe
        } else if flags & Security::PRIVACY != 0 || all != 0 {
            Security::Wep
        } else {
            Security::Open
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Security::Open => "Open",
            Security::Wep => "WEP",
            Security::WpaPsk => "WPA/WPA2",
            Security::Sae => "WPA3",
            Security::Owe => "Enhanced Open",
            Security::Enterprise => "Enterprise",
        }
    }

    /// Settings can create a connection of this kind.
    pub fn supported(self) -> bool {
        !matches!(self, Security::Wep | Security::Enterprise)
    }

    pub fn needs_password(self) -> bool {
        matches!(self, Security::WpaPsk | Security::Sae)
    }

    fn key_mgmt(self) -> Option<&'static str> {
        match self {
            Security::WpaPsk => Some("wpa-psk"),
            Security::Sae => Some("sae"),
            Security::Owe => Some("owe"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub iface: String,
    pub kind: DevKind,
    pub state: DevState,
    pub ip4: Option<String>,
    /// Name of the active connection (the SSID for Wi-Fi).
    pub connection: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ap {
    pub path: String,
    pub device: String,
    pub ssid: String,
    pub strength: u8,
    pub security: Security,
    pub active: bool,
    /// A saved connection exists.
    pub known: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetState {
    pub wifi_enabled: bool,
    pub wwan_enabled: bool,
    pub devices: Vec<Device>,
    pub aps: Vec<Ap>,
}

impl NetState {
    /// Airplane mode: every radio NetworkManager controls is off.
    pub fn airplane(&self) -> bool {
        !self.wifi_enabled && !self.wwan_enabled
    }
}

/// An access point as NetworkManager reports it.
pub struct RawAp {
    pub path: String,
    pub ssid: Vec<u8>,
    pub strength: u8,
    pub flags: u32,
    pub wpa: u32,
    pub rsn: u32,
}

/// The list the page shows: hidden networks (no SSID) dropped, one row per
/// SSID (the active or strongest access point), strongest first.
pub fn build_aps(device: &str, raw: Vec<RawAp>, active: Option<&str>, known: &[String]) -> Vec<Ap> {
    let mut out: Vec<Ap> = Vec::new();
    for r in raw {
        let ssid = String::from_utf8_lossy(&r.ssid).trim().to_string();
        if ssid.is_empty() {
            continue;
        }
        let ap = Ap {
            active: active == Some(r.path.as_str()),
            known: known.contains(&ssid),
            path: r.path,
            device: device.to_string(),
            security: Security::from_flags(r.flags, r.wpa, r.rsn),
            // Steps of five: a flickering signal is not a change.
            strength: (r.strength.min(100) / 5) * 5,
            ssid,
        };
        match out.iter_mut().find(|o| o.ssid == ap.ssid) {
            Some(o) if ap.active || (!o.active && ap.strength > o.strength) => *o = ap,
            Some(_) => {}
            None => out.push(ap),
        }
    }
    out.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.strength.cmp(&a.strength))
            .then(a.ssid.cmp(&b.ssid))
    });
    out
}

// -- reading ------------------------------------------------------------

async fn proxy<'a>(conn: &Connection, path: &'a str, iface: &'a str) -> zbus::Result<Proxy<'a>> {
    uncached(conn, NM, path, iface).await
}

fn none_if_root(p: OwnedObjectPath) -> Option<String> {
    (p.as_str() != "/").then(|| p.to_string())
}

/// SSIDs of saved Wi-Fi connections with the connection's object path.
async fn saved_wifi(conn: &Connection) -> zbus::Result<Vec<(String, String)>> {
    let settings = proxy(conn, SETTINGS_PATH, I_SETTINGS).await?;
    let list: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
    let mut out = Vec::new();
    for p in list {
        let c = proxy(conn, p.as_str(), I_CONNECTION).await?;
        let Ok(s) = c
            .call::<_, _, HashMap<String, HashMap<String, OwnedValue>>>("GetSettings", &())
            .await
        else {
            continue;
        };
        if let Some(w) = s.get("802-11-wireless")
            && let Some(ssid) = w
                .get("ssid")
                .and_then(|v| Vec::<u8>::try_from(v.try_clone().ok()?).ok())
        {
            out.push((
                String::from_utf8_lossy(&ssid).trim().to_string(),
                p.to_string(),
            ));
        }
    }
    Ok(out)
}

async fn read_ip4(conn: &Connection, device: &Proxy<'_>) -> Option<String> {
    let path = none_if_root(device.get_property("Ip4Config").await.ok()?)?;
    let ip = proxy(conn, &path, I_IP4).await.ok()?;
    let data: Vec<HashMap<String, OwnedValue>> = ip.get_property("AddressData").await.ok()?;
    let a = data.first()?;
    let addr = String::try_from(a.get("address")?.try_clone().ok()?).ok()?;
    let prefix = a
        .get("prefix")
        .and_then(|p| u32::try_from(p.try_clone().ok()?).ok());
    Some(match prefix {
        Some(p) => format!("{addr}/{p}"),
        None => addr,
    })
}

pub async fn read(conn: &Connection) -> zbus::Result<NetState> {
    let nm = proxy(conn, NM_PATH, I_NM).await?;
    let wifi_enabled: bool = nm.get_property("WirelessEnabled").await?;
    let wwan_enabled: bool = nm.get_property("WwanEnabled").await.unwrap_or(false);
    let paths: Vec<OwnedObjectPath> = nm.get_property("Devices").await?;
    let saved = saved_wifi(conn).await.unwrap_or_default();
    let known: Vec<String> = saved.iter().map(|s| s.0.clone()).collect();
    let mut st = NetState {
        wifi_enabled,
        wwan_enabled,
        ..NetState::default()
    };
    for p in paths {
        let dev = proxy(conn, p.as_str(), I_DEVICE).await?;
        let Some(kind) = dev
            .get_property::<u32>("DeviceType")
            .await
            .ok()
            .and_then(DevKind::from_nm)
        else {
            continue;
        };
        let state = DevState::from_nm(dev.get_property("State").await?);
        let mut connection = None;
        if let Some(a) = dev
            .get_property::<OwnedObjectPath>("ActiveConnection")
            .await
            .ok()
            .and_then(none_if_root)
            && let Ok(ac) = proxy(conn, &a, I_ACTIVE).await
        {
            connection = ac.get_property::<String>("Id").await.ok();
        }
        if kind == DevKind::Wifi && wifi_enabled && state != DevState::Unavailable {
            let w = proxy(conn, p.as_str(), I_WIRELESS).await?;
            let active = w
                .get_property::<OwnedObjectPath>("ActiveAccessPoint")
                .await
                .ok()
                .and_then(none_if_root);
            let aps: Vec<OwnedObjectPath> = w.get_property("AccessPoints").await?;
            let mut raw = Vec::new();
            for a in aps {
                let ap = proxy(conn, a.as_str(), I_AP).await?;
                // An access point can vanish between the list and the read.
                let (Ok(ssid), Ok(strength)) = (
                    ap.get_property("Ssid").await,
                    ap.get_property("Strength").await,
                ) else {
                    continue;
                };
                raw.push(RawAp {
                    path: a.to_string(),
                    ssid,
                    strength,
                    flags: ap.get_property("Flags").await.unwrap_or(0),
                    wpa: ap.get_property("WpaFlags").await.unwrap_or(0),
                    rsn: ap.get_property("RsnFlags").await.unwrap_or(0),
                });
            }
            st.aps
                .extend(build_aps(p.as_str(), raw, active.as_deref(), &known));
        }
        let ip4 = if state == DevState::Connected {
            read_ip4(conn, &dev).await
        } else {
            None
        };
        st.devices.push(Device {
            path: p.to_string(),
            iface: dev.get_property("Interface").await?,
            kind,
            state,
            ip4,
            connection,
        });
    }
    Ok(st)
}

/// The Network page's feed on the shared system-bus connection.
pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    // Everything below NetworkManager's path: device and connection state,
    // access points appearing and going.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .path_namespace(NM_PATH)
        .map_err(|e| e.to_string())?
        .build();
    let mut rep = Reporter::new("rot-settings", "network");
    watch(
        conn,
        &mut rep,
        NM,
        vec![rule],
        async |c: &Connection| read(c).await.map_err(|e| e.to_string()),
        |n| {
            waker.send(Update::Net(
                n.ok_or_else(|| "NetworkManager is not running".to_string()),
            ))
        },
    )
    .await
}

// -- actions ------------------------------------------------------------

fn failed(what: &str, e: zbus::Error) -> String {
    // zbus errors name the D-Bus error and NetworkManager's message.
    format!("{what}: {e}")
}

fn path(s: &str) -> Result<OwnedObjectPath, String> {
    OwnedObjectPath::try_from(s).map_err(|e| format!("bad object path {s:?}: {e}"))
}

/// Connection settings for a new Wi-Fi connection. The secret is placed in
/// the dictionary that goes to NetworkManager and nowhere else.
fn new_connection<'a>(
    ssid: &'a str,
    security: Security,
    secret: Option<&'a Secret>,
) -> HashMap<&'static str, HashMap<&'static str, Value<'a>>> {
    let mut s: HashMap<&'static str, HashMap<&'static str, Value<'a>>> = HashMap::new();
    s.insert(
        "connection",
        HashMap::from([
            ("type", Value::from("802-11-wireless")),
            ("id", Value::from(ssid)),
        ]),
    );
    s.insert(
        "802-11-wireless",
        HashMap::from([
            ("ssid", Value::from(ssid.as_bytes().to_vec())),
            ("mode", Value::from("infrastructure")),
        ]),
    );
    if let Some(km) = security.key_mgmt() {
        let mut sec = HashMap::from([("key-mgmt", Value::from(km))]);
        if let Some(p) = secret {
            sec.insert("psk", Value::from(p.expose().to_string()));
        }
        s.insert("802-11-wireless-security", sec);
    }
    s
}

/// Run one action. `secret` is the password typed for a new connection.
pub async fn act(conn: &Connection, op: &Op, secret: Option<&Secret>) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    match op {
        Op::Airplane { on } => {
            let p = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
            p.set_property("WirelessEnabled", !on)
                .await
                .map_err(|e| format!("NetworkManager: {e}"))?;
            // Not every machine has a WWAN radio.
            let _ = p.set_property("WwanEnabled", !on).await;
            Ok(())
        }
        Op::WifiScan => {
            let nmp = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
            let devices: Vec<OwnedObjectPath> = nmp.get_property("Devices").await.map_err(nm)?;
            for d in devices {
                let dev = proxy(conn, d.as_str(), I_DEVICE).await.map_err(nm)?;
                if dev.get_property::<u32>("DeviceType").await.ok() != Some(2) {
                    continue;
                }
                let w = proxy(conn, d.as_str(), I_WIRELESS).await.map_err(nm)?;
                let none: HashMap<&str, Value<'_>> = HashMap::new();
                // NetworkManager refuses scans that come too often; that
                // is not worth an error line.
                let _ = w.call::<_, _, ()>("RequestScan", &(none,)).await;
            }
            Ok(())
        }
        Op::WifiConnect {
            device,
            ap,
            ssid,
            security,
        } => {
            let nmp = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
            let (dev, ap) = (path(device)?, path(ap)?);
            let saved = saved_wifi(conn).await.map_err(nm)?;
            match saved.iter().find(|s| &s.0 == ssid) {
                Some((_, c)) if secret.is_none() => nmp
                    .call::<_, _, OwnedObjectPath>("ActivateConnection", &(path(c)?, dev, ap))
                    .await
                    .map(|_| ())
                    .map_err(|e| failed(&format!("connect to {ssid}"), e)),
                _ => {
                    if security.needs_password() && secret.is_none_or(Secret::is_empty) {
                        return Err(format!("{ssid} needs a password"));
                    }
                    let settings = new_connection(ssid, *security, secret);
                    nmp.call::<_, _, (OwnedObjectPath, OwnedObjectPath)>(
                        "AddAndActivateConnection",
                        &(settings, dev, ap),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|e| failed(&format!("connect to {ssid}"), e))
                }
            }
        }
        Op::WifiDisconnect { device } => {
            let d = proxy(conn, device, I_DEVICE).await.map_err(nm)?;
            d.call::<_, _, ()>("Disconnect", &())
                .await
                .map_err(|e| failed("disconnect", e))
        }
        Op::WifiForget { ssid } => {
            let saved = saved_wifi(conn).await.map_err(nm)?;
            let mut any = false;
            for (_, c) in saved.iter().filter(|s| &s.0 == ssid) {
                let c = proxy(conn, c, I_CONNECTION).await.map_err(nm)?;
                c.call::<_, _, ()>("Delete", &())
                    .await
                    .map_err(|e| failed(&format!("forget {ssid}"), e))?;
                any = true;
            }
            if any {
                Ok(())
            } else {
                Err(format!("{ssid} is not saved"))
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap(path: &str, ssid: &str, strength: u8, rsn: u32) -> RawAp {
        RawAp {
            path: path.into(),
            ssid: ssid.as_bytes().to_vec(),
            strength,
            flags: u32::from(rsn != 0),
            wpa: 0,
            rsn,
        }
    }

    #[test]
    fn security_from_nm_flags() {
        assert_eq!(Security::from_flags(0, 0, 0), Security::Open);
        assert_eq!(Security::from_flags(1, 0, 0), Security::Wep);
        assert_eq!(Security::from_flags(1, 0x100, 0), Security::WpaPsk);
        assert_eq!(Security::from_flags(1, 0, 0x108), Security::WpaPsk);
        assert_eq!(Security::from_flags(1, 0, 0x400), Security::Sae);
        assert_eq!(Security::from_flags(1, 0, 0x200), Security::Enterprise);
        assert_eq!(Security::from_flags(1, 0x100, 0x200), Security::Enterprise);
        assert_eq!(Security::from_flags(0, 0, 0x800), Security::Owe);
        assert!(Security::WpaPsk.needs_password());
        assert!(!Security::Open.needs_password());
        assert!(!Security::Enterprise.supported());
        assert!(!Security::Wep.supported());
    }

    #[test]
    fn device_kinds_and_states() {
        assert_eq!(DevKind::from_nm(1), Some(DevKind::Ethernet));
        assert_eq!(DevKind::from_nm(2), Some(DevKind::Wifi));
        assert_eq!(DevKind::from_nm(32), None, "loopback");
        assert_eq!(DevKind::from_nm(13), None, "bridge");
        assert_eq!(DevState::from_nm(100), DevState::Connected);
        assert_eq!(DevState::from_nm(50), DevState::Connecting);
        assert_eq!(DevState::from_nm(60), DevState::NeedsAuth);
        assert_eq!(DevState::from_nm(30).label(), "Not connected");
        assert_eq!(DevState::from_nm(999), DevState::Unknown);
    }

    #[test]
    fn access_points_are_deduplicated_sorted_and_marked() {
        let raw = vec![
            ap("/a", "Cafe", 40, 0x100),
            ap("/b", "Home", 71, 0x100),
            ap("/c", "Cafe", 63, 0x100),
            ap("/d", "", 90, 0),
            ap("/e", "Guest", 55, 0),
            ap("/f", "Weak", 20, 0x100),
        ];
        let v = build_aps("/dev", raw, Some("/f"), &["Home".to_string()]);
        let names: Vec<(&str, u8, bool, bool)> = v
            .iter()
            .map(|a| (a.ssid.as_str(), a.strength, a.active, a.known))
            .collect();
        assert_eq!(
            names,
            [
                ("Weak", 20, true, false),
                ("Home", 70, false, true),
                ("Cafe", 60, false, false),
                ("Guest", 55, false, false),
            ]
        );
        assert_eq!(v[3].security, Security::Open);
        assert_eq!(
            v[2].path, "/c",
            "the stronger access point stands for the SSID"
        );
    }

    #[test]
    fn airplane_means_every_radio_off() {
        let mut s = NetState::default();
        assert!(s.airplane());
        s.wifi_enabled = true;
        assert!(!s.airplane());
    }

    #[test]
    fn new_connections_carry_the_secret_only_in_the_settings_dict() {
        let secret = Secret::new("hunter22".into());
        let s = new_connection("Home", Security::WpaPsk, Some(&secret));
        let sec = &s["802-11-wireless-security"];
        assert_eq!(sec["key-mgmt"], Value::from("wpa-psk"));
        assert_eq!(sec["psk"], Value::from("hunter22".to_string()));
        let open = new_connection("Guest", Security::Open, None);
        assert!(!open.contains_key("802-11-wireless-security"));
        assert!(
            !format!("{secret:?}").contains("hunter22"),
            "Debug hides it"
        );
    }
}
