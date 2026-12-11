use rot_desktop::abus::watch;
use rot_desktop::backend::Reporter;
use rot_desktop::nm::{self, Latch, NM, Security, read_with};
use rot_sys::secret::Secret;
use rot_ui::Waker;
use zbus::Connection;

use crate::live::{Op, Update};

pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    let rule = rot_desktop::nm::rule(false)?;
    let mut rep = Reporter::new("rot-settings", "network");
    let latch = Latch::default();
    let watching = watch(
        conn,
        &mut rep,
        NM,
        vec![rule],
        async |c: &Connection| read_with(c, &latch).await.map_err(|e| e.to_string()),
        |n| {
            waker.send_latest(
                "net",
                Update::Net(n.ok_or_else(|| "NetworkManager is not running".to_string())),
            )
        },
    );
    futures_lite::future::or(watching, latch.track(conn)).await
}

pub async fn act(conn: &Connection, op: &Op, secret: Option<&Secret>) -> Result<(), String> {
    match op {
        Op::Airplane { on } => nm::set_airplane(conn, *on).await,
        Op::WifiScan => nm::wifi_scan(conn).await,
        Op::WifiConnect {
            device,
            ap,
            ssid,
            security,
            hidden,
            all_users,
        } => {
            nm::wifi_join(
                conn,
                &nm::Join {
                    device,
                    ap: Some(ap),
                    ssid,
                    security: *security,
                    hidden: *hidden,
                    all_users: *all_users,
                    credential: secret.map_or(nm::Credential::None, nm::Credential::Password),
                },
            )
            .await
        }
        Op::WifiEnterprise {
            device,
            ap,
            ssid,
            hidden,
            all_users,
            eap,
        } => {
            nm::wifi_join(
                conn,
                &nm::Join {
                    device,
                    ap: Some(ap),
                    ssid,
                    security: Security::Enterprise,
                    hidden: *hidden,
                    all_users: *all_users,
                    credential: nm::Credential::Eap(eap),
                },
            )
            .await
        }
        Op::WiredEnterprise {
            device,
            name,
            all_users,
            eap,
        } => nm::wired_connect_8021x(conn, device, name, eap, *all_users).await,
        Op::WifiDisconnect { device } => nm::wifi_disconnect(conn, device).await,
        Op::WifiForget { ssid } => nm::wifi_forget(conn, ssid).await,
        Op::VpnConnect { uuid } => nm::vpn_connect(conn, uuid).await,
        Op::VpnDisconnect { uuid } => nm::vpn_disconnect(conn, uuid).await,
        Op::VpnRemove { uuid } => nm::vpn_delete(conn, uuid).await,
        Op::ConnectionApply { uuid, props } => rot_desktop::nm_conn::apply(conn, uuid, props)
            .await
            .map_err(|e| e.to_string()),
        Op::Hotspot {
            device,
            ssid,
            password,
        } => rot_desktop::nm_conn::hotspot(conn, device, ssid, password)
            .await
            .map_err(|e| e.to_string()),
        Op::VpnAdd { spec } => rot_desktop::nm_vpn::add(conn, spec).await,
        _ => Ok(()),
    }
}
