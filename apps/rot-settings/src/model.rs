use rot_core::schema::Ty;
use toml::Value;

use crate::live::Op;
use crate::store::Target;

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

#[derive(Clone, Debug)]
pub enum Control {
    Choice {
        options: Vec<Choice>,
        radio: bool,
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        integer: bool,
        suffix: String,
    },
    Switch,

    Text,

    Field(Ty),

    Chord,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Choice(Option<usize>),
    Number(f64),
    On(bool),
    Text(String),
}

impl Control {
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
            Control::Text | Control::Field(_) | Control::Chord => {
                State::Text(v.and_then(Value::as_str).unwrap_or("").to_string())
            }
        }
    }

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
            (Control::Text, State::Text(t)) if t.contains('\0') => Err("must be text".into()),
            (Control::Text | Control::Field(_), State::Text(t)) => Ok(Value::String(t.clone())),
            (Control::Chord, State::Text(t)) => Ok(Value::String(t.clone())),
            _ => Err("the control does not match the setting".into()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Setting {
    pub target: Target,

    pub key: String,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub app: &'static str,
    pub title: &'static str,
    pub key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    EditBindings,
    ReloadUpdates,
    ShowNews,
    CopyAbout,
    SetTimezone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    UpdateTimer,
    Ntp,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Setting(Setting),

    Edit {
        target: Target,
        key: String,
    },
    Action {
        action: Action,
        button: String,
    },
    Switch {
        toggle: Toggle,
        on: bool,
    },

    Value(String),

    Pick {
        options: Vec<String>,
        selected: Option<usize>,
        radio: bool,
        ops: Vec<Op>,
    },

    Level {
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        value: f64,
        suffix: &'static str,
        op: Op,
    },

    Flip {
        on: bool,
        op: Op,
    },

    Do {
        button: String,
        op: Op,
        extra: Option<(String, Op)>,
        enabled: bool,
    },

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
    pub link: Option<Link>,
    pub kind: Kind,
}

impl Item {
    pub fn new(id: impl Into<String>, label: impl Into<String>, kind: Kind) -> Item {
        Item {
            id: id.into(),
            label: label.into(),
            description: String::new(),
            keywords: Vec::new(),
            link: None,
            kind,
        }
    }
    pub fn describe(mut self, d: impl Into<String>) -> Item {
        self.description = d.into();
        self
    }
    pub fn link(mut self, l: Option<Link>) -> Item {
        self.link = l;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub page: usize,
    pub group: usize,
    pub item: usize,
}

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
