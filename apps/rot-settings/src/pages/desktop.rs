use crate::model::{Group, Page};
use crate::schemas;

pub const ID: &str = "desktop";

const NOTIFICATIONS: &str = "notifications";

pub fn page() -> Page {
    let mut groups = Vec::new();
    if let Some(wm) = schemas::find("wm") {
        for (title, id) in [
            ("Layout", "layout"),
            ("Window rules", "rules"),
            ("Startup", "startup"),
        ] {
            groups.push(Group::new(title, schemas::group_items(wm, id)));
        }
    }
    if let Some(shell) = schemas::find("shell") {
        for g in shell.groups().iter().filter(|g| g.id != NOTIFICATIONS) {
            groups.push(Group::new(
                g.title.clone(),
                schemas::group_items(shell, &g.id),
            ));
        }
    }
    Page {
        id: ID,
        title: "Desktop & panel",
        keywords: &[
            "compositor",
            "tiling",
            "windows",
            "workspaces",
            "panel",
            "bar",
            "dock",
            "startup",
            "autostart",
            "launcher",
            "clock",
            "rot-wm",
            "rot-shell",
        ],
        groups,
    }
}
