use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "mouse";

pub fn page() -> Page {
    let groups = match schemas::find("wm") {
        Some(wm) => vec![
            Group::new("Mouse", schemas::group_items(wm, "mouse")),
            Group::new("Touchpad", schemas::group_items(wm, "touchpad")),
            Group::new(
                "Pointer",
                schemas::items(
                    wm,
                    &["input.cursor.theme", "input.cursor.size", "input.focus"],
                ),
            ),
            Group::new(
                "Gestures",
                schemas::items(
                    wm,
                    &[
                        "input.gestures.tag_swipe_fingers",
                        "input.gestures.tag_swipe_distance",
                        "input.gestures.tag_swipe_super",
                    ],
                ),
            ),
        ],
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Mouse & touchpad",
        keywords: &[
            "pointer", "cursor", "scroll", "tap", "click", "gestures", "trackpad",
        ],
        groups,
    }
}
