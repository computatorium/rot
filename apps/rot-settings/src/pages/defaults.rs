//! Default applications: which program opens web links, mail, folders,
//! text, images, video, music and PDFs (`mimeapps.list` through
//! rot-desktop), and which terminal runs terminal programs (`rot.toml
//! [desktop] terminal`).

use crate::backends::mime::{MimeState, ROLES, TERMINAL, choices};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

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
        groups: vec![Group::new("Open with", items)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::mime::RoleView;

    #[test]
    fn one_row_per_role_with_the_current_default_selected() {
        let st = MimeState {
            roles: vec![
                RoleView {
                    role: 0,
                    current: Some("ff.desktop".into()),
                    candidates: vec![
                        ("chromium.desktop".into(), "Chromium".into()),
                        ("ff.desktop".into(), "Firefox".into()),
                    ],
                    error: None,
                },
                RoleView {
                    role: 1,
                    current: None,
                    candidates: vec![],
                    error: None,
                },
            ],
        };
        let p = page(&Feed::Up(st));
        let items = &p.groups[0].items;
        assert_eq!(items[0].label, "Web browser");
        assert!(matches!(
            &items[0].kind,
            Kind::Pick { selected: Some(1), ops, .. }
                if ops[0] == Op::MimeDefault { role: 0, id: "chromium.desktop".into() }
        ));
        assert!(items[0].description.contains("text/html"));
        assert!(matches!(&items[1].kind, Kind::Value(_)));
    }

    #[test]
    fn the_terminal_row_offers_terminals_and_shows_a_command() {
        let t = ROLES.iter().position(|r| r.id == TERMINAL).unwrap();
        let st = MimeState {
            roles: vec![RoleView {
                role: t,
                current: Some("alacritty -o x=1".into()),
                candidates: vec![("foot.desktop".into(), "foot".into())],
                error: None,
            }],
        };
        let p = page(&Feed::Up(st));
        let item = &p.groups[0].items[0];
        assert_eq!(item.label, "Terminal");
        assert!(matches!(
            &item.kind,
            Kind::Pick { selected: Some(0), options, ops, .. }
                if options[0] == "alacritty -o x=1 (not listed)"
                    && ops[1] == Op::MimeDefault { role: t, id: "foot.desktop".into() }
        ));
    }
}
