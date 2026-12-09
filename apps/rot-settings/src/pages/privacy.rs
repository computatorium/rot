use std::path::Path;

use crate::live::Op;
use crate::model::{Group, Item, Kind, Page};
use crate::schemas;

pub const ID: &str = "privacy";

const LOCATION_AGENT: &str = "/usr/lib/geoclue-2.0/demos/agent";

fn from(component: &str, paths: &[&str]) -> Vec<Item> {
    schemas::find(component)
        .map(|s| schemas::items(s, paths))
        .unwrap_or_default()
}

fn action(id: &str, label: &str, button: &str, op: Op, text: &str) -> Item {
    Item::new(
        id,
        label,
        Kind::Do {
            button: button.into(),
            op,
            extra: None,
            enabled: true,
        },
    )
    .describe(text)
}

pub fn page() -> Page {
    let location = if Path::new(LOCATION_AGENT).exists() {
        from("wm", &["privacy.location"])
    } else {
        vec![Item::new(
            "privacy.location.missing",
            "Location services",
            Kind::Value("Install geoclue to let applications use your location.".into()),
        )]
    };
    let mut recent = from("rot", &["privacy.recent_days"]);
    recent.push(action(
        "privacy.clear-recent",
        "Recent files",
        "Clear list",
        Op::ClearRecent,
        "Forget every file in the recent files list now.",
    ));
    let mut cleanup = from("rot", &["privacy.trash_days", "privacy.temp_days"]);
    cleanup.push(action(
        "privacy.clean-now",
        "Apply the clean-up rules",
        "Clean now",
        Op::CleanNow,
        "The rules run at login and every few hours. This runs them now.",
    ));
    Page {
        id: ID,
        title: "Privacy",
        keywords: &[
            "location",
            "geoclue",
            "recent",
            "history",
            "lock",
            "screen lock",
            "trash",
            "temporary",
        ],
        groups: vec![
            Group::new("Location", location),
            Group::new(
                "Screen lock",
                from(
                    "wm",
                    &[
                        "idle.lock_after",
                        "idle.dpms_after",
                        "idle.lock_before_sleep",
                    ],
                ),
            ),
            Group::new("Recent files", recent),
            Group::new("Trash and temporary files", cleanup),
        ],
    }
}
