//! Bluetooth: adapter power and visibility, scanning, and the devices
//! (pair, connect, disconnect, trust, remove), through BlueZ.

use crate::backends::bluez::{Adapter, AgentEvent, AskKind, BtDevice, BtState};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "bluetooth";

fn line(text: &str) -> Vec<Group> {
    vec![Group::new(
        "Bluetooth",
        vec![Item::new(
            "bluetooth.status",
            "Bluetooth",
            Kind::Value(text.into()),
        )],
    )]
}

pub fn page(feed: &Feed<BtState>) -> Page {
    let groups = match feed {
        Feed::Loading => line("Asking the Bluetooth service\u{2026}"),
        Feed::Down(e) => line(e),
        Feed::Up(BtState { adapter: None, .. }) => line("No Bluetooth adapter found."),
        Feed::Up(BtState {
            adapter: Some(a),
            devices,
        }) => up(a, devices),
    };
    Page {
        id: ID,
        title: "Bluetooth",
        keywords: &["bluetooth", "headphones", "pair", "wireless", "speaker"],
        groups,
    }
}

fn up(a: &Adapter, devices: &[BtDevice]) -> Vec<Group> {
    let mut adapter = vec![
        Item::new(
            "bluetooth.power",
            "Bluetooth",
            Kind::Flip {
                on: a.powered,
                op: Op::BtPower {
                    adapter: a.path.clone(),
                    on: a.powered,
                },
            },
        )
        .describe(format!("Adapter {}.", a.name))
        .keywords(["radio", "adapter", "on", "off"]),
    ];
    if a.powered {
        adapter.push(
            Item::new(
                "bluetooth.discoverable",
                "Visible to other devices",
                Kind::Flip {
                    on: a.discoverable,
                    op: Op::BtDiscoverable {
                        adapter: a.path.clone(),
                        on: a.discoverable,
                    },
                },
            )
            .describe(
                "Lets other devices find this computer; BlueZ turns it off again after a while.",
            )
            .keywords(["discoverable", "visible"]),
        );
        adapter.push(
            Item::new(
                "bluetooth.scan",
                "Look for devices",
                Kind::Do {
                    button: if a.discovering { "Stop" } else { "Scan" }.into(),
                    op: Op::BtScan {
                        adapter: a.path.clone(),
                        on: !a.discovering,
                    },
                    extra: None,
                    enabled: true,
                },
            )
            .describe(if a.discovering {
                "Scanning\u{2026} new devices appear below."
            } else {
                "Put the device in pairing mode, then scan."
            })
            .keywords(["discover", "scan", "search"]),
        );
    }
    let mut groups = vec![Group::new("Adapter", adapter)];
    if !a.powered {
        groups.push(Group::new(
            "Devices",
            vec![Item::new(
                "bluetooth.off",
                "Devices",
                Kind::Value("Bluetooth is off.".into()),
            )],
        ));
        return groups;
    }
    if devices.is_empty() {
        groups.push(Group::new(
            "Devices",
            vec![Item::new(
                "bluetooth.none",
                "Devices",
                Kind::Value("No devices yet. Scan to find some.".into()),
            )],
        ));
    }
    groups.extend(devices.iter().map(|d| device_group(a, d)));
    groups
}

/// "Headset, paired, connected, battery 80%".
pub fn device_text(d: &BtDevice) -> String {
    let mut parts = vec![d.category().to_string()];
    parts.push(if d.paired { "paired" } else { "not paired" }.into());
    if d.connected {
        parts.push("connected".into());
    }
    if let Some(b) = d.battery {
        parts.push(format!("battery {b}%"));
    }
    parts.join(", ")
}

fn device_group(a: &Adapter, d: &BtDevice) -> Group {
    let id = |s: &str| format!("bluetooth.{}.{s}", d.address);
    let status = Item::new(id("status"), d.name.clone(), Kind::Value(device_text(d)))
        .keywords([d.address.clone()]);
    let (button, op) = match (d.paired, d.connected) {
        (false, _) => (
            "Pair",
            Op::BtPair {
                device: d.path.clone(),
            },
        ),
        (true, true) => (
            "Disconnect",
            Op::BtDisconnect {
                device: d.path.clone(),
            },
        ),
        (true, false) => (
            "Connect",
            Op::BtConnect {
                device: d.path.clone(),
            },
        ),
    };
    let act = Item::new(
        id("act"),
        format!("{}: actions", d.name),
        Kind::Do {
            button: button.into(),
            op,
            extra: Some((
                "Remove".into(),
                Op::BtRemove {
                    adapter: a.path.clone(),
                    device: d.path.clone(),
                },
            )),
            enabled: true,
        },
    );
    let mut items = vec![status, act];
    if d.paired {
        items.push(
            Item::new(
                id("trust"),
                format!("Trust {}", d.name),
                Kind::Flip {
                    on: d.trusted,
                    op: Op::BtTrust {
                        device: d.path.clone(),
                        on: d.trusted,
                    },
                },
            )
            .describe("A trusted device may connect on its own."),
        );
    }
    Group::new(d.name.clone(), items)
}

/// What a pairing agent event says to the user (`name` is the device's
/// name; the address of the device when unknown).
pub fn event_text(name: &str, e: &AgentEvent) -> Option<String> {
    match e {
        AgentEvent::ShowPasskey {
            passkey, entered, ..
        } => Some(format!(
            "Type {passkey:06} on {name} ({entered} of 6 entered)."
        )),
        AgentEvent::ShowPin { pin, .. } => Some(format!("Type the PIN {pin} on {name}.")),
        AgentEvent::Ask { .. } | AgentEvent::Cancelled(_) => None,
    }
}

/// The question of a request.
pub fn ask_text(name: &str, kind: &AskKind) -> (&'static str, String) {
    match kind {
        AskKind::Confirm { passkey } => (
            "Pair with this device?",
            format!("Does {name} show the code {passkey:06}?"),
        ),
        AskKind::Pin => (
            "PIN code",
            format!("Enter the PIN code for {name} (often 0000)."),
        ),
        AskKind::Passkey => (
            "Passkey",
            format!("Enter the passkey for {name} (up to six digits)."),
        ),
    }
}

