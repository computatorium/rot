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
    .keywords([
        "bindings",
        "hotkeys",
        "keys",
        "super",
        "binding editor",
    ]);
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
                        "input.keyboard.layout",
                        "input.keyboard.variant",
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
            Group::new("Shortcuts", vec![shortcuts]),
        ],
    }
}
