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
                vec![
                    rot_item("appearance.font"),
                    rot_item("appearance.size").keywords([
                        "large text",
                        "text size",
                        "zoom",
                        "accessibility",
                    ]),
                    rot_item("appearance.mono_font"),
                    rot_item("appearance.document_font"),
                    rot_item("appearance.ligatures"),
                ],
            ),
            Group::new(
                "Spacing and motion",
                vec![
                    rot_item("appearance.density").keywords([
                        "compact",
                        "spacious",
                        "accessibility",
                    ]),
                    rot_item("appearance.motion").keywords([
                        "reduce motion",
                        "animations",
                        "accessibility",
                    ]),
                    rot_item("appearance.motion_ms"),
                    rot_item("appearance.easing"),
                    rot_item("appearance.sweep_ms"),
                    rot_item("appearance.spring_ms"),
                    rot_item("appearance.icon_theme"),
                ],
            ),
        ],
    }
}
