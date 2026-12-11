use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use rot_desktop::defaults::{MimeState, ROLES, TERMINAL, choices};

pub const ID: &str = "default-applications";

pub fn page(feed: &Feed<MimeState>) -> Page {
    let items = match feed {
        Feed::Loading => vec![Item::new(
            "defaults.status",
            "Default applications",
            Kind::Value("Reading the application list\u{2026}".into()),
        )],
        Feed::Down(e) => vec![Item::new(
            "defaults.status",
            "Default applications",
            Kind::Value(e.clone()),
        )],
        Feed::Up(st) => st
            .roles
            .iter()
            .filter_map(|v| {
                let role = ROLES.get(v.role)?;
                let (opts, selected) = choices(v);
                let mut item = Item::new(
                    format!("defaults.{}", role.id),
                    role.label,
                    if let Some(e) = &v.error {
                        Kind::Value(format!("Could not read the default: {e}"))
                    } else if opts.is_empty() {
                        Kind::Value("No installed application offers this".into())
                    } else {
                        Kind::Pick {
                            options: opts.iter().map(|o| o.1.clone()).collect(),
                            selected,
                            radio: false,
                            ops: opts
                                .iter()
                                .map(|o| Op::MimeDefault {
                                    role: v.role,
                                    id: o.0.clone(),
                                })
                                .collect(),
                        }
                    },
                )
                .keywords(role.mimes.iter().copied());
                if role.mimes.len() > 1 {
                    item = item.describe(format!("Applies to {}.", role.mimes.join(", ")));
                }
                if role.id == TERMINAL {
                    item = item.keywords(["terminal", "console", "shell"]).describe(
                        "Runs terminal applications and \u{201c}Open Terminal Here\u{201d}.",
                    );
                }
                Some(item)
            })
            .collect(),
    };
    Page {
        id: ID,
        title: "Default applications",
        keywords: &[
            "browser",
            "mime",
            "open with",
            "file type",
            "associations",
            "terminal",
        ],
        groups: vec![
            Group::new("Open with", items),
            Group::new(
                "Desktop",
                ["desktop.session", "desktop.terminal"]
                    .map(|p| crate::schemas::item_of("rot", p))
                    .into(),
            ),
        ],
    }
}
