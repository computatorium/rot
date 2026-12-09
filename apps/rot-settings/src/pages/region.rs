use rot_desktop::region::{self, Region};

use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "region";

const SAME: &str = "Same as the language";

fn note(text: &str) -> Vec<Group> {
    vec![Group::new(
        "Region",
        vec![Item::new(
            "region.status",
            "Region",
            Kind::Value(text.into()),
        )],
    )]
}

fn formats(r: &Region) -> Vec<Item> {
    let mut items = Vec::new();
    for (key, label) in region::FORMAT_KEYS {
        let current = r
            .formats
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .unwrap_or_default();
        let mut options = vec![SAME.to_string()];
        options.extend(r.locales.iter().cloned());
        let mut ops = vec![Op::RegionFormat {
            key: key.into(),
            value: String::new(),
        }];
        ops.extend(r.locales.iter().map(|l| Op::RegionFormat {
            key: key.into(),
            value: l.clone(),
        }));
        let selected = if current.is_empty() {
            Some(0)
        } else {
            r.locales.iter().position(|l| l == current).map(|i| i + 1)
        };
        let shown = if current.is_empty() {
            r.language.as_str()
        } else {
            current
        };
        let mut item = Item::new(
            format!("region.{key}"),
            label,
            Kind::Pick {
                options,
                selected,
                radio: false,
                ops,
            },
        )
        .keywords(["format", "locale", "date", "number", "currency", "units"]);
        if let Some(p) = region::preview(shown) {
            item = item.describe(format!("Today looks like {p}. Applies at next login."));
        }
        items.push(item);
    }
    items
}

fn up(r: &Region) -> Vec<Group> {
    if r.locales.is_empty() {
        return note(
            "No locales are generated. Enable some in /etc/locale.gen and run locale-gen.",
        );
    }
    let language = Item::new(
        "region.language",
        "Language",
        Kind::Pick {
            options: r.locales.clone(),
            selected: r.locales.iter().position(|l| *l == r.language),
            radio: false,
            ops: r
                .locales
                .iter()
                .map(|l| Op::RegionLanguage { value: l.clone() })
                .collect(),
        },
    )
    .describe("The system language. Applies at next login.")
    .keywords(["locale", "translation", "lang"]);
    let mut groups = vec![
        Group::new("Language", vec![language]),
        Group::new("Formats", formats(r)),
    ];
    if !r.layouts.is_empty() {
        let console = if r.console_keymap.is_empty() {
            "not set"
        } else {
            &r.console_keymap
        };
        let layout = Item::new(
            "region.layout",
            "Keyboard layout",
            Kind::Pick {
                options: r.layouts.clone(),
                selected: r.layouts.iter().position(|l| *l == r.x11_layout),
                radio: false,
                ops: r
                    .layouts
                    .iter()
                    .map(|l| Op::RegionLayout { value: l.clone() })
                    .collect(),
            },
        )
        .describe(format!(
            "The system default layout (console keymap: {console}). The session layout is under Keyboard & shortcuts."
        ))
        .keywords(["keymap", "xkb", "typing"]);
        groups.push(Group::new("Keyboard", vec![layout]));
    }
    groups
}

pub fn page(feed: &Feed<Region>) -> Page {
    let groups = match feed {
        Feed::Loading => note("Asking systemd-localed\u{2026}"),
        Feed::Down(e) => note(e),
        Feed::Up(r) => up(r),
    };
    Page {
        id: ID,
        title: "Region & language",
        keywords: &[
            "locale", "language", "format", "keyboard", "currency", "units",
        ],
        groups,
    }
}
