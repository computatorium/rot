use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "mouse";

pub fn page() -> Page {
    let groups = match schemas::find("wm") {
        Some(wm) => vec![Group::new("Pointer", schemas::group_items(wm, "pointer"))],
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Mouse & touchpad",
        keywords: &["pointer", "cursor", "scroll", "tap", "click", "gestures"],
        groups,
    }
}
