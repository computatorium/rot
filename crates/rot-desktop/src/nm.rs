use std::collections::HashMap;

use rot_sys::secret::Secret;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::abus::{uncached, watch};
use crate::backend::Reporter;
use crate::nm_eap::{Eap, secret_flags};
use crate::nm_types::{Dict, Settings, text};

pub const NM: &str = "org.freedesktop.NetworkManager";
pub const NM_PATH: &str = "/org/freedesktop/NetworkManager";
pub const I_NM: &str = "org.freedesktop.NetworkManager";
pub const I_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
pub const I_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
pub const I_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
pub const I_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";

pub async fn proxy<'a>(
    conn: &Connection,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    uncached(conn, NM, path, iface).await
}

pub fn object(p: OwnedObjectPath) -> Option<String> {
    (p.as_str() != "/").then(|| p.to_string())
}

pub fn rule(properties_only: bool) -> Result<zbus::MatchRule<'static>, String> {
    let mut b = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal);
    if properties_only {
        b = b
            .interface("org.freedesktop.DBus.Properties")
            .and_then(|b| b.member("PropertiesChanged"))
            .map_err(|e| e.to_string())?;
    }
    Ok(b.path_namespace(NM_PATH)
        .map_err(|e| e.to_string())?
        .build())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Primary {
    Offline,
    Wired,

    Wifi(u8),

    Other(String),
}

pub async fn ap_strength(conn: &Connection, device: &str) -> zbus::Result<Option<u8>> {
    let w = proxy(conn, device, I_WIRELESS).await?;
    let Some(ap) = w
        .get_property::<OwnedObjectPath>("ActiveAccessPoint")
        .await
        .ok()
        .and_then(object)
    else {
        return Ok(None);
    };
    let ap = proxy(conn, &ap, I_AP).await?;
    Ok(ap
        .get_property::<u8>("Strength")
        .await
        .ok()
        .map(|s| s.min(100)))
}

fn is_vpn_type(ty: &str) -> bool {
    ty == "vpn" || ty == "wireguard"
}

async fn describe(conn: &Connection, path: &str) -> zbus::Result<Primary> {
    let active = proxy(conn, path, I_ACTIVE).await?;
    let ty: String = active.get_property("Type").await?;
    Ok(match ty.as_str() {
        "802-3-ethernet" => Primary::Wired,
        "802-11-wireless" => {
            let devices: Vec<OwnedObjectPath> = active.get_property("Devices").await?;
            let mut strength = None;
            for d in &devices {
                strength = ap_strength(conn, d.as_str()).await?;
                if strength.is_some() {
                    break;
                }
            }
            Primary::Wifi(strength.unwrap_or(0))
        }
        _ => Primary::Other(
            active
                .get_property::<String>("Id")
                .await
                .unwrap_or_else(|_| ty.clone()),
        ),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub primary: Primary,
    pub vpn: Option<VpnState>,
    pub portal: Option<String>,
}

pub async fn status(conn: &Connection) -> zbus::Result<Status> {
    let nm = proxy(conn, NM_PATH, I_NM).await?;
    let actives: Vec<OwnedObjectPath> = nm.get_property("ActiveConnections").await?;
    let mut vpn = None;
    let mut carrier: Option<(String, String)> = None;
    for p in &actives {
        let a = proxy(conn, p.as_str(), I_ACTIVE).await?;
        let (Ok(ty), Ok(state)) = (
            a.get_property::<String>("Type").await,
            a.get_property::<u32>("State").await,
        ) else {
            continue;
        };
        if is_vpn_type(&ty) {
            vpn = match (vpn, state) {
                (Some(VpnState::On), _) | (_, ACTIVATED) => Some(VpnState::On),
                (_, ACTIVATING) => Some(VpnState::Connecting),
                (other, _) => other,
            };
        } else if state == ACTIVATED && carrier.as_ref().is_none_or(|c| c.1 != "802-3-ethernet") {
            carrier = Some((p.to_string(), ty));
        }
    }
    let primary = match object(nm.get_property("PrimaryConnection").await?) {
        None => Primary::Offline,
        Some(path) => {
            let ty: String = proxy(conn, &path, I_ACTIVE)
                .await?
                .get_property("Type")
                .await?;
            match carrier {
                Some((under, _)) if is_vpn_type(&ty) => describe(conn, &under).await?,
                _ => describe(conn, &path).await?,
            }
        }
    };
    let portal = if nm.get_property::<u32>("Connectivity").await? == CONNECTIVITY_PORTAL {
        Some(
            nm.get_property::<String>("ConnectivityCheckUri")
                .await
                .ok()
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| PORTAL_FALLBACK.to_string()),
        )
    } else {
        None
    };
    Ok(Status {
        primary,
        vpn,
        portal,
    })
}

pub async fn watch_status(
    conn: &Connection,
    program: &'static str,
    label: &'static str,
    send: impl Fn(Option<Status>) -> bool,
) -> Result<(), String> {
    let mut rep = Reporter::new(program, label);
    watch(
        conn,
        &mut rep,
        NM,
        vec![rule(true)?],
        async |c: &Connection| status(c).await.map_err(|e| e.to_string()),
        send,
    )
    .await
}

pub const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
pub const I_SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
pub const I_CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

const CONNECTIVITY_PORTAL: u32 = 2;
const PORTAL_FALLBACK: &str = "http://neverssl.com";
const ACTIVATING: u32 = 1;
const ACTIVATED: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpnState {
    Off,
    Connecting,
    On,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vpn {
    pub uuid: String,
    pub name: String,
    pub wireguard: bool,
    pub state: VpnState,
}

impl Vpn {
    pub fn kind(&self) -> &'static str {
        if self.wireguard { "WireGuard" } else { "VPN" }
    }
}

async fn saved_vpns(conn: &Connection) -> zbus::Result<Vec<(Vpn, OwnedObjectPath)>> {
    let settings = proxy(conn, SETTINGS_PATH, I_SETTINGS).await?;
    let list: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
    let mut out = Vec::new();
    for p in list {
        let c = proxy(conn, p.as_str(), I_CONNECTION).await?;
        let Ok(s) = c.call::<_, _, Dict>("GetSettings", &()).await else {
            continue;
        };
        let Some(head) = s.get("connection") else {
            continue;
        };
        let kind = text(head, "type").unwrap_or_default();
        if kind != "vpn" && kind != "wireguard" {
            continue;
        }
        let (Some(uuid), Some(name)) = (text(head, "uuid"), text(head, "id")) else {
            continue;
        };
        out.push((
            Vpn {
                uuid,
                name,
                wireguard: kind == "wireguard",
                state: VpnState::Off,
            },
            p,
        ));
    }
    Ok(out)
}

async fn active_by_uuid(conn: &Connection) -> zbus::Result<Vec<(String, String, u32)>> {
    let nm = proxy(conn, NM_PATH, I_NM).await?;
    let paths: Vec<OwnedObjectPath> = nm.get_property("ActiveConnections").await?;
    let mut out = Vec::new();
    for p in paths {
        let a = proxy(conn, p.as_str(), I_ACTIVE).await?;
        let (Ok(uuid), Ok(state)) = (
            a.get_property::<String>("Uuid").await,
            a.get_property::<u32>("State").await,
        ) else {
            continue;
        };
        out.push((uuid, p.to_string(), state));
    }
    Ok(out)
}

pub async fn vpns(conn: &Connection) -> zbus::Result<Vec<Vpn>> {
    let active = active_by_uuid(conn).await?;
    let mut list: Vec<Vpn> = saved_vpns(conn)
        .await?
        .into_iter()
        .map(|(mut v, _)| {
            v.state = match active.iter().find(|a| a.0 == v.uuid).map(|a| a.2) {
                Some(ACTIVATED) => VpnState::On,
                Some(ACTIVATING) => VpnState::Connecting,
                _ => VpnState::Off,
            };
            v
        })
        .collect();
    list.sort_by_key(|v| v.name.to_lowercase());
    Ok(list)
}

pub async fn vpn_connect(conn: &Connection, uuid: &str) -> Result<(), String> {
    let saved = saved_vpns(conn).await.map_err(|e| e.to_string())?;
    let Some((_, path)) = saved.into_iter().find(|s| s.0.uuid == uuid) else {
        return Err("that VPN connection no longer exists".into());
    };
    let nm = proxy(conn, NM_PATH, I_NM)
        .await
        .map_err(|e| e.to_string())?;
    let none = OwnedObjectPath::try_from("/").map_err(|e| e.to_string())?;
    nm.call::<_, _, OwnedObjectPath>("ActivateConnection", &(path, none.clone(), none))
        .await
        .map(|_| ())
        .map_err(|e| format!("connecting the VPN: {e}"))
}

pub async fn vpn_disconnect(conn: &Connection, uuid: &str) -> Result<(), String> {
    let active = active_by_uuid(conn).await.map_err(|e| e.to_string())?;
    let Some((_, path, _)) = active.into_iter().find(|a| a.0 == uuid) else {
        return Ok(());
    };
    let nm = proxy(conn, NM_PATH, I_NM)
        .await
        .map_err(|e| e.to_string())?;
    let path = OwnedObjectPath::try_from(path).map_err(|e| e.to_string())?;
    nm.call::<_, _, ()>("DeactivateConnection", &(path,))
        .await
        .map_err(|e| format!("disconnecting the VPN: {e}"))
}

pub async fn vpn_delete(conn: &Connection, uuid: &str) -> Result<(), String> {
    let saved = saved_vpns(conn).await.map_err(|e| e.to_string())?;
    let Some((_, path)) = saved.into_iter().find(|s| s.0.uuid == uuid) else {
        return Ok(());
    };
    let c = proxy(conn, path.as_str(), I_CONNECTION)
        .await
        .map_err(|e| e.to_string())?;
    c.call::<_, _, ()>("Delete", &())
        .await
        .map_err(|e| format!("removing the VPN: {e}"))
}

pub fn vpn_import(file: &str) -> Result<(), String> {
    let path = std::path::Path::new(file);
    if !path.is_absolute() || !path.is_file() {
        return Err(format!("{file} is not a file (give the full path)"));
    }
    let kind = match path.extension().and_then(|e| e.to_str()) {
        Some("ovpn") => "openvpn",
        Some("conf") => "wireguard",
        _ => return Err("expected an OpenVPN .ovpn or WireGuard .conf file".into()),
    };
    rot_sys::process::run_tool(
        "nmcli",
        &["connection", "import", "type", kind, "file", file],
    )
    .map(|_| ())
}

const I_IP4: &str = "org.freedesktop.NetworkManager.IP4Config";

type Proxy<'a> = zbus::Proxy<'a>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevKind {
    Ethernet,
    Wifi,
    Modem,
    Bluetooth,
    WireGuard,
}

impl DevKind {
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

    WpaPsk,

    Sae,

    Owe,
    Enterprise,
}

impl Security {
    const PRIVACY: u32 = 0x1;
    const KEY_MGMT_PSK: u32 = 0x100;
    const KEY_MGMT_8021X: u32 = 0x200;
    const KEY_MGMT_SAE: u32 = 0x400;
    const KEY_MGMT_OWE: u32 = 0x800;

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

    pub fn supported(self) -> bool {
        self != Security::Wep
    }

    pub fn needs_password(self) -> bool {
        matches!(self, Security::WpaPsk | Security::Sae)
    }

    pub const JOINABLE_HIDDEN: &'static [Security] = &[
        Security::WpaPsk,
        Security::Sae,
        Security::Enterprise,
        Security::Open,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Security::Open => "open",
            Security::Wep => "wep",
            Security::WpaPsk => "wpa",
            Security::Sae => "wpa3",
            Security::Owe => "owe",
            Security::Enterprise => "enterprise",
        }
    }

    pub fn from_name(name: &str) -> Option<Security> {
        [
            Security::Open,
            Security::WpaPsk,
            Security::Sae,
            Security::Owe,
            Security::Enterprise,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }

    pub fn needs_eap(self) -> bool {
        self == Security::Enterprise
    }

    pub fn key_mgmt(self) -> Option<&'static str> {
        match self {
            Security::WpaPsk => Some("wpa-psk"),
            Security::Sae => Some("sae"),
            Security::Owe => Some("owe"),
            Security::Wep => None,
            Security::Enterprise => Some("wpa-eap"),
            Security::Open => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NoSecrets,
    SignInFailed,
    Timeout,
    NotFound,
    NoAddress,
    Other(u32),
}

impl Failure {
    pub fn from_reason(reason: u32) -> Option<Failure> {
        match reason {
            0 | 1 => None,
            7 => Some(Failure::NoSecrets),
            8..=10 => Some(Failure::SignInFailed),
            11 => Some(Failure::Timeout),
            5 | 15..=17 => Some(Failure::NoAddress),
            53 => Some(Failure::NotFound),
            other => Some(Failure::Other(other)),
        }
    }

    pub fn explain(self) -> String {
        match self {
            Failure::NoSecrets => {
                "A password was missing or wrong. Connect again and enter it.".into()
            }
            Failure::SignInFailed => "The sign-in did not complete. Either the network refused the credentials, or this computer rejected the server's certificate because the CA file or server name does not match. Check the user name and password, then the certificate and server name.".into(),
            Failure::Timeout => "The network did not answer in time. Move closer to the access point and try again.".into(),
            Failure::NotFound => {
                "The network could not be found. Move closer to the access point or check the name.".into()
            }
            Failure::NoAddress => {
                "Connected to the network but it gave no address. Try again, or set an address by hand.".into()
            }
            Failure::Other(code) => format!("The connection failed (NetworkManager reason {code})."),
        }
    }
}

const STATE_PREPARE: u32 = 40;
const STATE_ACTIVATED: u32 = 100;
const STATE_FAILED: u32 = 120;
const I_DEVICE_STATE: &str = "org.freedesktop.NetworkManager.Device";

fn state_change(msg: &zbus::Message) -> Option<(String, u32, Failure)> {
    let header = msg.header();
    if header.member()?.as_str() != "StateChanged" || header.interface()?.as_str() != I_DEVICE_STATE
    {
        return None;
    }
    let (new, _old, reason): (u32, u32, u32) = msg.body().deserialize().ok()?;
    let path = header.path()?.to_string();
    Some((
        path,
        new,
        Failure::from_reason(reason).unwrap_or(Failure::Other(reason)),
    ))
}

#[derive(Clone, Default)]
pub struct Latch(std::sync::Arc<std::sync::Mutex<HashMap<String, Failure>>>);

impl Latch {
    fn get(&self, device: &str) -> Option<Failure> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(device)
            .copied()
    }

    fn note(&self, device: String, state: u32, failure: Failure) {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match state {
            STATE_FAILED => {
                map.insert(device, failure);
            }
            STATE_PREPARE | STATE_ACTIVATED => {
                map.remove(&device);
            }
            _ => {}
        }
    }

    pub async fn track(&self, conn: &Connection) -> Result<(), String> {
        let rule = rule(false)?;
        let mut stream = zbus::MessageStream::for_match_rule(rule, conn, None)
            .await
            .map_err(|e| e.to_string())?;
        while let Some(Ok(msg)) = futures_lite::StreamExt::next(&mut stream).await {
            if let Some((device, state, failure)) = state_change(&msg) {
                self.note(device, state, failure);
            }
        }
        Err("the NetworkManager signal stream ended".into())
    }
}

pub async fn wait_activation(
    conn: &Connection,
    device: &str,
    limit: std::time::Duration,
) -> Result<(), String> {
    let rule = rule(false)?;
    let mut stream = zbus::MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|e| e.to_string())?;
    let watch = async {
        while let Some(Ok(msg)) = futures_lite::StreamExt::next(&mut stream).await {
            match state_change(&msg) {
                Some((path, STATE_ACTIVATED, _)) if path == device => return Ok(()),
                Some((path, STATE_FAILED, failure)) if path == device => {
                    return Err(failure.explain());
                }
                _ => {}
            }
        }
        Err("the NetworkManager signal stream ended".to_string())
    };
    let timeout = async {
        crate::abus::sleep(limit).await;
        Err("still connecting after waiting; check `rot network status`".to_string())
    };
    futures_lite::future::or(watch, timeout).await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub iface: String,
    pub kind: DevKind,
    pub state: DevState,
    pub ip4: Option<String>,
    pub failure: Option<Failure>,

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

    pub known: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetState {
    pub wifi_enabled: bool,
    pub wwan_enabled: bool,
    pub devices: Vec<Device>,
    pub aps: Vec<Ap>,
    pub vpns: Vec<Vpn>,
    pub saved: Vec<crate::nm_conn::Saved>,
}

impl NetState {
    pub fn airplane(&self) -> bool {
        !self.wifi_enabled && !self.wwan_enabled
    }
}

pub struct RawAp {
    pub path: String,
    pub ssid: Vec<u8>,
    pub strength: u8,
    pub flags: u32,
    pub wpa: u32,
    pub rsn: u32,
}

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

pub async fn saved_wifi(conn: &Connection) -> zbus::Result<Vec<(String, String)>> {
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
    let path = object(device.get_property("Ip4Config").await.ok()?)?;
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
    read_with(conn, &Latch::default()).await
}

pub async fn read_with(conn: &Connection, latch: &Latch) -> zbus::Result<NetState> {
    let nm = proxy(conn, NM_PATH, I_NM).await?;
    let wifi_enabled: bool = nm.get_property("WirelessEnabled").await?;
    let wwan_enabled: bool = nm.get_property("WwanEnabled").await.unwrap_or(false);
    let paths: Vec<OwnedObjectPath> = nm.get_property("Devices").await?;
    let saved = saved_wifi(conn).await.unwrap_or_default();
    let known: Vec<String> = saved.iter().map(|s| s.0.clone()).collect();
    let mut st = NetState {
        wifi_enabled,
        wwan_enabled,
        vpns: vpns(conn).await.unwrap_or_default(),
        saved: crate::nm_conn::saved(conn).await.unwrap_or_default(),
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
            .and_then(object)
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
                .and_then(object);
            let aps: Vec<OwnedObjectPath> = w.get_property("AccessPoints").await?;
            let mut raw = Vec::new();
            for a in aps {
                let ap = proxy(conn, a.as_str(), I_AP).await?;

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
        let failure = latch.get(p.as_str());
        st.devices.push(Device {
            path: p.to_string(),
            iface: dev.get_property("Interface").await?,
            kind,
            state,
            ip4,
            failure,
            connection,
        });
    }
    Ok(st)
}

fn is_denied(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _)
        if name.as_str().ends_with("PermissionDenied") || name.as_str().ends_with("NotAuthorized"))
}

fn failed(what: &str, e: zbus::Error) -> String {
    if is_denied(&e) {
        format!(
            "{what}: you are not allowed to do this. Ask an administrator, or keep the connection to your own account"
        )
    } else {
        format!("{what}: {e}")
    }
}

fn path(s: &str) -> Result<OwnedObjectPath, String> {
    OwnedObjectPath::try_from(s).map_err(|e| format!("bad object path {s:?}: {e}"))
}

pub fn current_user() -> String {
    rot_sys::user::user_name(rot_sys::user::uid()).unwrap_or_default()
}

pub async fn add_connection(
    conn: &Connection,
    settings: Settings,
    all_users: bool,
) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let p = proxy(conn, SETTINGS_PATH, I_SETTINGS).await.map_err(nm)?;
    let flags = if all_users {
        zbus::proxy::MethodFlags::AllowInteractiveAuth.into()
    } else {
        Default::default()
    };
    p.call_with_flags::<_, _, OwnedObjectPath>("AddConnection", flags, &(settings,))
        .await
        .map(|_| ())
        .map_err(|e| failed("saving the connection", e))
}

pub enum Credential<'a> {
    None,
    Password(&'a Secret),
    Eap(&'a Eap),
}

pub struct Join<'a> {
    pub device: &'a str,
    pub ap: Option<&'a str>,
    pub ssid: &'a str,
    pub security: Security,
    pub hidden: bool,
    pub all_users: bool,
    pub credential: Credential<'a>,
}

fn personal(head: &mut crate::nm_types::Section, all_users: bool) {
    if !all_users {
        head.insert(
            "permissions",
            Value::from(vec![format!("user:{}:", current_user())]),
        );
    }
}

fn new_connection(j: &Join<'_>) -> Settings {
    let mut s = Settings::new();
    let mut head = HashMap::from([
        ("type", Value::from("802-11-wireless")),
        ("id", Value::from(j.ssid.to_string())),
    ]);
    personal(&mut head, j.all_users);
    s.insert("connection", head);
    let mut wireless = HashMap::from([
        ("ssid", Value::from(j.ssid.as_bytes().to_vec())),
        ("mode", Value::from("infrastructure")),
    ]);
    if j.hidden {
        wireless.insert("hidden", Value::from(true));
    }
    s.insert("802-11-wireless", wireless);
    if let Some(km) = j.security.key_mgmt() {
        let mut sec = HashMap::from([("key-mgmt", Value::from(km))]);
        if let Credential::Password(p) = &j.credential {
            sec.insert("psk", Value::from(p.expose().to_string()));
            sec.insert("psk-flags", Value::from(secret_flags(!j.all_users)));
        }
        s.insert("802-11-wireless-security", sec);
    }
    if let Credential::Eap(eap) = &j.credential {
        s.insert("802-1x", eap.settings(!j.all_users));
    }
    s
}

pub async fn set_airplane(conn: &Connection, on: bool) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let p = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
    p.set_property("WirelessEnabled", !on)
        .await
        .map_err(|e| format!("NetworkManager: {e}"))?;
    let _ = p.set_property("WwanEnabled", !on).await;
    Ok(())
}

pub async fn set_wifi(conn: &Connection, on: bool) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let p = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
    p.set_property("WirelessEnabled", on)
        .await
        .map_err(|e| format!("NetworkManager: {e}"))
}

pub async fn wifi_scan(conn: &Connection) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let nmp = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
    let devices: Vec<OwnedObjectPath> = nmp.get_property("Devices").await.map_err(nm)?;
    for d in devices {
        let dev = proxy(conn, d.as_str(), I_DEVICE).await.map_err(nm)?;
        if dev.get_property::<u32>("DeviceType").await.ok() != Some(2) {
            continue;
        }
        let w = proxy(conn, d.as_str(), I_WIRELESS).await.map_err(nm)?;
        let none: HashMap<&str, Value<'_>> = HashMap::new();
        let _ = w.call::<_, _, ()>("RequestScan", &(none,)).await;
    }
    Ok(())
}

pub async fn wifi_join(conn: &Connection, j: &Join<'_>) -> Result<(), String> {
    if !j.security.supported() {
        return Err(format!(
            "{} uses WEP, which Rot does not support because it can be broken in minutes. Ask the network owner for WPA2 or WPA3",
            j.ssid
        ));
    }
    let nm = |e| failed("NetworkManager", e);
    let nmp = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
    let (dev, ap) = (path(j.device)?, path(j.ap.unwrap_or("/"))?);
    let saved = saved_wifi(conn).await.map_err(nm)?;
    let what = format!("connect to {}", j.ssid);
    let known = saved.iter().find(|s| s.0 == j.ssid);
    if let (Some((_, c)), Credential::None) = (known, &j.credential) {
        return nmp
            .call::<_, _, OwnedObjectPath>("ActivateConnection", &(path(c)?, dev, ap))
            .await
            .map(|_| ())
            .map_err(|e| failed(&what, e));
    }
    if j.security.needs_password()
        && !matches!(j.credential, Credential::Password(p) if !p.is_empty())
    {
        return Err(format!("{} needs a password", j.ssid));
    }
    if j.security.needs_eap() && !matches!(j.credential, Credential::Eap(_)) {
        return Err(format!(
            "{} is a WPA-Enterprise network and needs a user name and certificate settings",
            j.ssid
        ));
    }
    if known.is_some() {
        wifi_forget(conn, j.ssid).await?;
    }
    let flags = if j.all_users {
        zbus::proxy::MethodFlags::AllowInteractiveAuth.into()
    } else {
        Default::default()
    };
    nmp.call_with_flags::<_, _, (OwnedObjectPath, OwnedObjectPath)>(
        "AddAndActivateConnection",
        flags,
        &(new_connection(j), dev, ap),
    )
    .await
    .map(|_| ())
    .map_err(|e| failed(&what, e))
}

pub async fn wired_connect_8021x(
    conn: &Connection,
    device: &str,
    name: &str,
    eap: &Eap,
    all_users: bool,
) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let nmp = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
    let mut s = Settings::new();
    let mut head = HashMap::from([
        ("type", Value::from("802-3-ethernet")),
        ("id", Value::from(name.to_string())),
    ]);
    personal(&mut head, all_users);
    s.insert("connection", head);
    s.insert("802-3-ethernet", HashMap::new());
    s.insert("802-1x", eap.settings(!all_users));
    let flags = if all_users {
        zbus::proxy::MethodFlags::AllowInteractiveAuth.into()
    } else {
        Default::default()
    };
    nmp.call_with_flags::<_, _, (OwnedObjectPath, OwnedObjectPath)>(
        "AddAndActivateConnection",
        flags,
        &(s, path(device)?, path("/")?),
    )
    .await
    .map(|_| ())
    .map_err(|e| failed(&format!("connect {name}"), e))
}

pub async fn wifi_disconnect(conn: &Connection, device: &str) -> Result<(), String> {
    let d = proxy(conn, device, I_DEVICE)
        .await
        .map_err(|e| failed("NetworkManager", e))?;
    d.call::<_, _, ()>("Disconnect", &())
        .await
        .map_err(|e| failed("disconnect", e))
}

pub async fn wifi_forget(conn: &Connection, ssid: &str) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    let saved = saved_wifi(conn).await.map_err(nm)?;
    let mut any = false;
    for (_, c) in saved.iter().filter(|s| s.0 == ssid) {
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
