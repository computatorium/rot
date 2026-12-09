//! Network: devices and their state, Wi-Fi networks (scan, connect,
//! disconnect, forget) and airplane mode, through NetworkManager.

use crate::backends::nm::{Ap, DevKind, DevState, Device, NetState};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "network";

fn device_item(d: &Device) -> Item {
    let mut text = d.state.label().to_string();
    if let Some(c) = &d.connection
        && d.state == DevState::Connected
    {
        text = if d.kind == DevKind::Wifi {
            format!("Connected to {c}")
        } else {
            format!("Connected ({c})")
        };
    }
    if let Some(ip) = &d.ip4 {
        text = format!("{text}, {ip}");
    }
    Item::new(
        format!("network.device.{}", d.iface),
        format!("{} {}", d.kind.label(), d.iface),
        Kind::Value(text),
    )
    .keywords(["ethernet", "ip", "address", "interface"])
}

fn ap_text(a: &Ap) -> String {
    let mut parts = vec![a.security.label().to_string(), format!("{}%", a.strength)];
    if a.active {
        parts.push("connected".into());
    } else if a.known {
        parts.push("saved".into());
    }
    parts.join(" \u{b7} ")
}

fn ap_item(a: &Ap) -> Item {
    let id = format!("network.wifi.{}", a.ssid);
    if !a.security.supported() {
        return Item::new(
            id,
            a.ssid.clone(),
            Kind::Value(format!(
                "{}, {}. Connect with nmtui or nmcli.",
                a.security.label(),
                format_args!("{}%", a.strength)
            )),
        );
    }
    let (button, op) = if a.active {
        (
            "Disconnect",
            Op::WifiDisconnect {
                device: a.device.clone(),
            },
        )
    } else {
        (
            "Connect",
            Op::WifiConnect {
                device: a.device.clone(),
                ap: a.path.clone(),
                ssid: a.ssid.clone(),
                security: a.security,
            },
        )
    };
    Item::new(
        id,
        a.ssid.clone(),
        Kind::Do {
            button: button.into(),
            op,
            extra: a.known.then(|| {
                (
                    "Forget".to_string(),
                    Op::WifiForget {
                        ssid: a.ssid.clone(),
                    },
                )
            }),
            enabled: true,
        },
    )
    .describe(ap_text(a))
    .keywords(["wifi", "wireless", "ssid"])
}

pub fn page(feed: &Feed<NetState>) -> Page {
    let groups = match feed {
        Feed::Loading => vec![Group::new(
            "Network",
            vec![Item::new(
                "network.status",
                "Network",
                Kind::Value("Asking NetworkManager\u{2026}".into()),
            )],
        )],
        Feed::Down(e) => vec![Group::new(
            "Network",
            vec![Item::new(
                "network.status",
                "Network",
                Kind::Value(e.clone()),
            )],
        )],
        Feed::Up(n) => up(n),
    };
    Page {
        id: ID,
        title: "Network",
        keywords: &[
            "wifi", "wi-fi", "ethernet", "internet", "airplane", "wireless",
        ],
        groups,
    }
}

fn up(n: &NetState) -> Vec<Group> {
    let mut groups = vec![Group::new(
        "Radios",
        vec![
            Item::new(
                "network.airplane",
                "Airplane mode",
                Kind::Flip {
                    on: n.airplane(),
                    op: Op::Airplane { on: n.airplane() },
                },
            )
            .describe("Turns Wi-Fi and mobile broadband off.")
            .keywords(["flight", "radio", "wifi", "wireless"]),
        ],
    )];
    let devices: Vec<Item> = n.devices.iter().map(device_item).collect();
    groups.push(Group::new(
        "Devices",
        if devices.is_empty() {
            vec![Item::new(
                "network.devices.none",
                "Devices",
                Kind::Value("No network devices".into()),
            )]
        } else {
            devices
        },
    ));
    let has_wifi = n.devices.iter().any(|d| d.kind == DevKind::Wifi);
    if has_wifi {
        let mut items = Vec::new();
        if n.wifi_enabled {
            items.push(Item::new(
                "network.scan",
                "Scan for networks",
                Kind::Do {
                    button: "Scan".into(),
                    op: Op::WifiScan,
                    extra: None,
                    enabled: true,
                },
            ));
            if n.aps.is_empty() {
                items.push(Item::new(
                    "network.wifi.none",
                    "Networks",
                    Kind::Value("No networks found".into()),
                ));
            }
            items.extend(n.aps.iter().map(ap_item));
        } else {
            items.push(Item::new(
                "network.wifi.off",
                "Wi-Fi",
                Kind::Value("Wi-Fi is off (airplane mode)".into()),
            ));
        }
        groups.push(Group::new("Wi-Fi", items));
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::nm::Security;

    fn state() -> NetState {
        NetState {
            wifi_enabled: true,
            wwan_enabled: true,
            devices: vec![
                Device {
                    path: "/d/1".into(),
                    iface: "enp3s0".into(),
                    kind: DevKind::Ethernet,
                    state: DevState::Connected,
                    ip4: Some("192.168.1.5/24".into()),
                    connection: Some("Wired connection 1".into()),
                },
                Device {
                    path: "/d/2".into(),
                    iface: "wlan0".into(),
                    kind: DevKind::Wifi,
                    state: DevState::Disconnected,
                    ip4: None,
                    connection: None,
                },
            ],
            aps: vec![
                Ap {
                    path: "/ap/1".into(),
                    device: "/d/2".into(),
                    ssid: "Home".into(),
                    strength: 70,
                    security: Security::WpaPsk,
                    active: false,
                    known: true,
                },
                Ap {
                    path: "/ap/2".into(),
                    device: "/d/2".into(),
                    ssid: "Office".into(),
                    strength: 50,
                    security: Security::Enterprise,
                    active: false,
                    known: false,
                },
            ],
        }
    }

    #[test]
    fn devices_show_state_and_address() {
        let p = page(&Feed::Up(state()));
        let wired = &p.groups[1].items[0];
        assert_eq!(wired.label, "Wired enp3s0");
        assert!(
            matches!(&wired.kind, Kind::Value(v) if v == "Connected (Wired connection 1), 192.168.1.5/24")
        );
    }

    #[test]
    fn networks_offer_connect_and_forget_and_enterprise_points_to_nmcli() {
        let p = page(&Feed::Up(state()));
        let wifi = &p.groups[2].items;
        let home = wifi.iter().find(|i| i.label == "Home").unwrap();
        assert!(home.description.contains("WPA/WPA2"));
        assert!(home.description.contains("saved"));
        assert!(matches!(
            &home.kind,
            Kind::Do { button, op: Op::WifiConnect { ssid, .. }, extra: Some((f, _)), .. }
                if button == "Connect" && ssid == "Home" && f == "Forget"
        ));
        let office = wifi.iter().find(|i| i.label == "Office").unwrap();
        assert!(matches!(&office.kind, Kind::Value(v) if v.contains("nmtui or nmcli")));
    }

    #[test]
    fn airplane_mode_hides_networks() {
        let mut n = state();
        n.wifi_enabled = false;
        n.wwan_enabled = false;
        let p = page(&Feed::Up(n));
        assert!(matches!(
            &p.groups[0].items[0].kind,
            Kind::Flip { on: true, .. }
        ));
        assert!(matches!(&p.groups[2].items[0].kind, Kind::Value(v) if v.contains("off")));
    }

    #[test]
    fn no_networkmanager_is_one_line() {
        let p = page(&Feed::Down("NetworkManager is not running".into()));
        assert_eq!(p.groups.len(), 1);
    }
}
