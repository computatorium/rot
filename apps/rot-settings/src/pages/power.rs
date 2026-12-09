//! Power: power profile (power-profiles-daemon), battery summary (UPower)
//! and the screen blank timeout (`general.dpms_timeout` of wm.toml).
//!
//! ROT-GAP(settings-idle-lock): the idle lock timeout is an argument of the
//! swayidle line in wm.toml's `autostart.commands`; editing it needs a
//! structured idle configuration in rot-wm. Until then the page shows the
//! line's file and opens it for editing.

use crate::backends::power::{Battery, Profiles, battery_text, profile_label};
use crate::live::{Feed, Op};
use crate::model::{Action, Control, Group, Item, Kind, Page, Setting};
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
    let blank = Item::new(
        "power.dpms",
        "Turn the screen off after",
        Kind::Setting(Setting {
            target: Target::Wm,
            key: "general.dpms_timeout",
            control: Control::Number {
                min: 0.0,
                max: 86_400.0,
                step: 30.0,
                integer: true,
                suffix: " s",
            },
        }),
    )
    .describe("Seconds without input; 0 = never. Videos and other idle inhibitors keep it on.")
    .keywords(["blank", "dpms", "idle", "sleep", "display"]);
    let lock = Item::new(
        "power.idle-lock",
        "Lock after",
        Kind::Action {
            action: Action::EditWmToml,
            button: "Edit in wm.toml".into(),
        },
    )
    .describe(
        "The idle lock is the swayidle line in [autostart] commands (default: 10 minutes); \
         change its timeout there.",
    )
    .keywords(["lock", "swaylock", "swayidle", "idle"]);
    Page {
        id: ID,
        title: "Power",
        keywords: &["battery", "profile", "sleep", "lock", "energy"],
        groups: vec![
            Group::new("Profile", vec![profile_item]),
            Group::new("Battery", vec![battery_item]),
            Group::new("Screen", vec![blank, lock]),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_radio_selects_the_active_one() {
        let p = Profiles {
            available: vec![
                "power-saver".into(),
                "balanced".into(),
                "performance".into(),
            ],
            active: "balanced".into(),
            degraded: None,
        };
        let page = page(&Feed::Up(p), &None);
        let it = &page.groups[0].items[0];
        assert!(matches!(
            &it.kind,
            Kind::Pick { selected: Some(1), radio: true, options, ops }
                if options[0] == "Power saver" && ops[2] == Op::Profile("performance".into())
        ));
        assert!(matches!(&page.groups[1].items[0].kind, Kind::Value(v) if v == "No battery"));
    }

    #[test]
    fn dpms_timeout_is_a_validated_wm_setting() {
        let page = page(
            &Feed::Down("power-profiles-daemon is not running".into()),
            &None,
        );
        let it = &page.groups[2].items[0];
        assert!(matches!(
            &it.kind,
            Kind::Setting(Setting {
                target: Target::Wm,
                key: "general.dpms_timeout",
                ..
            })
        ));
        assert!(
            matches!(&page.groups[0].items[0].kind, Kind::Value(v) if v.contains("not running"))
        );
    }
}
