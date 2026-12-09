//! Updates: what the background check recorded, the timer that runs it,
//! and Arch news. Installing updates stays with `rot update` / Software.

use rot_core::fmt;
use rot_core::pacman::Recorded;
use serde::Deserialize;

use super::Data;
use crate::model::{Action, Group, Item, Kind, Page, Toggle};
use crate::sys::{TIMER, TimerState};

pub const ID: &str = "updates";

/// The check `rot update --check --record` left in `/var/lib/rot/updates.json`
/// (the same record `rot status` and Software read); the error says what to
/// do when there is none.
pub fn load_pending(path: &std::path::Path) -> Result<Recorded, String> {
    match Recorded::load(path) {
        Ok(Some(r)) => Ok(r),
        Ok(None) => Err(format!(
            "No check has been recorded yet ({} does not exist). Enable the timer below.",
            path.display()
        )),
        Err(e) => Err(format!("{e:#}")),
    }
}

/// One entry of `rot news --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct NewsItem {
    pub title: String,
    pub link: String,
    pub published: i64,
}

pub fn parse_news(json: &serde_json::Value) -> Result<Vec<NewsItem>, String> {
    serde_json::from_value(json.clone()).map_err(|e| format!("rot news: unexpected output: {e}"))
}

pub fn page(data: &Data) -> Page {
    let now = fmt::now();

    let mut status = Vec::new();
    match &data.updates {
        None => status.push(Item::new(
            "updates.pending",
            "Pending updates",
            Kind::Value("Reading…".into()),
        )),
        Some(Err(e)) => status.push(Item::new(
            "updates.pending",
            "Pending updates",
            Kind::Value(e.clone()),
        )),
        Some(Ok(p)) => {
            let n = p.updates.len();
            status.push(
                Item::new(
                    "updates.pending",
                    "Pending updates",
                    Kind::Value(match n {
                        0 => "None, the system is up to date".into(),
                        1 => "1 package".into(),
                        n => format!("{n} packages"),
                    }),
                )
                .keywords(["upgrade", "pacman", "packages"]),
            );
            status.push(Item::new(
                "updates.checked",
                "Last checked",
                Kind::Value(if p.checked == 0 {
                    "never".into()
                } else {
                    format!(
                        "{} ({})",
                        fmt::ago(p.checked as i64, now),
                        fmt::date(p.checked as i64)
                    )
                }),
            ));
            if n > 0 {
                status.push(Item::new(
                    "updates.list",
                    "Packages",
                    Kind::Rows {
                        rows: p
                            .updates
                            .iter()
                            .map(|u| (u.name.clone(), format!("{} -> {}", u.from, u.to)))
                            .collect(),
                        filter: n > 8,
                        empty: "No packages match.".into(),
                    },
                ));
            }
        }
    }
    status.push(
        Item::new(
            "updates.reload",
            "Reload",
            Kind::Action {
                action: Action::ReloadUpdates,
                button: "Reload".into(),
            },
        )
        .describe("Read the recorded check and the timer again.")
        .keywords(["refresh"]),
    );

    let mut timer = Vec::new();
    match &data.timer {
        None => timer.push(Item::new("updates.timer-state", "Timer", Kind::Value("Reading…".into()))),
        Some(Err(e)) => timer.push(Item::new("updates.timer-state", "Timer", Kind::Value(e.clone()))),
        Some(Ok(TimerState::NotInstalled)) => timer.push(Item::new(
            "updates.timer-state",
            "Timer",
            Kind::Value(format!("{TIMER} is not installed (package rot-cli)")),
        )),
        Some(Ok(TimerState::Other(s))) => timer.push(Item::new(
            "updates.timer-state",
            "Timer",
            Kind::Value(format!("{TIMER}: {s}")),
        )),
        Some(Ok(s)) => timer.push(
            Item::new(
                "updates.timer",
                "Check for updates in the background",
                Kind::Switch {
                    toggle: Toggle::UpdateTimer,
                    on: *s == TimerState::Enabled,
                },
            )
            .describe(
                "Runs rot-update-check.timer, which records pending updates; nothing is installed. Asks for your password (polkit).",
            )
            .keywords(["automatic", "timer", "systemd", "check", "schedule", "upgrade"]),
        ),
    }

    let mut news = vec![
        Item::new(
            "updates.news-show",
            "Arch Linux news",
            Kind::Action {
                action: Action::ShowNews,
                button: "Show Arch news".into(),
            },
        )
        .describe(
            "Fetches the latest announcements from archlinux.org (needs a network connection).",
        )
        .keywords(["announcements", "manual intervention", "feed", "arch"]),
    ];
    match &data.news {
        None => {}
        Some(Err(e)) => news.push(Item::new(
            "updates.news-error",
            "News",
            Kind::Value(e.clone()),
        )),
        Some(Ok(items)) => news.push(Item::new(
            "updates.news",
            "Recent news",
            Kind::Rows {
                rows: items
                    .iter()
                    .map(|n| (n.title.clone(), fmt::date(n.published)))
                    .collect(),
                filter: false,
                empty: "No news.".into(),
            },
        )),
    }

    Page {
        id: ID,
        title: "Updates",
        keywords: &["upgrade", "pacman", "packages"],
        groups: vec![
            Group::new("Pending updates", status),
            Group::new("Background check", timer),
            Group::new("Arch news", news),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_loads_like_rot_status_reads_it() {
        let f =
            std::env::temp_dir().join(format!("rot-settings-updates-{}.json", std::process::id()));
        rot_sys::fsutil::atomic_write(&f, r#"{"checked":1765000000,"updates":[{"name":"linux","from":"6.17.1-1","to":"6.17.2-1"},{"name":"foot","from":"1.0-1","to":"1.1-1"}]}"#.as_bytes(), 0o644)
        .unwrap();
        let p = load_pending(&f).unwrap();
        assert_eq!(p.checked, 1_765_000_000);
        assert_eq!(p.updates.len(), 2);
        assert_eq!(p.updates[0].name, "linux");
        assert_eq!(p.updates[1].to, "1.1-1");
        rot_sys::fsutil::atomic_write(&f, "{".as_bytes(), 0o644).unwrap();
        assert!(load_pending(&f).is_err());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn a_missing_file_says_what_to_do() {
        let e = load_pending(std::path::Path::new("/nonexistent/updates.json")).unwrap_err();
        assert!(e.contains("No check has been recorded"), "{e}");
    }

    #[test]
    fn news_parses() {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"title":"Manual intervention","link":"https://archlinux.org/news/x/","published":1762000000}]"#,
        )
        .unwrap();
        let n = parse_news(&v).unwrap();
        assert_eq!(n[0].title, "Manual intervention");
        assert!(parse_news(&serde_json::json!({"a": 1})).is_err());
    }

    #[test]
    fn the_page_reflects_loaded_data() {
        let data = Data {
            updates: Some(Ok(Recorded {
                checked: 1,
                updates: vec![rot_core::pacman::Update {
                    name: "a".into(),
                    from: "1".into(),
                    to: "2".into(),
                }],
            })),
            timer: Some(Ok(TimerState::Enabled)),
            ..Data::default()
        };
        let p = page(&data);
        let items: Vec<&Item> = p.groups.iter().flat_map(|g| &g.items).collect();
        assert!(items.iter().any(|i| i.id == "updates.list"));
        assert!(items.iter().any(|i| matches!(
            i.kind,
            Kind::Switch {
                on: true,
                toggle: Toggle::UpdateTimer
            }
        )));
        let hits = crate::model::search(std::slice::from_ref(&p), "arch news");
        assert!(!hits.is_empty());
    }
}
