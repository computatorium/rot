use crate::backends::power::{Battery, Profiles, battery_text, profile_label};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "power";

const BALANCED: &str = "balanced";

pub fn page(profiles: &Feed<Profiles>, battery: &Option<Battery>) -> Page {
    let profile_item = match profiles {
        Feed::Loading => Item::new(
            "power.profile",
            "Power profile",
            Kind::Value("Asking power-profiles-daemon\u{2026}".into()),
        ),
        Feed::Down(e) => Item::new("power.profile", "Power profile", Kind::Value(e.clone())),
        Feed::Up(p) => Item::new(
            "power.profile",
            "Power profile",
            Kind::Pick {
                options: p.available.iter().map(|n| profile_label(n)).collect(),
                selected: p.available.iter().position(|n| *n == p.active),
                radio: true,
                ops: p.available.iter().map(|n| Op::Profile(n.clone())).collect(),
            },
        )
        .describe(match &p.degraded {
            Some(why) => format!("Performance is limited: {why}."),
            None => "Trade speed against battery life and heat.".to_string(),
        })
        .keywords(["performance", "balanced", "saver", "battery"])
        .fallback(
            Op::Profile(BALANCED.into()),
            profile_label(BALANCED),
            p.active != BALANCED,
        ),
    };
    let battery_item = Item::new(
        "power.battery",
        "Battery",
        Kind::Value(match battery {
            Some(b) => battery_text(b),
            None => "No battery".into(),
        }),
    )
    .keywords(["charge", "charging"]);
    let mut battery_items = vec![battery_item];
    if !rot_core::charge::supported().is_empty() {
        battery_items.extend(
            crate::schemas::find("shell")
                .map(|s| crate::schemas::items(s, &["battery.charge_limit"]))
                .unwrap_or_default(),
        );
    }
    Page {
        id: ID,
        title: "Power",
        keywords: &["battery", "profile", "sleep", "energy", "screen off"],
        groups: vec![
            Group::new("Profile", vec![profile_item]),
            Group::new("Battery", battery_items),
            Group::new(
                "Screen",
                crate::schemas::find("wm")
                    .map(|wm| {
                        crate::schemas::items(
                            wm,
                            &[
                                "idle.dpms_after",
                                "idle.suspend_after_battery",
                                "idle.suspend_after_ac",
                            ],
                        )
                    })
                    .unwrap_or_default(),
            ),
        ],
    }
}
