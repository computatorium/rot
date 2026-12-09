use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "windows";

pub fn page() -> Page {
    let groups = match schemas::find("wm") {
        Some(wm) => [
            ("Layout", "layout"),
            ("Window rules", "rules"),
            ("Startup", "startup"),
        ]
        .into_iter()
        .map(|(title, id)| Group::new(title, schemas::group_items(wm, id)))
        .collect(),
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Windows",
        keywords: &["compositor", "tiling", "rot-wm"],
        groups,
    }
}
