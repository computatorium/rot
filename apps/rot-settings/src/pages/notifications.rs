use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "notifications";

pub fn page() -> Page {
    let groups = match schemas::find("shell") {
        Some(shell) => vec![Group::new(
            "Notifications",
            schemas::group_items(shell, "notifications"),
        )],
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Notifications",
        keywords: &["alerts", "banners", "do not disturb", "history", "popups"],
        groups,
    }
}
