use rot_core::schema::{Applies, Ty};
use rot_search::{Field, Index};
use rot_ui::prefs::controls::NumberSpec;
use toml::Value;

use crate::live::Op;
use rot_desktop::store::Target;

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
    Choice { options: Vec<Choice>, radio: bool },
    Number { spec: NumberSpec, integer: bool },
    Switch,

    Text,

    Field(Ty),

    Chord,

    Subset { from: String },

    List,

    Programs,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Choice(Option<usize>),
    Number(f64),
    On(bool),
    Text(String),
    Strings(Vec<String>),
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl Control {
    pub fn state(&self, v: Option<&Value>) -> State {
        match self {
            Control::Choice { options, .. } => State::Choice(
                v.and_then(Value::as_str)
                    .and_then(|s| options.iter().position(|o| o.value == s)),
            ),
            Control::Number { spec, .. } => State::Number(match v {
                Some(Value::Integer(i)) => *i as f64,
                Some(Value::Float(f)) => *f,
                _ => spec.min,
            }),
            Control::Subset { .. } | Control::List | Control::Programs => {
                State::Strings(strings(v))
            }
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
            (Control::Number { spec, integer }, State::Number(n)) => {
                let (min, max) = (spec.min, spec.max);
                if !n.is_finite() || *n < min || *n > max {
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
            (Control::Subset { .. } | Control::List | Control::Programs, State::Strings(l)) => {
                Ok(Value::Array(l.iter().cloned().map(Value::String).collect()))
            }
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
    AppShortcuts,
    ReloadUpdates,
    ShowNews,
    CopyAbout,
    SetTimezone,
    OpenPage(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    UpdateTimer,
    Ntp,
    Firewall,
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

    Preview(rot_ui::Image),

    Arrange(Vec<crate::arrange::Tile>),

    Pick {
        options: Vec<String>,
        selected: Option<usize>,
        radio: bool,
        ops: Vec<Op>,
    },

    Level {
        spec: NumberSpec,
        value: f64,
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
pub struct Fallback {
    pub op: Op,
    pub label: String,
    pub modified: bool,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub link: Option<Link>,
    pub kind: Kind,
    pub advanced: bool,
    pub applies: Applies,
    pub fallback: Option<Fallback>,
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
            advanced: false,
            applies: Applies::Live,
            fallback: None,
        }
    }
    pub fn advanced(mut self, on: bool) -> Item {
        self.advanced = on;
        self
    }
    pub fn applies(mut self, a: Applies) -> Item {
        self.applies = a;
        self
    }
    pub fn fallback(mut self, op: Op, label: impl Into<String>, modified: bool) -> Item {
        self.fallback = Some(Fallback {
            op,
            label: label.into(),
            modified,
        });
        self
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
pub struct Spot {
    pub page: usize,
    pub group: usize,
    pub item: Option<usize>,
    pub entry: usize,
}

pub struct Entry {
    pub group: &'static str,
    pub label: &'static str,
    pub keywords: &'static [&'static str],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub spot: Spot,
    pub title: Vec<std::ops::Range<usize>>,
}

pub struct Finder {
    index: Index,
    spots: Vec<Spot>,
}

impl Finder {
    pub fn new(pages: &[Page], catalog: impl Fn(&str) -> &'static [Entry]) -> Finder {
        let mut index = Index::new();
        let mut spots: Vec<Spot> = Vec::new();
        let mut add = |index: &mut Index,
                       spot: Spot,
                       title: &str,
                       keywords: &str,
                       description: &str,
                       crumb: &str| {
            index.add(
                spots.len() as u32,
                [
                    (Field::Title, title),
                    (Field::Keywords, keywords),
                    (Field::Description, description),
                    (Field::Crumb, crumb),
                ],
            );
            spots.push(spot);
        };
        for (pi, p) in pages.iter().enumerate() {
            let page_keywords = p.keywords.join(" ");
            for (gi, g) in p.groups.iter().enumerate() {
                let crumb = format!("{} {} {}", p.title, g.title, page_keywords);
                for (ii, it) in g.items.iter().enumerate() {
                    let spot = Spot {
                        page: pi,
                        group: gi,
                        item: Some(ii),
                        entry: 0,
                    };
                    add(
                        &mut index,
                        spot,
                        &it.label,
                        &it.keywords.join(" "),
                        &it.description,
                        &crumb,
                    );
                }
            }
            for (ei, e) in catalog(p.id).iter().enumerate() {
                let known = p
                    .groups
                    .iter()
                    .flat_map(|g| g.items.iter())
                    .any(|i| i.label.eq_ignore_ascii_case(e.label));
                if known {
                    continue;
                }
                let spot = Spot {
                    page: pi,
                    group: 0,
                    item: None,
                    entry: ei,
                };
                let crumb = format!("{} {} {}", p.title, e.group, page_keywords);
                add(&mut index, spot, e.label, &e.keywords.join(" "), "", &crumb);
            }
        }
        Finder { index, spots }
    }

    pub fn find(&self, query: &str) -> Vec<Found> {
        self.index
            .search(query)
            .into_iter()
            .filter_map(|h| {
                Some(Found {
                    spot: *self.spots.get(h.id as usize)?,
                    title: h.title,
                })
            })
            .collect()
    }
}

pub fn filter_rows(rows: &[(String, String)], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..rows.len()).collect();
    }
    let mut index = Index::new();
    for (i, (a, b)) in rows.iter().enumerate() {
        index.add(
            i as u32,
            [(Field::Title, a.as_str()), (Field::Description, b.as_str())],
        );
    }
    let mut keep: Vec<usize> = index
        .search(query)
        .into_iter()
        .map(|h| h.id as usize)
        .collect();
    keep.sort_unstable();
    keep
}
