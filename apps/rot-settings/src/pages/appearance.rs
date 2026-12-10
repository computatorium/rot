use crate::model::{Group, Item, Page};
use crate::schemas;

pub const ID: &str = "appearance";

fn rot_item(path: &str) -> Item {
    schemas::item_of("rot", path)
}

pub fn page() -> Page {
    Page {
        id: ID,
        title: "Appearance",
        keywords: &["theme", "look", "style"],
        groups: vec![
            Group::new(
                "Colours",
                vec![
                    rot_item("appearance.palette")
                        .keywords(["theme", "colour", "color", "scheme", "base16", "base24"]),
                    rot_item("appearance.mode").keywords([
                        "dark mode",
                        "light mode",
                        "night",
                        "theme",
                    ]),
                    rot_item("appearance.accent").keywords([
                        "colour",
                        "color",
                        "highlight",
                        "focus",
                        "hex",
                    ]),
                ],
            ),
            Group::new(
                "Text",
                [
                    "appearance.font",
                    "appearance.size",
                    "appearance.mono_font",
                    "appearance.document_font",
                    "appearance.ligatures",
                ]
                .map(rot_item)
                .into(),
            ),
            Group::new(
                "Spacing and motion",
                [
                    "appearance.density",
                    "appearance.motion",
                    "appearance.motion_ms",
                    "appearance.easing",
                    "appearance.icon_theme",
                ]
                .map(rot_item)
                .into(),
            ),
        ],
    }
}
