use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "nightlight";

pub fn page() -> Page {
    let groups = match schemas::find("wm") {
        Some(wm) => vec![Group::new(
            "Night light",
            schemas::group_items(wm, "night_light"),
        )],
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Night light",
        keywords: &[
            "warm",
            "blue light",
            "colour temperature",
            "sunset",
            "eye strain",
        ],
        groups,
    }
}
