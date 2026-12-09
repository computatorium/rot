//! Settings as data: pages hold groups, groups hold items, an item is a
//! setting (config key + control kind), an action, a read-only value or a
//! list. The window, the search and the tests all work on this model.

use toml::Value;

use crate::live::Op;
use crate::store::Target;

/// One option of a [`Control::Choice`]: the TOML string and its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

impl Choice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Choice {
        Choice {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// Parses and validates the text of a [`Control::Text`].
pub type ParseText = fn(&str) -> Result<Value, String>;

#[derive(Clone, Debug)]
pub enum Control {
    /// One of a fixed list: radio buttons, or a searchable combo box.
    Choice {
        options: Vec<Choice>,
        radio: bool,
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        integer: bool,
        suffix: &'static str,
    },
    Switch,
    /// Free text, applied with Enter after `parse` accepted it.
    Text {
        parse: ParseText,
    },
}

/// What a control shows.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Choice(Option<usize>),
    Number(f64),
    On(bool),
    Text(String),
}

impl Control {
    /// Config value (or none) → control state.
    pub fn state(&self, v: Option<&Value>) -> State {
        match self {
            Control::Choice { options, .. } => State::Choice(
                v.and_then(Value::as_str)
                    .and_then(|s| options.iter().position(|o| o.value == s)),
            ),
            Control::Number { min, .. } => State::Number(match v {
                Some(Value::Integer(i)) => *i as f64,
                Some(Value::Float(f)) => *f,
                _ => *min,
            }),
            Control::Switch => State::On(v.and_then(Value::as_bool).unwrap_or(false)),
            Control::Text { .. } => {
                State::Text(v.and_then(Value::as_str).unwrap_or("").to_string())
            }
        }
    }

    /// Control state → config value, validated.
    pub fn to_value(&self, s: &State) -> Result<Value, String> {
        match (self, s) {
            (Control::Choice { options, .. }, State::Choice(Some(i))) => options
                .get(*i)
                .map(|o| Value::String(o.value.clone()))
                .ok_or_else(|| "no such choice".to_string()),
            (Control::Choice { .. }, State::Choice(None)) => Err("nothing selected".into()),
            (
                Control::Number {
                    min, max, integer, ..
                },
                State::Number(n),
            ) => {
                if !n.is_finite() || n < min || n > max {
                    return Err(format!("{n} is outside {min}..{max}"));
                }
                Ok(if *integer {
                    Value::Integer(rot_base::round_step(*n, 1.0) as i64)
                } else {
                    Value::Float(*n)
                })
            }
            (Control::Switch, State::On(b)) => Ok(Value::Boolean(*b)),
            (Control::Text { parse }, State::Text(t)) => parse(t),
            _ => Err("the control does not match the setting".into()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Setting {
    pub target: Target,
    /// Dotted key in the file, e.g. `appearance.mode`.
    pub key: &'static str,
    pub control: Control,
}

/// Things a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    EditWmToml,
    ReloadUpdates,
    ShowNews,
    CopyAbout,
}

/// Switches that are not configuration keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    UpdateTimer,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Setting(Setting),
    Action {
        action: Action,
        button: String,
    },
    Switch {
        toggle: Toggle,
        on: bool,
    },
    /// Read-only text on the right of the label.
    Value(String),
    /// One of a list, on live state (no config key): choosing option `i`
    /// does `ops[i]`.
    Pick {
        options: Vec<String>,
        selected: Option<usize>,
        radio: bool,
        ops: Vec<Op>,
    },
    /// A number on live state: `op.with_level(value)` runs once the value
    /// has been quiet.
    Level {
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        value: f64,
        suffix: &'static str,
        op: Op,
    },
    /// A switch on live state: `op.with_on(on)`.
    Flip {
        on: bool,
        op: Op,
    },
    /// A button (and an optional second one) on live state.
    Do {
        button: String,
        op: Op,
        extra: Option<(String, Op)>,
        enabled: bool,
    },
    /// A list of (left, right) rows, optionally with a filter field.
    Rows {
        rows: Vec<(String, String)>,
        filter: bool,
        empty: String,
    },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub kind: Kind,
}

impl Item {
    pub fn new(id: impl Into<String>, label: impl Into<String>, kind: Kind) -> Item {
        Item {
            id: id.into(),
            label: label.into(),
            description: String::new(),
            keywords: Vec::new(),
            kind,
        }
    }
    pub fn describe(mut self, d: impl Into<String>) -> Item {
        self.description = d.into();
        self
    }
    pub fn keywords<S: Into<String>>(mut self, k: impl IntoIterator<Item = S>) -> Item {
        self.keywords = k.into_iter().map(Into::into).collect();
        self
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub title: String,
    pub items: Vec<Item>,
}

impl Group {
    pub fn new(title: impl Into<String>, items: Vec<Item>) -> Group {
        Group {
            title: title.into(),
            items,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Page {
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
    pub groups: Vec<Group>,
}

/// A search hit: indices into the page list, the page's groups and items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub page: usize,
    pub group: usize,
    pub item: usize,
}

/// Every whitespace-separated word of `query` must occur (case-insensitive)
/// in the item's label, keywords, description, group or page. Label matches
/// rank before keyword, description and page matches; ties keep page order.
pub fn search(pages: &[Page], query: &str) -> Vec<Hit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u32, Hit)> = Vec::new();
    for (pi, p) in pages.iter().enumerate() {
        let page_text = format!("{} {}", p.title, p.keywords.join(" ")).to_lowercase();
        for (gi, g) in p.groups.iter().enumerate() {
            let group_text = g.title.to_lowercase();
            for (ii, it) in g.items.iter().enumerate() {
                let label = it.label.to_lowercase();
                let keys = it.keywords.join(" ").to_lowercase();
                let desc = it.description.to_lowercase();
                let mut score = 0;
                let all = words.iter().all(|w| {
                    let s = if label.contains(w.as_str()) {
                        0
                    } else if keys.contains(w.as_str()) {
                        1
                    } else if desc.contains(w.as_str()) {
                        2
                    } else if group_text.contains(w.as_str()) || page_text.contains(w.as_str()) {
                        3
                    } else {
                        return false;
                    };
                    score += s;
                    true
                });
                if all {
                    hits.push((
                        score,
                        Hit {
                            page: pi,
                            group: gi,
                            item: ii,
                        },
                    ));
                }
            }
        }
    }
    hits.sort_by_key(|(s, h)| (*s, h.page, h.group, h.item));
    hits.into_iter().map(|(_, h)| h).collect()
}

/// Rows containing every word of `query` in either column.
pub fn filter_rows(rows: &[(String, String)], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    rows.iter()
        .enumerate()
        .filter(|(_, (a, b))| {
            let t = format!("{a} {b}").to_lowercase();
            words.iter().all(|w| t.contains(w.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(id: &str, label: &str, kw: &[&str]) -> Item {
        Item::new(
            id,
            label,
            Kind::Setting(Setting {
                target: Target::Rot,
                key: "appearance.mode",
                control: Control::Switch,
            }),
        )
        .keywords(kw.iter().copied())
    }

    fn pages() -> Vec<Page> {
        vec![
            Page {
                id: "a",
                title: "Appearance",
                keywords: &["theme"],
                groups: vec![Group::new(
                    "Text",
                    vec![
                        setting("font", "Interface font", &["typeface"]),
                        setting("mono", "Monospace font", &["terminal", "code"]),
                    ],
                )],
            },
            Page {
                id: "k",
                title: "Keyboard",
                keywords: &[],
                groups: vec![Group::new(
                    "Repeat",
                    vec![setting("rate", "Repeat rate", &["font-free"])],
                )],
            },
        ]
    }

    #[test]
    fn empty_query_matches_nothing() {
        assert!(search(&pages(), "  ").is_empty());
    }

    #[test]
    fn matches_label_keyword_and_page_case_insensitively() {
        let p = pages();
        let ids = |q: &str| -> Vec<String> {
            search(&p, q)
                .iter()
                .map(|h| p[h.page].groups[h.group].items[h.item].id.clone())
                .collect()
        };
        assert_eq!(ids("MONOSPACE"), ["mono"]);
        assert_eq!(ids("typeface"), ["font"]);
        assert_eq!(ids("terminal code"), ["mono"], "all words must match");
        assert_eq!(ids("keyboard"), ["rate"], "page title matches its items");
        assert_eq!(ids("theme"), ["font", "mono"], "page keywords");
        assert!(ids("nonsense").is_empty());
    }

    #[test]
    fn label_matches_rank_before_keyword_matches() {
        let p = pages();
        let ids: Vec<String> = search(&p, "font")
            .iter()
            .map(|h| p[h.page].groups[h.group].items[h.item].id.clone())
            .collect();
        assert_eq!(ids, ["font", "mono", "rate"]);
    }

    #[test]
    fn filter_rows_needs_every_word_in_either_column() {
        let rows = vec![
            ("Super+d".to_string(), "spawn rot-launch".to_string()),
            ("Super+Return".to_string(), "spawn foot".to_string()),
        ];
        assert_eq!(filter_rows(&rows, "spawn"), [0, 1]);
        assert_eq!(filter_rows(&rows, "super foot"), [1]);
        assert_eq!(filter_rows(&rows, ""), [0, 1]);
    }

    #[test]
    fn choice_state_and_value_roundtrip() {
        let c = Control::Choice {
            options: vec![Choice::new("a", "A"), Choice::new("b", "B")],
            radio: true,
        };
        assert_eq!(c.state(Some(&"b".into())), State::Choice(Some(1)));
        assert_eq!(c.state(Some(&"zzz".into())), State::Choice(None));
        assert_eq!(c.to_value(&State::Choice(Some(0))), Ok("a".into()));
        assert!(c.to_value(&State::Choice(None)).is_err());
        assert!(c.to_value(&State::Choice(Some(9))).is_err());
    }

    #[test]
    fn number_is_validated_and_typed() {
        let int = Control::Number {
            min: 0.0,
            max: 10.0,
            step: 1.0,
            integer: true,
            suffix: "",
        };
        assert_eq!(int.to_value(&State::Number(4.0)), Ok(Value::Integer(4)));
        assert!(int.to_value(&State::Number(11.0)).is_err());
        assert!(int.to_value(&State::Number(f64::NAN)).is_err());
        assert_eq!(int.state(Some(&Value::Integer(7))), State::Number(7.0));
        let float = Control::Number {
            min: 10.0,
            max: 24.0,
            step: 1.0,
            integer: false,
            suffix: " px",
        };
        assert_eq!(float.to_value(&State::Number(16.0)), Ok(Value::Float(16.0)));
        assert_eq!(float.state(None), State::Number(10.0));
    }
}
