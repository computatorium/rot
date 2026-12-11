use crate::model::{Action, Group, Item, Kind, Page};

pub const ID: &str = "applications";

pub fn page(apps: &[&Page]) -> Page {
    let items = apps
        .iter()
        .map(|p| {
            let count: usize = p.groups.iter().map(|g| g.items.len()).sum();
            Item::new(
                format!("applications.{}", p.id),
                p.title,
                Kind::Action {
                    action: Action::OpenPage(p.id),
                    button: "Open".into(),
                },
            )
            .describe(if count == 1 {
                "1 setting".to_string()
            } else {
                format!("{count} settings")
            })
            .keywords(p.keywords.iter().copied())
        })
        .collect();
    Page {
        id: ID,
        title: "Applications",
        keywords: &["apps", "programs", "preferences"],
        groups: vec![Group::new("Applications", items)],
    }
}
