use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "backup";

pub fn page() -> Page {
    let groups = match schemas::find("rot") {
        Some(rot) => vec![Group::new("Backup", schemas::group_items(rot, "backup"))],
        None => Vec::new(),
    };
    Page {
        id: ID,
        title: "Backup",
        keywords: &[
            "storage",
            "restic",
            "snapshot",
            "repository",
            "restore",
            "disk",
        ],
        groups,
    }
}
