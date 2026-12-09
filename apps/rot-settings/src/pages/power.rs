//! Power: power profile (power-profiles-daemon), battery summary (UPower)
//! and rot-wm's idle handling (`idle.*` of wm.toml, validated by rot-wm:
//! the screen may not go off before the lock).

use crate::backends::power::{Battery, Profiles, battery_text, profile_label};
use crate::live::{Feed, Op};
use crate::model::{Control, Group, Item, Kind, Page, Setting};
use crate::store::Target;

pub const ID: &str = "power";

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
        .keywords(["performance", "balanced", "saver", "battery"]),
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
    let number = |key: &'static str| {
        Kind::Setting(Setting {
            target: Target::Wm,
            key,
            control: Control::Number {
                min: 0.0,
                max: 86_400.0,
                step: 30.0,
                integer: true,
                suffix: " s",
            },
        })
    };
    let lock = Item::new("power.idle-lock", "Lock after", number("idle.lock_after"))
        .describe("Seconds without input; 0 = never, otherwise at least 10.")
        .keywords(["lock", "swaylock", "idle", "screen lock"]);
    let blank = Item::new(
        "power.dpms",
        "Turn the screen off after",
        number("idle.dpms_after"),
    )
    .describe(
        "Seconds without input; 0 = never. Not before the lock time. Videos and other idle \
         inhibitors keep it on.",
    )
    .keywords(["blank", "dpms", "idle", "sleep", "display"]);
    let sleep_lock = Item::new(
        "power.lock-before-sleep",
        "Lock before sleeping",
        Kind::Setting(Setting {
            target: Target::Wm,
            key: "idle.lock_before_sleep",
            control: Control::Switch,
        }),
    )
    .describe("Lock the screen when the computer suspends.")
    .keywords(["lock", "suspend", "sleep", "hibernate"]);
    Page {
        id: ID,
        title: "Power",
        keywords: &["battery", "profile", "sleep", "lock", "energy"],
        groups: vec![
            Group::new("Profile", vec![profile_item]),
            Group::new("Battery", vec![battery_item]),
            Group::new("Screen", vec![lock, blank, sleep_lock]),
        ],
    }
}

