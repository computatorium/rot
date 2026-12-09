use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "accessibility";

pub fn page() -> Page {
    let wm = |paths: &[&str]| {
        schemas::find("wm")
            .map(|s| schemas::items(s, paths))
            .unwrap_or_default()
    };
    Page {
        id: ID,
        title: "Accessibility",
        keywords: &[
            "a11y",
            "screen reader",
            "contrast",
            "magnify",
            "magnifier",
            "zoom",
            "orca",
            "large text",
            "sticky keys",
            "slow keys",
            "bounce keys",
            "on-screen keyboard",
        ],
        groups: vec![
            Group::new(
                "Seeing",
                ["appearance.size", "appearance.density", "appearance.mode"]
                    .map(|p| schemas::item_of("rot", p))
                    .into(),
            ),
            Group::new(
                "Motion",
                ["appearance.motion", "appearance.motion_ms"]
                    .map(|p| schemas::item_of("rot", p))
                    .into(),
            ),
            Group::new("Screen reader", wm(&["accessibility.screen_reader"])),
            Group::new(
                "Magnifier",
                wm(&[
                    "accessibility.magnifier_step",
                    "accessibility.magnifier_max",
                ]),
            ),
            Group::new("Pointer", wm(&["input.cursor.size", "input.cursor.theme"])),
            Group::new(
                "Keyboard assistance",
                wm(&[
                    "accessibility.sticky_keys",
                    "accessibility.slow_keys_ms",
                    "accessibility.bounce_keys_ms",
                    "accessibility.on_screen_keyboard",
                ]),
            ),
            Group::new(
                "Typing",
                wm(&["input.keyboard.repeat_delay", "input.keyboard.repeat_rate"]),
            ),
        ],
    }
}
