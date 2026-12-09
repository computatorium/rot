use super::Data;
use crate::model::{Action, Group, Item, Kind, Page, Toggle};

pub const ID: &str = "datetime";

pub fn page(data: &Data) -> Page {
    let groups = match &data.time {
        None => vec![Group::new(
            "Clock",
            vec![Item::new(
                "datetime.loading",
                "Status",
                Kind::Value("Asking systemd-timedated\u{2026}".into()),
            )],
        )],
        Some(Err(e)) => vec![Group::new(
            "Clock",
            vec![Item::new(
                "datetime.error",
                "Status",
                Kind::Value(e.clone()),
            )],
        )],
        Some(Ok(t)) => vec![
            Group::new(
                "Clock",
                vec![
                    Item::new("datetime.now", "Local time", Kind::Value(t.local.clone())),
                    Item::new(
                        "datetime.zone",
                        "Time zone",
                        Kind::Value(t.timezone.clone()),
                    ),
                    Item::new(
                        "datetime.sync",
                        "Synchronised",
                        Kind::Value(if t.synchronized { "Yes" } else { "No" }.into()),
                    ),
                ],
            ),
            Group::new(
                "Change",
                vec![
                    Item::new(
                        "datetime.ntp",
                        "Set the time automatically",
                        Kind::Switch {
                            toggle: Toggle::Ntp,
                            on: t.ntp,
                        },
                    )
                    .describe(if t.can_ntp {
                        "Keep the clock right with a network time service."
                    } else {
                        "No network time service is installed."
                    })
                    .keywords(["ntp", "network time", "sync", "clock"]),
                    Item::new(
                        "datetime.set-zone",
                        "Time zone",
                        Kind::Action {
                            action: Action::SetTimezone,
                            button: "Change time zone".into(),
                        },
                    )
                    .describe("A name such as Europe/Berlin or America/New_York.")
                    .keywords(["timezone", "region", "utc", "location"]),
                ],
            ),
        ],
    };
    Page {
        id: ID,
        title: "Date & time",
        keywords: &["clock", "timezone", "ntp", "region"],
        groups,
    }
}
