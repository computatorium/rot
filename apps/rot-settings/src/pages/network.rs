use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use rot_desktop::nm::{Ap, DevKind, DevState, Device, NetState};
use rot_desktop::nm::{Vpn, VpnState};
use rot_desktop::nm_vpn;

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
    if let Some(f) = d.failure {
        text = format!("{text}. {}", f.explain());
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
                "WEP, {}%. WEP can be broken in minutes and is not supported. Ask the network owner for WPA2 or WPA3.",
                a.strength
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
                hidden: false,
                all_users: false,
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
    let mut groups = match feed {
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
    if let Some(rot) = crate::schemas::find("rot") {
        groups.push(Group::new(
            "Privacy",
            crate::schemas::group_items(rot, "network"),
        ));
    }
    Page {
        id: ID,
        title: "Network",
        keywords: &[
            "wifi", "wi-fi", "ethernet", "internet", "airplane", "wireless", "dns",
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
    let mut devices: Vec<Item> = n.devices.iter().map(device_item).collect();
    devices.extend(
        n.devices
            .iter()
            .filter(|d| d.kind == DevKind::Ethernet)
            .map(|d| {
                Item::new(
                    format!("network.8021x.{}", d.iface),
                    format!("Wired 802.1X on {}", d.iface),
                    Kind::Do {
                        button: "Set up\u{2026}".into(),
                        op: Op::AskWiredEap {
                            device: d.path.clone(),
                            name: format!("{} (802.1X)", d.iface),
                        },
                        extra: None,
                        enabled: true,
                    },
                )
                .describe("Sign in to a wired network that asks for a user name or certificate.")
                .keywords(["802.1x", "eap", "enterprise", "ethernet", "radius"])
            }),
    );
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
            if let Some(d) = n.devices.iter().find(|d| d.kind == DevKind::Wifi) {
                items.push(
                    Item::new(
                        "network.wifi.hidden",
                        "Join a hidden network",
                        Kind::Do {
                            button: "Join\u{2026}".into(),
                            op: Op::AskHiddenWifi {
                                device: d.path.clone(),
                            },
                            extra: None,
                            enabled: true,
                        },
                    )
                    .describe("For a network that does not announce its name.")
                    .keywords(["hidden", "ssid", "wifi"]),
                );
            }
        } else {
            items.push(Item::new(
                "network.wifi.off",
                "Wi-Fi",
                Kind::Value("Wi-Fi is off (airplane mode)".into()),
            ));
        }
        groups.push(Group::new("Wi-Fi", items));
    }
    if let Some(d) = n.devices.iter().find(|d| d.kind == DevKind::Wifi) {
        groups.push(Group::new(
            "Share",
            vec![
                Item::new(
                    "network.hotspot",
                    "Wi-Fi hotspot",
                    Kind::Do {
                        button: "Set up\u{2026}".into(),
                        op: Op::AskHotspot {
                            device: d.path.clone(),
                        },
                        extra: None,
                        enabled: n.wifi_enabled,
                    },
                )
                .describe("Share this computer's internet connection over Wi-Fi.")
                .keywords(["hotspot", "tethering", "share", "access point"]),
            ],
        ));
    }
    if !n.saved.is_empty() {
        groups.push(Group::new(
            "Saved connections",
            n.saved
                .iter()
                .map(|s| {
                    Item::new(
                        format!("network.saved.{}", s.uuid),
                        s.name.clone(),
                        Kind::Do {
                            button: "Edit\u{2026}".into(),
                            op: Op::AskConnection {
                                uuid: s.uuid.clone(),
                            },
                            extra: None,
                            enabled: true,
                        },
                    )
                    .describe("Automatic connection, data use, IP address, DNS, MTU, hardware address and proxy.")
                    .keywords(["static", "ip", "dns", "mtu", "metered", "mac", "proxy", "autoconnect"])
                })
                .collect(),
        ));
    }
    groups.push(Group::new("VPN", vpn_items(&n.vpns)));
    groups
}

fn vpn_items(vpns: &[Vpn]) -> Vec<Item> {
    let mut items: Vec<Item> = vpns
        .iter()
        .map(|v| {
            let (button, op) = match v.state {
                VpnState::Off => (
                    "Connect",
                    Op::VpnConnect {
                        uuid: v.uuid.clone(),
                    },
                ),
                VpnState::Connecting | VpnState::On => (
                    "Disconnect",
                    Op::VpnDisconnect {
                        uuid: v.uuid.clone(),
                    },
                ),
            };
            let state = match v.state {
                VpnState::Off => "not connected",
                VpnState::Connecting => "connecting",
                VpnState::On => "connected",
            };
            Item::new(
                format!("network.vpn.{}", v.uuid),
                v.name.clone(),
                Kind::Do {
                    button: button.into(),
                    op,
                    extra: Some((
                        "Remove".to_string(),
                        Op::VpnRemove {
                            uuid: v.uuid.clone(),
                        },
                    )),
                    enabled: true,
                },
            )
            .describe(format!("{} \u{b7} {state}", v.kind()))
            .keywords(["vpn", "wireguard", "openvpn", "tunnel"])
        })
        .collect();
    if items.is_empty() {
        items.push(Item::new(
            "network.vpn.none",
            "VPN",
            Kind::Value("No VPN connections are set up.".into()),
        ));
    }
    items.push(
        Item::new(
            "network.vpn.add",
            "Add a connection",
            Kind::Do {
                button: "Add\u{2026}".into(),
                op: Op::AskVpnAdd,
                extra: None,
                enabled: true,
            },
        )
        .describe("WireGuard, OpenVPN or IPsec.")
        .keywords(["vpn", "wireguard", "openvpn", "ipsec"]),
    );
    let missing: Vec<String> = nm_vpn::Kind::ALL
        .iter()
        .filter(|k| !k.installed())
        .filter_map(|k| Some(format!("{} (group {})", k.label(), k.group()?)))
        .collect();
    if !missing.is_empty() {
        items.push(Item::new(
            "network.vpn.plugins",
            "Optional VPN types",
            Kind::Value(format!(
                "Not installed: {}. Install a group from Software or with `rot group add`.",
                missing.join("; ")
            )),
        ));
    }
    items.push(
        Item::new(
            "network.vpn.import",
            "Import a connection",
            Kind::Do {
                button: "Import\u{2026}".into(),
                op: Op::AskVpnImport,
                extra: None,
                enabled: true,
            },
        )
        .describe("An OpenVPN .ovpn file or a WireGuard .conf file.")
        .keywords(["vpn", "wireguard", "openvpn", "import"]),
    );
    items
}
