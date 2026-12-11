use std::path::Path;

use crate::backends::fingerprint;
use crate::live::Op;
use crate::model::{Group, Item, Kind, Page, Toggle};
use crate::schemas;
use crate::sys::FIREWALL;
use rot_core::service::UnitState;

pub const ID: &str = "privacy";

const LOCATION_AGENT: &str = "/usr/lib/geoclue-2.0/demos/agent";

fn from(component: &str, paths: &[&str]) -> Vec<Item> {
    schemas::find(component)
        .map(|s| schemas::items(s, paths))
        .unwrap_or_default()
}

fn action(id: &str, label: &str, button: &str, op: Op, text: &str) -> Item {
    Item::new(
        id,
        label,
        Kind::Do {
            button: button.into(),
            op,
            extra: None,
            enabled: true,
        },
    )
    .describe(text)
}

fn firewall(state: &Option<Result<UnitState, String>>) -> Item {
    let id = "privacy.firewall";
    let label = "Firewall";
    match state {
        None => Item::new(id, label, Kind::Value("Reading\u{2026}".into())),
        Some(Err(e)) => Item::new(id, label, Kind::Value(e.clone())),
        Some(Ok(UnitState::NotInstalled)) => Item::new(
            id,
            label,
            Kind::Value(format!("{FIREWALL} is not installed (the firewall group).")),
        ),
        Some(Ok(UnitState::Other(s))) => {
            Item::new(id, label, Kind::Value(format!("{FIREWALL}: {s}")))
        }
        Some(Ok(s)) => Item::new(
            id,
            label,
            Kind::Switch {
                toggle: Toggle::Firewall,
                on: *s == UnitState::Enabled,
            },
        )
        .describe(
            "Drops unsolicited inbound connections. Replies, ICMP, DHCPv6 and mDNS still pass. Asks for your password (polkit).",
        )
        .keywords(["nftables", "network", "ports", "block", "incoming"]),
    }
}

fn fingerprint() -> Vec<Item> {
    if !fingerprint::installed() {
        return vec![Item::new(
            "privacy.fingerprint.missing",
            "Fingerprint reader",
            Kind::Value(
                "Install the fingerprint group (fprintd) to use a fingerprint reader.".into(),
            ),
        )];
    }
    let on = fingerprint::lock_on();
    vec![
        Item::new(
            "privacy.fingerprint.enroll",
            "Fingerprints",
            Kind::Do {
                button: "Enroll a finger".into(),
                op: Op::FingerprintEnroll,
                extra: Some(("Remove all".into(), Op::FingerprintRemove)),
                enabled: true,
            },
        )
        .describe("Scan a finger in a terminal. Removing deletes every fingerprint stored for you.")
        .keywords(["biometric", "fprintd", "touch id", "reader"]),
        Item::new(
            "privacy.fingerprint.use",
            "Unlock the lock screen with a fingerprint",
            Kind::Do {
                button: if on { "Turn off" } else { "Turn on" }.into(),
                op: Op::FingerprintLock { on: !on },
                extra: None,
                enabled: true,
            },
        )
        .describe(if on {
            "The lock screen takes your password first. Press Enter on an empty password, then touch the reader. The sign-in screen never uses it. Asks for your password (polkit)."
        } else {
            "Let the lock screen accept an enrolled finger: press Enter on an empty password, then touch the reader. Passwords still work first, and the sign-in screen never uses the fingerprint. Asks for your password (polkit)."
        })
        .keywords(["biometric", "fprintd", "lock"]),
    ]
}

pub fn page(state: &Option<Result<UnitState, String>>) -> Page {
    let location = if Path::new(LOCATION_AGENT).exists() {
        from("wm", &["privacy.location"])
    } else {
        vec![Item::new(
            "privacy.location.missing",
            "Location services",
            Kind::Value("Install geoclue to let applications use your location.".into()),
        )]
    };
    let mut recent = from("rot", &["privacy.recent_days"]);
    recent.push(action(
        "privacy.clear-recent",
        "Recent files",
        "Clear list",
        Op::ClearRecent,
        "Forget every file in the recent files list now.",
    ));
    let mut cleanup = from("rot", &["privacy.trash_days", "privacy.temp_days"]);
    cleanup.push(action(
        "privacy.clean-now",
        "Apply the clean-up rules",
        "Clean now",
        Op::CleanNow,
        "The rules run at login and every few hours. This runs them now.",
    ));
    Page {
        id: ID,
        title: "Privacy & security",
        keywords: &[
            "location",
            "geoclue",
            "recent",
            "history",
            "lock",
            "screen lock",
            "trash",
            "temporary",
            "firewall",
            "trusted",
            "clipboard",
            "screen capture",
            "security",
        ],
        groups: vec![
            Group::new("Firewall", vec![firewall(state)]),
            Group::new("Location", location),
            Group::new(
                "Screen lock",
                from(
                    "wm",
                    &[
                        "idle.lock_after",
                        "idle.lock_before_sleep",
                        "idle.lock_command",
                    ],
                ),
            ),
            Group::new("Fingerprint", fingerprint()),
            Group::new("Trusted programs", from("wm", &["privacy.trusted_clients"])),
            Group::new("Recent files", recent),
            Group::new("Trash and temporary files", cleanup),
        ],
    }
}
