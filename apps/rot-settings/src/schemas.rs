use std::collections::HashSet;
use std::sync::OnceLock;

use rot_core::schema::{Key, Schema, Ty};
use toml::Value;

use crate::model::{Choice, Control, Group, Item, Kind, Link, Page, Setting};
use crate::store::Target;

const OWN_APP: &str = "rot-settings";
const SHORTCUTS: &str = "Shortcuts";
const KEYS: &str = "keys.";
const RADIO_MAX: usize = 3;
const FINE_SPAN: f64 = 10.0;
const COARSE_SPAN: f64 = 300.0;

pub fn all() -> &'static [Schema] {
    static ALL: OnceLock<Vec<Schema>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v: Vec<Schema> = rot_core::schema::shared()
            .iter()
            .filter(|s| s.component() != "standard")
            .cloned()
            .collect();
        for src in [rot_wm::config::SCHEMA, crate::config::SCHEMA] {
            if let Ok(s) = Schema::parse(src)
                && v.iter().all(|x| x.component() != s.component())
            {
                v.push(s);
            }
        }
        v.sort_by(|a, b| a.title().cmp(b.title()));
        v
    })
}

pub fn find(component: &str) -> Option<&'static Schema> {
    all().iter().find(|s| s.component() == component)
}

fn plain(s: &str) -> Result<Value, String> {
    if s.contains('\0') {
        return Err("must be text".into());
    }
    Ok(Value::String(s.to_string()))
}

fn bounds(ty: &Ty) -> (f64, f64) {
    let wide = f64::from(i32::MAX);
    match ty {
        Ty::Int { min, max } => (
            min.map_or(-wide, |m| m as f64),
            max.map_or(wide, |m| m as f64),
        ),
        Ty::Float { min, max } => (min.unwrap_or(-wide), max.unwrap_or(wide)),
        _ => (-wide, wide),
    }
}

fn step_of(min: f64, max: f64) -> f64 {
    let span = max - min;
    if span <= FINE_SPAN {
        0.05
    } else if span <= COARSE_SPAN {
        0.5
    } else {
        1.0
    }
}

pub fn control(key: &Key) -> Option<Control> {
    let suffix = if key.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", key.unit)
    };
    Some(match &key.ty {
        Ty::Bool => Control::Switch,
        Ty::Int { .. } => {
            let (min, max) = bounds(&key.ty);
            Control::Number {
                min,
                max,
                step: 1.0,
                integer: true,
                suffix,
            }
        }
        Ty::Float { .. } => {
            let (min, max) = bounds(&key.ty);
            Control::Number {
                min,
                max,
                step: step_of(min, max),
                integer: false,
                suffix,
            }
        }
        Ty::Choice(c) => Control::Choice {
            options: c
                .iter()
                .map(|(v, l)| Choice::new(v.clone(), l.clone()))
                .collect(),
            radio: c.len() <= RADIO_MAX,
        },
        Ty::String | Ty::Path { .. } | Ty::Color | Ty::Font => Control::Text { parse: plain },
        Ty::Chord => Control::Chord,
        Ty::List(_) | Ty::Map { .. } | Ty::Records(_) => return None,
    })
}

fn link_of(schema: &'static Schema, key: &str) -> Option<Link> {
    let app = schema.app().filter(|a| *a != OWN_APP)?;
    Some(Link {
        app,
        title: schema.title(),
        key: key.to_string(),
    })
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(['.', '_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

fn described(schema: &'static Schema, help: &str) -> String {
    match schema.app().filter(|a| *a != OWN_APP) {
        Some(_) => format!("In {} \u{203a} Preferences. {help}", schema.title()),
        None => help.to_string(),
    }
}

pub fn item(schema: &'static Schema, path: &str) -> Option<Item> {
    let key = schema.key(path)?;
    let target = Target::of(schema);
    let kind = match control(key) {
        Some(control) => Kind::Setting(Setting {
            target,
            key: key.path.clone(),
            control,
        }),
        None => Kind::Edit {
            target,
            key: key.path.clone(),
        },
    };
    let group = schema
        .groups()
        .iter()
        .find(|g| g.id == key.group)
        .map(|g| g.title.as_str())
        .unwrap_or_default();
    let keywords: Vec<String> = words(&key.path)
        .chain(words(group))
        .chain(words(schema.title()))
        .collect();
    Some(
        Item::new(
            format!("{}.{}", schema.component(), key.path),
            key.label.clone(),
            kind,
        )
        .describe(described(schema, &key.help))
        .keywords(keywords)
        .link(link_of(schema, &key.path)),
    )
}

pub fn item_of(component: &str, path: &str) -> Item {
    find(component)
        .and_then(|s| item(s, path))
        .unwrap_or_else(|| {
            Item::new(
                format!("{component}.{path}"),
                path.to_string(),
                Kind::Value(format!("{component} has no setting {path}")),
            )
        })
}

pub fn items(schema: &'static Schema, paths: &[&str]) -> Vec<Item> {
    paths.iter().filter_map(|p| item(schema, p)).collect()
}

pub fn group_items(schema: &'static Schema, group: &str) -> Vec<Item> {
    schema
        .keys()
        .iter()
        .filter(|k| k.group == group)
        .filter_map(|k| item(schema, &k.path))
        .collect()
}

fn shortcut_items(schema: &'static Schema) -> Vec<Item> {
    let target = Target::of(schema);
    schema
        .commands()
        .iter()
        .map(|c| {
            let path = format!("{KEYS}{}", c.name);
            Item::new(
                format!("{}.{path}", schema.component()),
                c.label.clone(),
                Kind::Setting(Setting {
                    target,
                    key: path.clone(),
                    control: Control::Chord,
                }),
            )
            .describe(described(
                schema,
                &c.menu
                    .as_ref()
                    .map(|m| format!("Shown in the {m} menu."))
                    .unwrap_or_default(),
            ))
            .keywords(
                ["shortcut", "key", "binding", "hotkey"]
                    .map(String::from)
                    .into_iter()
                    .chain(words(schema.title())),
            )
            .link(link_of(schema, &path))
        })
        .collect()
}

pub fn covered(pages: &[Page]) -> HashSet<(&'static str, String)> {
    pages
        .iter()
        .flat_map(|p| p.groups.iter())
        .flat_map(|g| g.items.iter())
        .filter_map(|i| match &i.kind {
            Kind::Setting(s) => Some((s.target.component(), s.key.clone())),
            Kind::Edit { target, key } => Some((target.component(), key.clone())),
            _ => None,
        })
        .collect()
}

pub fn pages(covered: &HashSet<(&'static str, String)>) -> Vec<Page> {
    let mut out = Vec::new();
    for schema in all() {
        let component = schema.component();
        let mut groups = Vec::new();
        for g in schema.groups() {
            let items: Vec<Item> = schema
                .keys()
                .iter()
                .filter(|k| k.group == g.id)
                .filter(|k| !covered.contains(&(component, k.path.clone())))
                .filter_map(|k| item(schema, &k.path))
                .collect();
            if !items.is_empty() {
                groups.push(Group::new(g.title.clone(), items));
            }
        }
        let shortcuts: Vec<Item> = shortcut_items(schema)
            .into_iter()
            .filter(|i| match &i.kind {
                Kind::Setting(s) => !covered.contains(&(component, s.key.clone())),
                _ => true,
            })
            .collect();
        if !shortcuts.is_empty() {
            groups.push(Group::new(SHORTCUTS, shortcuts));
        }
        if groups.is_empty() {
            continue;
        }
        out.push(Page {
            id: component,
            title: schema.title(),
            keywords: &[],
            groups,
        });
    }
    out
}
