//! Windows: the `[general]` keys of `wm.toml` that exist today. rot-wm
//! re-reads the file on the IPC `reload` action.
//!
//! There is no focus-follows-mouse key in `wm.toml`, so none is offered.

use crate::model::{Choice, Control, Group, Item, Kind, Page, Setting};
use crate::store::Target;

pub const ID: &str = "windows";

fn setting(key: &'static str, control: Control) -> Kind {
    Kind::Setting(Setting {
        target: Target::Wm,
        key,
        control,
    })
}

fn px(min: f64, max: f64) -> Control {
    Control::Number {
        min,
        max,
        step: 1.0,
        integer: true,
        suffix: " px",
    }
}

/// Layout names as rot-wm accepts them, with a label.
pub const LAYOUTS: [(&str, &str); 13] = [
    ("tile", "Tile (master left)"),
    ("tile_right", "Tile (master right)"),
    ("tile_top", "Tile (master top)"),
    ("tile_bottom", "Tile (master bottom)"),
    ("centered_master", "Centered master"),
    ("grid", "Grid"),
    ("columns", "Columns"),
    ("rows", "Rows"),
    ("monocle", "Monocle (one window)"),
    ("dwindle", "Dwindle"),
    ("spiral", "Spiral"),
    ("deck", "Deck"),
    ("tree", "Tree"),
];

pub fn page() -> Page {
    Page {
        id: ID,
        title: "Windows",
        keywords: &["compositor", "tiling", "rot-wm"],
        groups: vec![
            Group::new(
                "Gaps and borders",
                vec![
                    Item::new(
                        "windows.gaps_inner",
                        "Gap between windows",
                        setting("general.gaps_inner", px(0.0, 256.0)),
                    )
                    .keywords(["gaps", "spacing", "margin", "padding"]),
                    Item::new(
                        "windows.gaps_outer",
                        "Gap around the screen edge",
                        setting("general.gaps_outer", px(0.0, 256.0)),
                    )
                    .keywords(["gaps", "margin", "outer"]),
                    Item::new(
                        "windows.smart_gaps",
                        "No gaps for a single window",
                        setting("general.smart_gaps", Control::Switch),
                    )
                    .keywords(["gaps", "single", "maximised", "maximized"]),
                    Item::new(
                        "windows.border_width",
                        "Border width",
                        setting("general.border_width", px(0.0, 64.0)),
                    )
                    .describe("Snapped to whole device pixels.")
                    .keywords(["frame", "outline", "focus"]),
                ],
            ),
            Group::new(
                "Tiling",
                vec![
                    Item::new(
                        "windows.layout",
                        "Default layout",
                        setting(
                            "general.layout",
                            Control::Choice {
                                options: LAYOUTS.iter().map(|(v, l)| Choice::new(*v, *l)).collect(),
                                radio: false,
                            },
                        ),
                    )
                    .describe("Layout of every tag; tags can still switch layout with Super+Space.")
                    .keywords([
                        "tile",
                        "master",
                        "stack",
                        "tag",
                        "workspace",
                        "monocle",
                        "grid",
                    ]),
                ],
            ),
        ],
    }
}

