//! NetworkManager on a shared system-bus connection: names, uncached
//! proxies and the primary connection (rot-shell's network module);
//! Settings' Network page builds its device and access point view on the
//! same pieces.

use zbus::Connection;
use zbus::zvariant::OwnedObjectPath;

use crate::abus::{uncached, watch};
use crate::backend::Reporter;

pub const NM: &str = "org.freedesktop.NetworkManager";
pub const NM_PATH: &str = "/org/freedesktop/NetworkManager";
pub const I_NM: &str = "org.freedesktop.NetworkManager";
pub const I_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
pub const I_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
pub const I_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
pub const I_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";

/// A proxy for a NetworkManager object that reads every property from the
/// bus.
pub async fn proxy<'a>(
    conn: &Connection,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    uncached(conn, NM, path, iface).await
}

/// NetworkManager's "no object" path `/` as `None`.
pub fn object(p: OwnedObjectPath) -> Option<String> {
    (p.as_str() != "/").then(|| p.to_string())
}

/// Signals below NetworkManager's path: `PropertiesChanged` only, or
/// every signal (devices and access points appearing and going too).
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

/// The connection NetworkManager routes through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Primary {
    Offline,
    Wired,
    /// Wi-Fi with the access point's signal strength in percent.
    Wifi(u8),
    /// Anything else, by connection name.
    Other(String),
}

/// The strength of a wireless device's access point, if it has one.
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

/// Read the primary connection.
pub async fn primary(conn: &Connection) -> zbus::Result<Primary> {
    let nm = proxy(conn, NM_PATH, I_NM).await?;
    let Some(path) = object(nm.get_property("PrimaryConnection").await?) else {
        return Ok(Primary::Offline);
    };
    let active = proxy(conn, &path, I_ACTIVE).await?;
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

/// Watch the primary connection: `send` gets every change (`None`:
/// NetworkManager is not running or unusable); returns `Err` when the
/// connection is gone, `Ok` once `send` returns false.
pub async fn watch_primary(
    conn: &Connection,
    program: &'static str,
    label: &'static str,
    send: impl Fn(Option<Primary>) -> bool,
) -> Result<(), String> {
    let mut rep = Reporter::new(program, label);
    watch(
        conn,
        &mut rep,
        NM,
        vec![rule(true)?],
        async |c: &Connection| primary(c).await.map_err(|e| e.to_string()),
        send,
    )
    .await
}
