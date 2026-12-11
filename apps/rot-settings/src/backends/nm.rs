use std::collections::HashMap;

use rot_desktop::abus::watch;
use rot_desktop::backend::Reporter;
use rot_desktop::nm::{
    I_CONNECTION, I_DEVICE, I_NM, I_WIRELESS, NM, NM_PATH, proxy, read, saved_wifi,
};
use rot_sys::secret::Secret;
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

use crate::live::{Op, Update};

pub use rot_desktop::nm::{Ap, DevKind, DevState, Device, NetState, Security};

pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    let rule = rot_desktop::nm::rule(false)?;
    let mut rep = Reporter::new("rot-settings", "network");
    watch(
        conn,
        &mut rep,
        NM,
        vec![rule],
        async |c: &Connection| read(c).await.map_err(|e| e.to_string()),
        |n| {
            waker.send_latest(
                "net",
                Update::Net(n.ok_or_else(|| "NetworkManager is not running".to_string())),
            )
        },
    )
    .await
}

fn failed(what: &str, e: zbus::Error) -> String {
    format!("{what}: {e}")
}

fn path(s: &str) -> Result<OwnedObjectPath, String> {
    OwnedObjectPath::try_from(s).map_err(|e| format!("bad object path {s:?}: {e}"))
}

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

pub async fn act(conn: &Connection, op: &Op, secret: Option<&Secret>) -> Result<(), String> {
    let nm = |e| failed("NetworkManager", e);
    match op {
        Op::Airplane { on } => {
            let p = proxy(conn, NM_PATH, I_NM).await.map_err(nm)?;
            p.set_property("WirelessEnabled", !on)
                .await
                .map_err(|e| format!("NetworkManager: {e}"))?;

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
        Op::VpnConnect { uuid } => rot_desktop::nm::vpn_connect(conn, uuid).await,
        Op::VpnDisconnect { uuid } => rot_desktop::nm::vpn_disconnect(conn, uuid).await,
        Op::VpnRemove { uuid } => rot_desktop::nm::vpn_delete(conn, uuid).await,
        _ => Ok(()),
    }
}
