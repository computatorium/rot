use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::abus::{uncached, watch};
use crate::backend::Reporter;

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

type Dict = std::collections::HashMap<String, std::collections::HashMap<String, OwnedValue>>;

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

fn text(v: &OwnedValue) -> Option<String> {
    String::try_from(v.try_clone().ok()?).ok()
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
        let kind = head.get("type").and_then(text).unwrap_or_default();
        if kind != "vpn" && kind != "wireguard" {
            continue;
        }
        let (Some(uuid), Some(name)) = (
            head.get("uuid").and_then(text),
            head.get("id").and_then(text),
        ) else {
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
