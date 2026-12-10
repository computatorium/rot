use crate::backends::alerts::AlertState;
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use crate::schemas;

pub const ID: &str = "notifications";

fn rules(state: &AlertState) -> Vec<Group> {
    let dnd = match state.dnd {
        Some(on) => Item::new(
            "notifications.dnd",
            "Do not disturb",
            Kind::Flip {
                on,
                op: Op::NotifyDnd { on },
            },
        )
        .describe("Keep notifications out of the way. Critical ones still appear. Resets when the shell restarts.")
        .fallback(Op::NotifyDnd { on: false }, "off", on),
        None => Item::new(
            "notifications.dnd",
            "Do not disturb",
            Kind::Value("The shell is not running.".into()),
        ),
    };
    let apps: Vec<Item> = state
        .apps
        .iter()
        .map(|app| {
            let on = state.muted.contains(app);
            Item::new(
                format!("notifications.app.{app}"),
                app.clone(),
                Kind::Flip {
                    on,
                    op: Op::NotifyMute {
                        app: app.clone(),
                        on,
                    },
                },
            )
            .describe("Mute: notifications go straight to the history.")
            .keywords(["mute", "silence", "application"])
        })
        .collect();
    vec![
        Group::new("Do not disturb", vec![dnd]),
        Group::new("Muted applications", apps),
    ]
}

pub fn page(alerts: &Feed<AlertState>) -> Page {
    let mut groups = match schemas::find("shell") {
        Some(shell) => vec![Group::new(
            "Notifications",
            schemas::group_items(shell, "notifications")
                .into_iter()
                .filter(|i| i.id != "shell.notifications.muted")
                .collect(),
        )],
        None => Vec::new(),
    };
    match alerts {
        Feed::Up(state) => groups.extend(rules(state)),
        Feed::Loading => {}
        Feed::Down(e) => groups.push(Group::new(
            "Rules",
            vec![Item::new(
                "notifications.rules",
                "Per-application rules",
                Kind::Value(e.clone()),
            )],
        )),
    }
    Page {
        id: ID,
        title: "Notifications",
        keywords: &[
            "alerts",
            "banners",
            "do not disturb",
            "history",
            "popups",
            "mute",
        ],
        groups,
    }
}
