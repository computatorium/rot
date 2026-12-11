use crate::model::{Action, Group, Item, Kind, Page};
use crate::schemas;

pub const ID: &str = "keyboard";

pub fn page() -> Page {
    let Some(wm) = schemas::find("wm") else {
        return Page {
            id: ID,
            title: "Keyboard & shortcuts",
            keywords: &[],
            groups: Vec::new(),
        };
    };
    let shortcuts = Item::new(
        "keyboard.bindings",
        "Compositor shortcuts",
        Kind::Action {
            action: Action::EditBindings,
            button: "Edit shortcuts".into(),
        },
    )
    .describe(
        "Add, change and remove the compositor's key bindings. Super belongs to the compositor.",
    )
    .keywords(["bindings", "hotkeys", "keys", "super", "binding editor"]);
    let granted = Item::new(
        "keyboard.app_shortcuts",
        "Shortcuts given to apps",
        Kind::Action {
            action: Action::AppShortcuts,
            button: "Review".into(),
        },
    )
    .describe("Keys apps asked for through the shortcuts portal. Same as `rot shortcuts`.")
    .keywords(["global shortcuts", "portal", "revoke", "hotkeys", "apps"]);
    Page {
        id: ID,
        title: "Keyboard & shortcuts",
        keywords: &["keys", "input", "typing"],
        groups: vec![
            Group::new(
                "Layout",
                schemas::items(
                    wm,
                    &[
                        "input.keyboard.layouts",
                        "input.keyboard.options",
                        "input.keyboard.model",
                        "input.keyboard.rules",
                    ],
                ),
            ),
            Group::new(
                "Key repeat",
                schemas::items(
                    wm,
                    &["input.keyboard.repeat_rate", "input.keyboard.repeat_delay"],
                ),
            ),
            Group::new("Devices", schemas::items(wm, &["input.keyboard_device"])),
            Group::new(
                "Shortcuts",
                [shortcuts, granted]
                    .into_iter()
                    .chain(schemas::items(wm, &["input.super_tap"]))
                    .collect(),
            ),
        ],
    }
}
