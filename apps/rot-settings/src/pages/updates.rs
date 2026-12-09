//! Updates: what the background check recorded, the timer that runs it,
//! and Arch news. Installing updates stays with `rot update` / Software.

use rot_core::pacman::Update;
use serde::Deserialize;

use super::Data;
use crate::model::{Action, Group, Item, Kind, Page, Toggle};
use crate::sys::{TIMER, TimerState};

pub const ID: &str = "updates";

/// `/var/lib/rot/updates.json`, written by `rot update --check --record`
/// (the struct `rot status` reads).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pending {
    /// Unix seconds of the check.
    pub checked: u64,
    pub updates: Vec<Update>,
}

pub fn parse_pending(text: &str) -> Result<Pending, String> {
    serde_json::from_str(text).map_err(|e| format!("updates.json is unreadable: {e}"))
}

pub fn load_pending(path: &std::path::Path) -> Result<Pending, String> {
    match rot_sys::fsutil::read_opt(path).map_err(|e| format!("{}: {e:#}", path.display()))? {
        Some(t) => parse_pending(&t),
        None => Err(format!(
            "No check has been recorded yet ({} does not exist). Enable the timer below.",
            path.display()
        )),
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

/// `YYYY-MM-DD` for Unix seconds (civil-from-days, proleptic Gregorian).
pub fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// "3 min ago", "2 h ago", "5 days ago".
pub fn age(now: u64, then: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=172_799 => "1 day ago".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub fn page(data: &Data) -> Page {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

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
                    format!("{} ({})", age(now, p.checked), date(p.checked as i64))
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
                    .map(|n| (n.title.clone(), date(n.published)))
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
    fn updates_json_parses_like_rot_status_reads_it() {
        let p = parse_pending(
            r#"{"checked":1765000000,"updates":[{"name":"linux","from":"6.17.1-1","to":"6.17.2-1"},{"name":"foot","from":"1.0-1","to":"1.1-1"}]}"#,
        )
        .unwrap();
        assert_eq!(p.checked, 1_765_000_000);
        assert_eq!(p.updates.len(), 2);
        assert_eq!(p.updates[0].name, "linux");
        assert_eq!(p.updates[1].to, "1.1-1");
        assert!(parse_pending("{").is_err());
        assert!(parse_pending(r#"{"checked":1}"#).is_err());
    }

    #[test]
    fn a_missing_file_says_what_to_do() {
        let e = load_pending(std::path::Path::new("/nonexistent/updates.json")).unwrap_err();
        assert!(e.contains("No check has been recorded"), "{e}");
    }

    #[test]
    fn news_parses_and_dates_format() {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"title":"Manual intervention","link":"https://archlinux.org/news/x/","published":1762000000}]"#,
        )
        .unwrap();
        let n = parse_news(&v).unwrap();
        assert_eq!(n[0].title, "Manual intervention");
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(n[0].published), "2025-11-01");
        assert!(parse_news(&serde_json::json!({"a": 1})).is_err());
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(age(100, 100), "just now");
        assert_eq!(age(1000, 100), "15 min ago");
        assert_eq!(age(10_000, 100), "2 h ago");
        assert_eq!(age(100_000, 100), "1 day ago");
        assert_eq!(age(1_000_000, 100), "11 days ago");
        assert_eq!(age(5, 100), "just now");
    }

    #[test]
    fn the_page_reflects_loaded_data() {
        let data = Data {
            updates: Some(Ok(Pending {
                checked: 1,
                updates: vec![Update {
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
