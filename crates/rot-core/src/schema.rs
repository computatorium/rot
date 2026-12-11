use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;
use toml::{Table, Value};

use crate::chord::Chord;
use crate::config::{Diagnostic, Invalid};

const COMPILED: &[(&str, &str)] = &[
    ("standard", include_str!("../data/standard.schema.toml")),
    ("platform", include_str!("../data/platform.schema.toml")),
    ("rot", include_str!("../data/rot.schema.toml")),
];

const MAX_INCLUDE_DEPTH: usize = 4;

const RESERVED: [&str; 2] = ["schema", "keys"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Focused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    File,
    Dir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Terminal,
    Palette,
    IconTheme,
    CursorTheme,
    Session,
    Timezone,
    XkbModel,
    XkbLayout,
    XkbVariant,
    Output,
    User,
    Group,
    Language,
}

impl Source {
    fn parse(name: &str) -> Option<Source> {
        Some(match name {
            "terminal" => Source::Terminal,
            "palette" => Source::Palette,
            "icon-theme" => Source::IconTheme,
            "cursor-theme" => Source::CursorTheme,
            "session" => Source::Session,
            "timezone" => Source::Timezone,
            "xkb-model" => Source::XkbModel,
            "xkb-layout" => Source::XkbLayout,
            "xkb-variant" => Source::XkbVariant,
            "output" => Source::Output,
            "user" => Source::User,
            "group" => Source::Group,
            "language" => Source::Language,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    Float {
        min: f64,
        max: f64,
    },
    String,
    Choice(Vec<(String, String)>),
    Path {
        kind: PathKind,
        extensions: Vec<String>,
        unset: Option<String>,
    },
    Color {
        named: Option<(String, String)>,
    },
    Font {
        mono: bool,
    },
    Pick {
        source: Source,
        named: Option<(String, String)>,
    },
    Time,
    Chord,
    Subset {
        from: String,
    },
    List(Box<Ty>),
    Map {
        key: Box<Ty>,
        value: Box<Ty>,
    },
    Records {
        fields: Vec<Key>,
        columns: Vec<String>,
    },
}

impl Ty {
    pub fn bounds(&self) -> Option<(f64, f64)> {
        match self {
            Ty::Int { min, max } => Some((*min as f64, *max as f64)),
            Ty::Float { min, max } => Some((*min, *max)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub path: String,
    pub group: String,
    pub ty: Ty,
    pub default: Option<Value>,
    pub label: String,
    pub help: String,
    pub unit: String,
    pub keywords: Vec<String>,
    pub slider: bool,
    pub step: Option<f64>,
    pub presets: Vec<f64>,
    pub never: Option<f64>,
    pub applies: Applies,
    pub advanced: bool,
    pub machine: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Applies {
    #[default]
    Live,
    Restart,
    Login,
    Boot,
}

const DERIVED_STEPS: f64 = 100.0;
const MAX_DECIMALS: usize = 6;
const SECONDS_PER_MINUTE: f64 = 60.0;
const SECONDS_PER_HOUR: f64 = 3600.0;

fn plural(n: f64, one: &str, many: &str) -> String {
    let whole = (n - n.floor()).abs() < 1e-9;
    let text = if whole {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    };
    format!("{text} {}", if (n - 1.0).abs() < 1e-9 { one } else { many })
}

pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Integer(x), Value::Float(y)) | (Value::Float(y), Value::Integer(x)) => {
            (*x as f64 - y).abs() < 1e-9
        }
        (Value::Float(x), Value::Float(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

impl Key {
    pub fn differs(&self, value: Option<&Value>) -> bool {
        match (value, &self.default) {
            (Some(v), Some(d)) => !same(v, d),
            (Some(Value::String(s)), None) => !s.is_empty(),
            (Some(Value::Array(a)), None) => !a.is_empty(),
            (Some(_), None) => true,
            (None, _) => false,
        }
    }

    pub fn is_number(&self) -> bool {
        matches!(self.ty, Ty::Int { .. } | Ty::Float { .. })
    }

    pub fn step_size(&self) -> f64 {
        if let Some(s) = self.step {
            return s;
        }
        let Some((min, max)) = self.ty.bounds() else {
            return 1.0;
        };
        if matches!(self.ty, Ty::Int { .. }) {
            return 1.0;
        }
        let want = (max - min) / DERIVED_STEPS;
        if want <= 0.0 || !want.is_finite() {
            return 1.0;
        }
        let mut step = 1.0;
        while step > want && step > 1e-6 {
            step /= 10.0;
        }
        while step * 10.0 <= want {
            step *= 10.0;
        }
        step
    }

    pub fn decimals(&self) -> usize {
        let mut scaled = self.step_size();
        let mut d = 0;
        while d < MAX_DECIMALS {
            let frac = scaled - scaled.floor();
            if frac < 1e-9 || 1.0 - frac < 1e-9 {
                break;
            }
            scaled *= 10.0;
            d += 1;
        }
        d
    }

    pub fn number_text(&self, v: f64) -> String {
        if self.never == Some(v) || self.presets.contains(&v) {
            return self.preset_label(v);
        }
        let text = format!("{v:.*}", self.decimals());
        if self.unit.is_empty() {
            text
        } else {
            format!("{text} {}", self.unit)
        }
    }

    pub fn default_text(&self) -> String {
        self.default
            .as_ref()
            .map_or_else(|| "not set".to_string(), |v| self.value_text(v))
    }

    pub fn value_text(&self, value: &Value) -> String {
        match value {
            Value::Boolean(b) => if *b { "on" } else { "off" }.to_string(),
            Value::String(s) => match &self.ty {
                Ty::Choice(c) => c
                    .iter()
                    .find(|(v, _)| v == s)
                    .map_or_else(|| s.clone(), |(_, l)| l.clone()),
                _ if s.is_empty() => "empty".to_string(),
                _ => s.clone(),
            },
            v if self.is_number() => number(v).map_or_else(String::new, |n| self.number_text(n)),
            Value::Array(a) => plural(a.len() as f64, "item", "items"),
            Value::Table(t) => plural(t.len() as f64, "entry", "entries"),
            v => v.to_string(),
        }
    }

    pub fn preset_label(&self, v: f64) -> String {
        if self.never == Some(v) {
            return "Never".to_string();
        }
        match self.unit.as_str() {
            "days" => return plural(v, "day", "days"),
            "months" => return plural(v, "month", "months"),
            "h" => return plural(v, "hour", "hours"),
            _ => {}
        }
        let seconds = match self.unit.as_str() {
            "s" => Some(v),
            "min" => Some(v * SECONDS_PER_MINUTE),
            "ms" => Some(v / 1000.0),
            _ => None,
        };
        let Some(secs) = seconds else {
            return if self.unit.is_empty() {
                format!("{v}")
            } else {
                format!("{v} {}", self.unit)
            };
        };
        if secs >= SECONDS_PER_HOUR && (secs % SECONDS_PER_HOUR).abs() < 1e-9 {
            plural(secs / SECONDS_PER_HOUR, "hour", "hours")
        } else if secs >= SECONDS_PER_MINUTE && (secs % SECONDS_PER_MINUTE).abs() < 1e-9 {
            plural(secs / SECONDS_PER_MINUTE, "minute", "minutes")
        } else if secs >= 1.0 {
            plural(secs, "second", "seconds")
        } else {
            plural(secs * 1000.0, "millisecond", "milliseconds")
        }
    }

    pub fn clears(&self, v: &Value) -> bool {
        self.default.is_none()
            && matches!(self.ty, Ty::Pick { .. } | Ty::Path { .. })
            && v.as_str() == Some("")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub title: String,
    pub help: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub chord: String,
    pub scope: Scope,
    pub label: String,
    pub menu: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    component: String,
    version: i64,
    title: String,
    app: Option<String>,
    groups: Vec<Group>,
    keys: Vec<Key>,
    commands: Vec<Command>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchema {
    component: String,
    schema: i64,
    title: String,
    app: Option<String>,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    group: Vec<RawGroup>,
    #[serde(default)]
    key: Vec<RawKey>,
    #[serde(default)]
    command: Vec<RawCommand>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGroup {
    id: String,
    title: String,
    #[serde(default)]
    help: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawKey {
    #[serde(default)]
    path: String,
    #[serde(default)]
    group: String,
    #[serde(rename = "type")]
    ty: String,
    choices: Option<Vec<(String, String)>>,
    default: Option<Value>,
    #[serde(default)]
    label: String,
    #[serde(default)]
    help: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    keywords: Vec<String>,
    control: Option<String>,
    step: Option<Value>,
    presets: Option<Vec<Value>>,
    never: Option<Value>,
    applies: Option<String>,
    #[serde(default)]
    advanced: bool,
    #[serde(default)]
    machine: bool,
    min: Option<Value>,
    max: Option<Value>,
    kind: Option<String>,
    extensions: Option<Vec<String>>,
    unset: Option<String>,
    named: Option<(String, String)>,
    mono: Option<bool>,
    source: Option<String>,
    from: Option<String>,
    item: Option<Box<RawKey>>,
    key_type: Option<String>,
    value: Option<Box<RawKey>>,
    fields: Option<Vec<RawKey>>,
    columns: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    name: String,
    #[serde(default)]
    chord: String,
    scope: String,
    label: String,
    menu: Option<String>,
}

fn ident(s: &str, extra: &[char]) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || extra.contains(&c))
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn build_ty(r: &RawKey) -> Result<Ty, String> {
    let only = |present: bool, field: &str, types: &str| {
        if present {
            Err(format!("`{field}` belongs to {types} only"))
        } else {
            Ok(())
        }
    };
    let is = |t: &str| r.ty == t;
    only(
        r.choices.is_some() && !is("choice"),
        "choices",
        "type choice",
    )?;
    only(
        (r.min.is_some() || r.max.is_some()) && !(is("int") || is("float")),
        "min/max",
        "types int and float",
    )?;
    only(
        (r.kind.is_some() || r.extensions.is_some() || r.unset.is_some()) && !is("path"),
        "kind/extensions/unset",
        "type path",
    )?;
    only(
        r.named.is_some() && !(is("color") || is("pick")),
        "named",
        "types color and pick",
    )?;
    only(r.mono.is_some() && !is("font"), "mono", "type font")?;
    only(r.source.is_some() && !is("pick"), "source", "type pick")?;
    only(r.from.is_some() && !is("subset"), "from", "type subset")?;
    only(r.item.is_some() && !is("list"), "item", "type list")?;
    only(
        (r.key_type.is_some() || r.value.is_some()) && !is("map"),
        "key_type/value",
        "type map",
    )?;
    only(
        r.fields.is_some() && !is("records"),
        "fields",
        "type records",
    )?;
    only(
        r.columns.is_some() && !is("records"),
        "columns",
        "type records",
    )?;
    only(
        !r.unit.is_empty() && !(is("int") || is("float")),
        "unit",
        "types int and float",
    )?;
    Ok(match r.ty.as_str() {
        "bool" => Ty::Bool,
        "int" => {
            let bound = |v: &Option<Value>, what: &str| match v {
                None => Err(format!("a number needs `{what}`")),
                Some(Value::Integer(n)) => Ok(*n),
                Some(_) => Err(format!("`{what}` must be an integer")),
            };
            let (min, max) = (bound(&r.min, "min")?, bound(&r.max, "max")?);
            if min > max {
                return Err("`min` is larger than `max`".into());
            }
            Ty::Int { min, max }
        }
        "float" => {
            let bound = |v: &Option<Value>, what: &str| match v {
                None => Err(format!("a number needs `{what}`")),
                Some(v) => number(v).ok_or(format!("`{what}` must be a number")),
            };
            let (min, max) = (bound(&r.min, "min")?, bound(&r.max, "max")?);
            if min > max {
                return Err("`min` is larger than `max`".into());
            }
            Ty::Float { min, max }
        }
        "string" => Ty::String,
        "choice" => {
            let c = r.choices.clone().filter(|c| !c.is_empty());
            let c = c.ok_or("a choice needs `choices = [[id, label], …]`")?;
            let mut seen = BTreeSet::new();
            if let Some((id, _)) = c.iter().find(|(id, _)| !seen.insert(id.as_str())) {
                return Err(format!("choice {id:?} is listed twice"));
            }
            Ty::Choice(c)
        }
        "path" => {
            let kind = match r.kind.as_deref() {
                Some("file") => PathKind::File,
                Some("dir") => PathKind::Dir,
                Some(o) => return Err(format!("`kind` is file or dir, not {o:?}")),
                None => return Err("a path needs `kind = \"file\"` or `kind = \"dir\"`".into()),
            };
            let extensions = r.extensions.clone().unwrap_or_default();
            if kind == PathKind::Dir && !extensions.is_empty() {
                return Err("`extensions` belongs to a file path".into());
            }
            if extensions
                .iter()
                .any(|e| e.is_empty() || e.contains(['.', '*', '/']))
            {
                return Err("`extensions` are bare names such as \"txt\"".into());
            }
            if r.unset.as_deref().is_some_and(|u| u.trim().is_empty()) {
                return Err("`unset` is the label shown when no path is chosen".into());
            }
            Ty::Path {
                kind,
                extensions,
                unset: r.unset.clone(),
            }
        }
        "color" => Ty::Color {
            named: named_of(r)?,
        },
        "font" => Ty::Font {
            mono: r.mono.unwrap_or(false),
        },
        "pick" => {
            let name = r.source.as_deref().ok_or("a pick needs `source = \"…\"`")?;
            Ty::Pick {
                source: Source::parse(name).ok_or(format!("unknown source {name:?}"))?,
                named: named_of(r)?,
            }
        }
        "time" => Ty::Time,
        "chord" => Ty::Chord,
        "subset" => Ty::Subset {
            from: r
                .from
                .clone()
                .filter(|f| !f.is_empty())
                .ok_or("a subset needs `from = \"path.of.a.list\"`")?,
        },
        "list" => Ty::List(Box::new(build_ty(
            r.item
                .as_deref()
                .ok_or("a list needs `item = { type = … }`")?,
        )?)),
        "map" => {
            let key = match r.key_type.as_deref().unwrap_or("string") {
                "string" => Ty::String,
                "chord" => Ty::Chord,
                o => return Err(format!("`key_type` {o:?} is not a plain text type")),
            };
            let value = build_ty(
                r.value
                    .as_deref()
                    .ok_or("a map needs `value = { type = … }`")?,
            )?;
            Ty::Map {
                key: Box::new(key),
                value: Box::new(value),
            }
        }
        "records" => {
            let fields = r.fields.as_deref().filter(|f| !f.is_empty());
            let fields = fields.ok_or("records need `fields = [[key]…]`")?;
            let mut out = Vec::new();
            for f in fields {
                if !ident(&f.path, &['_', '-']) {
                    return Err(format!(
                        "record field name {:?} is not a plain name",
                        f.path
                    ));
                }
                if out.iter().any(|o: &Key| o.path == f.path) {
                    return Err(format!("record field {:?} is listed twice", f.path));
                }
                out.push(build_key(f).map_err(|e| format!("field {}: {e}", f.path))?);
            }
            let columns = r.columns.clone().unwrap_or_default();
            if r.columns.as_ref().is_some_and(Vec::is_empty) {
                return Err("`columns` lists at least one field".into());
            }
            for (i, c) in columns.iter().enumerate() {
                if !out.iter().any(|o| &o.path == c) {
                    return Err(format!("`columns` names {c:?}, which is not a field"));
                }
                if columns.iter().take(i).any(|d| d == c) {
                    return Err(format!("`columns` lists {c:?} twice"));
                }
            }
            Ty::Records {
                fields: out,
                columns,
            }
        }
        "" => return Err("`type` is missing".into()),
        o => return Err(format!("unknown type {o:?}")),
    })
}

fn named_of(r: &RawKey) -> Result<Option<(String, String)>, String> {
    match &r.named {
        Some((_, label)) if label.trim().is_empty() => {
            Err("`named = [id, label]` needs a label".into())
        }
        n => Ok(n.clone()),
    }
}

fn keywords_of(r: &RawKey) -> Result<Vec<String>, String> {
    if r.keywords.iter().any(|k| k.trim().is_empty()) {
        return Err("`keywords` must not hold an empty word".into());
    }
    Ok(r.keywords.iter().map(|k| k.trim().to_string()).collect())
}

fn numeric(r: &RawKey, field: &str) -> Result<(), String> {
    if r.ty == "int" || r.ty == "float" {
        Ok(())
    } else {
        Err(format!("`{field}` belongs to types int and float only"))
    }
}

fn slider_of(r: &RawKey) -> Result<bool, String> {
    match r.control.as_deref() {
        None => Ok(false),
        Some("slider") => numeric(r, "control").map(|()| true),
        Some(o) => Err(format!("unknown control {o:?} (only \"slider\")")),
    }
}

fn step_of(r: &RawKey) -> Result<Option<f64>, String> {
    let Some(v) = &r.step else { return Ok(None) };
    numeric(r, "step")?;
    let s = number(v).ok_or("`step` must be a number")?;
    if s <= 0.0 || !s.is_finite() {
        return Err("`step` must be above zero".into());
    }
    if r.ty == "int" && (s - s.floor()).abs() > 1e-9 {
        return Err("`step` of an int must be whole".into());
    }
    Ok(Some(s))
}

fn within(r: &RawKey, v: f64, what: &str) -> Result<f64, String> {
    let (min, max) = (
        r.min.as_ref().and_then(number).unwrap_or(f64::MIN),
        r.max.as_ref().and_then(number).unwrap_or(f64::MAX),
    );
    if v < min || v > max {
        return Err(format!("`{what}` {v} is outside min..max"));
    }
    Ok(v)
}

fn presets_of(r: &RawKey) -> Result<Vec<f64>, String> {
    let Some(list) = &r.presets else {
        return Ok(Vec::new());
    };
    numeric(r, "presets")?;
    let mut out: Vec<f64> = Vec::new();
    for v in list {
        let n = number(v).ok_or("`presets` must be numbers")?;
        let n = within(r, n, "presets")?;
        if out.contains(&n) {
            return Err(format!("`presets` lists {n} twice"));
        }
        out.push(n);
    }
    Ok(out)
}

fn never_of(r: &RawKey) -> Result<Option<f64>, String> {
    let Some(v) = &r.never else { return Ok(None) };
    if r.presets.is_none() {
        return Err("`never` needs `presets`".into());
    }
    let n = number(v).ok_or("`never` must be a number")?;
    let n = within(r, n, "never")?;
    if r.presets
        .iter()
        .flatten()
        .any(|p| number(p).is_some_and(|p| p == n))
    {
        return Err("`never` is also listed in `presets`".into());
    }
    Ok(Some(n))
}

fn applies_of(r: &RawKey) -> Result<Applies, String> {
    match r.applies.as_deref() {
        None | Some("live") => Ok(Applies::Live),
        Some("restart") => Ok(Applies::Restart),
        Some("login") => Ok(Applies::Login),
        Some("boot") => Ok(Applies::Boot),
        Some(o) => Err(format!(
            "unknown `applies` {o:?} (live, restart, login or boot)"
        )),
    }
}

fn build_key(r: &RawKey) -> Result<Key, String> {
    let ty = build_ty(r)?;
    let default = match &r.default {
        None => None,
        Some(d) => Some(validate(&ty, d).map_err(|e| format!("default: {e}"))?),
    };
    if r.label.trim().is_empty() {
        return Err("`label` is missing".into());
    }
    Ok(Key {
        path: r.path.clone(),
        group: r.group.clone(),
        ty,
        default,
        label: r.label.clone(),
        help: r.help.clone(),
        unit: r.unit.clone(),
        keywords: keywords_of(r)?,
        slider: slider_of(r)?,
        step: step_of(r)?,
        presets: presets_of(r)?,
        never: never_of(r)?,
        applies: applies_of(r)?,
        advanced: r.advanced,
        machine: r.machine,
    })
}

fn validate(ty: &Ty, v: &Value) -> Result<Value, String> {
    let wrong = |want: &str| format!("must be {want}");
    let text = |v: &Value| -> Result<String, String> {
        match v {
            Value::String(s) if !s.contains('\0') => Ok(s.clone()),
            _ => Err(wrong("text")),
        }
    };
    Ok(match ty {
        Ty::Bool => match v {
            Value::Boolean(_) => v.clone(),
            _ => return Err(wrong("true or false")),
        },
        Ty::Int { min, max } => {
            let Value::Integer(n) = v else {
                return Err(wrong("a whole number"));
            };
            if *n < *min || *n > *max {
                return Err(format!("{n} is outside {min}..={max}"));
            }
            v.clone()
        }
        Ty::Float { min, max } => {
            let f = number(v)
                .filter(|f| f.is_finite())
                .ok_or_else(|| wrong("a number"))?;
            if f < *min || f > *max {
                return Err(format!("{f} is outside {min}..={max}"));
            }
            Value::Float(f)
        }
        Ty::String => Value::String(text(v)?),
        Ty::Choice(choices) => {
            let s = text(v)?;
            if !choices.iter().any(|(id, _)| *id == s) {
                let ids: Vec<&str> = choices.iter().map(|(id, _)| id.as_str()).collect();
                return Err(format!("{s:?} is not one of {}", ids.join(", ")));
            }
            Value::String(s)
        }
        Ty::Path { unset, .. } => {
            let s = text(v)?;
            if s.trim().is_empty() && unset.is_none() {
                return Err(wrong("a path"));
            }
            Value::String(s)
        }
        Ty::Color { named } => {
            let s = text(v)?;
            let is_named = named.as_ref().is_some_and(|(id, _)| *id == s);
            if !is_named && rot_theme::Rgba::parse(&s).is_err() {
                return Err(wrong(
                    match named {
                        Some((id, _)) => format!("#rrggbb, #rrggbbaa or {id}"),
                        None => "#rrggbb or #rrggbbaa".into(),
                    }
                    .as_str(),
                ));
            }
            Value::String(s)
        }
        Ty::Pick { named, .. } => {
            let s = text(v)?;
            let is_named = named.as_ref().is_some_and(|(id, _)| *id == s);
            if (s.trim().is_empty() && !is_named) || s.chars().any(char::is_control) {
                return Err(wrong("a name from the list"));
            }
            Value::String(s)
        }
        Ty::Time => {
            let s = text(v)?;
            if parse_time(&s).is_none() {
                return Err(wrong("a time such as 07:30"));
            }
            Value::String(s)
        }
        Ty::Font { .. } => {
            let s = text(v)?;
            if s.trim().is_empty() || s.chars().any(char::is_control) {
                return Err(wrong("a font family name"));
            }
            Value::String(s)
        }
        Ty::Chord => {
            let s = text(v)?;
            Value::String(
                Chord::parse(&s)
                    .map_err(|e| format!("{s:?}: {e}"))?
                    .to_string(),
            )
        }
        Ty::Subset { .. } => {
            let Value::Array(a) = v else {
                return Err(wrong("a list of names"));
            };
            let mut seen = BTreeSet::new();
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let name = text(x)?;
                if name.trim().is_empty() || !seen.insert(name.clone()) {
                    return Err(wrong("a list of distinct names"));
                }
                out.push(Value::String(name));
            }
            Value::Array(out)
        }
        Ty::List(item) => {
            let Value::Array(a) = v else {
                return Err(wrong("a list"));
            };
            let mut out = Vec::with_capacity(a.len());
            for (i, x) in a.iter().enumerate() {
                out.push(validate(item, x).map_err(|e| format!("item {}: {e}", i + 1))?);
            }
            Value::Array(out)
        }
        Ty::Map { key, value } => {
            let Value::Table(t) = v else {
                return Err(wrong("a table"));
            };
            let mut out = Table::new();
            for (k, x) in t {
                let Value::String(k) = validate(key, &Value::String(k.clone()))
                    .map_err(|e| format!("key {k:?}: {e}"))?
                else {
                    continue;
                };
                out.insert(
                    k.clone(),
                    validate(value, x).map_err(|e| format!("{k}: {e}"))?,
                );
            }
            Value::Table(out)
        }
        Ty::Records { fields, .. } => {
            let Value::Array(a) = v else {
                return Err(wrong("a list of tables"));
            };
            let mut out = Vec::with_capacity(a.len());
            for (i, r) in a.iter().enumerate() {
                out.push(validate_record(fields, r).map_err(|e| format!("record {}: {e}", i + 1))?);
            }
            Value::Array(out)
        }
    })
}

pub fn parse_time(s: &str) -> Option<(u8, u8)> {
    let (h, m) = s.split_once(':')?;
    let ok = |t: &str| t.len() == 2 && t.bytes().all(|b| b.is_ascii_digit());
    if !(ok(h) && ok(m)) {
        return None;
    }
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

fn subset_sources(ty: &Ty) -> Vec<&str> {
    match ty {
        Ty::Subset { from } => vec![from.as_str()],
        Ty::Records { fields, .. } => fields.iter().flat_map(|f| subset_sources(&f.ty)).collect(),
        _ => Vec::new(),
    }
}

fn unknown_members(ty: &Ty, v: &Value, merged: &Table, path: &str, out: &mut Vec<Diagnostic>) {
    match (ty, v) {
        (Ty::Subset { from }, Value::Array(a)) => {
            let known: Vec<&str> = get_path(merged, from)
                .and_then(Value::as_array)
                .map(|n| n.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for name in a.iter().filter_map(Value::as_str) {
                if !known.contains(&name) {
                    out.push(diag(path, format!("{name:?} is not listed in {from}")));
                }
            }
        }
        (Ty::Records { fields, .. }, Value::Array(rows)) => {
            for (i, row) in rows.iter().enumerate() {
                for f in fields {
                    if let Some(x) = row.get(&f.path) {
                        unknown_members(&f.ty, x, merged, &format!("{path}[{i}].{}", f.path), out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn validate_record(fields: &[Key], v: &Value) -> Result<Value, String> {
    let Value::Table(t) = v else {
        return Err("must be a table".into());
    };
    if let Some(k) = t.keys().find(|k| !fields.iter().any(|f| f.path == **k)) {
        return Err(format!("unknown field {k}"));
    }
    let mut out = Table::new();
    for f in fields {
        match (t.get(&f.path), &f.default) {
            (Some(x), _) => {
                out.insert(
                    f.path.clone(),
                    validate(&f.ty, x).map_err(|e| format!("{}: {e}", f.path))?,
                );
            }
            (None, Some(d)) => {
                out.insert(f.path.clone(), d.clone());
            }
            (None, None) => return Err(format!("{} is missing", f.path)),
        }
    }
    Ok(Value::Table(out))
}

fn get_path<'a>(t: &'a Table, path: &str) -> Option<&'a Value> {
    let mut cur = t;
    let mut parts = path.split('.').peekable();
    while let Some(p) = parts.next() {
        let v = cur.get(p)?;
        if parts.peek().is_none() {
            return Some(v);
        }
        cur = v.as_table()?;
    }
    None
}

fn remove_path(t: &mut Table, path: &str) -> Option<Value> {
    match path.split_once('.') {
        None => t.remove(path),
        Some((head, rest)) => match t.get_mut(head) {
            Some(Value::Table(n)) => remove_path(n, rest),
            _ => None,
        },
    }
}

fn insert_path(t: &mut Table, path: &str, v: Value) {
    match path.split_once('.') {
        None => {
            t.insert(path.to_string(), v);
        }
        Some((head, rest)) => {
            let e = t
                .entry(head.to_string())
                .or_insert_with(|| Value::Table(Table::new()));
            if let Value::Table(n) = e {
                insert_path(n, rest, v);
            }
        }
    }
}

fn diag(key: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        file: None,
        key: key.into(),
        message: message.into(),
    }
}

fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|l| l.contains(needle))
        .map_or(1, |i| i + 1)
}

fn resolve_chords(
    commands: &[Command],
    user: &BTreeMap<String, Vec<Chord>>,
) -> (Vec<(String, Vec<Chord>)>, Vec<Diagnostic>) {
    let defaults = |c: &Command| Chord::parse_list(&c.chord).unwrap_or_default();
    let mut eff: Vec<(String, Vec<Chord>, bool)> = commands
        .iter()
        .map(|c| match user.get(&c.name) {
            Some(u) => (c.name.clone(), u.clone(), true),
            None => (c.name.clone(), defaults(c), false),
        })
        .collect();
    let mut diags = Vec::new();
    'again: loop {
        let mut owner: BTreeMap<String, usize> = BTreeMap::new();
        for i in 0..eff.len() {
            let Some((name, chords, _)) = eff.get(i) else {
                continue;
            };
            for ch in chords {
                let text = ch.to_string();
                let Some(&o) = owner.get(&text) else {
                    owner.insert(text, i);
                    continue;
                };
                let other = eff.get(o).map(|e| e.0.clone()).unwrap_or_default();
                let message = format!("{text} is already bound to {other}");
                let revert = [i, o]
                    .into_iter()
                    .find(|&j| eff.get(j).is_some_and(|e| e.2));
                match revert {
                    Some(j) => {
                        if let Some(e) = eff.get_mut(j) {
                            e.1 = commands
                                .iter()
                                .find(|c| c.name == e.0)
                                .map(defaults)
                                .unwrap_or_default();
                            e.2 = false;
                            diags.push(diag(
                                format!("keys.{}", e.0),
                                format!("{message}; using the default"),
                            ));
                        }
                    }
                    None => {
                        let name = name.clone();
                        if let Some(e) = eff.get_mut(i) {
                            e.1.retain(|c| c.to_string() != text);
                        }
                        diags.push(diag(format!("keys.{name}"), message));
                    }
                }
                continue 'again;
            }
        }
        break;
    }
    (eff.into_iter().map(|(n, c, _)| (n, c)).collect(), diags)
}

fn join_chords(chords: &[Chord]) -> String {
    chords
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("|")
}

impl Schema {
    pub fn parse(text: &str) -> Result<Schema, Invalid> {
        Schema::parse_depth(text, 0)
    }

    fn parse_depth(text: &str, depth: usize) -> Result<Schema, Invalid> {
        let raw: RawSchema = toml::from_str(text).map_err(|e| {
            let line = e.span().map_or(1, |s| {
                text.get(..s.start)
                    .map_or(1, |head| head.matches('\n').count() + 1)
            });
            Invalid(vec![diag(format!("line {line}"), e.message())])
        })?;
        let mut errs: Vec<Diagnostic> = Vec::new();
        let mut at = |needle: String, message: String| {
            errs.push(diag(format!("line {}", line_of(text, &needle)), message));
        };
        if !ident(&raw.component, &['-']) {
            at(
                format!("component = \"{}\"", raw.component),
                "`component` must be a lower-case file stem".into(),
            );
        }
        if raw.schema < 1 {
            at("schema =".into(), "`schema` starts at 1".into());
        }
        let mut s = Schema {
            component: raw.component.clone(),
            version: raw.schema,
            title: raw.title.clone(),
            app: raw.app.clone(),
            groups: Vec::new(),
            keys: Vec::new(),
            commands: Vec::new(),
        };
        for inc in &raw.include {
            let found = COMPILED.iter().find(|(n, _)| n == inc);
            let Some((_, src)) = found.filter(|_| depth < MAX_INCLUDE_DEPTH) else {
                at(format!("\"{inc}\""), format!("unknown include {inc:?}"));
                continue;
            };
            match Schema::parse_depth(src, depth + 1) {
                Ok(i) => s.absorb(i),
                Err(e) => at(
                    format!("\"{inc}\""),
                    format!(
                        "include {inc:?}: {}",
                        e.0.first().map(|d| d.to_string()).unwrap_or_default()
                    ),
                ),
            }
        }
        let mut seen = BTreeSet::new();
        for g in &raw.group {
            if !ident(&g.id, &['_', '-']) || !seen.insert(g.id.as_str()) {
                at(
                    format!("id = \"{}\"", g.id),
                    format!("group id {:?} is not a unique plain name", g.id),
                );
            }
            s.put_group(Group {
                id: g.id.clone(),
                title: g.title.clone(),
                help: g.help.clone(),
            });
        }
        let mut seen = BTreeSet::new();
        for r in &raw.key {
            let needle = format!("path = \"{}\"", r.path);
            let segments_ok = r.path.split('.').all(|p| ident(p, &['_', '-']));
            if !segments_ok || RESERVED.contains(&r.path.split('.').next().unwrap_or("")) {
                at(
                    needle,
                    format!(
                        "key path {:?} is not a plain dotted name (`schema` and `keys` are reserved)",
                        r.path
                    ),
                );
                continue;
            }
            if !seen.insert(r.path.as_str()) {
                at(needle, format!("key {:?} is listed twice", r.path));
                continue;
            }
            if !s.groups.iter().any(|g| g.id == r.group) {
                at(
                    needle.clone(),
                    format!("{}: unknown group {:?}", r.path, r.group),
                );
            }
            match build_key(r) {
                Ok(k) => s.put_key(k),
                Err(e) => at(needle, format!("{}: {e}", r.path)),
            }
        }
        let paths: Vec<&str> = s.keys.iter().map(|k| k.path.as_str()).collect();
        for p in &paths {
            if let Some(q) = paths.iter().find(|q| q.starts_with(&format!("{p}."))) {
                at(
                    format!("path = \"{p}\""),
                    format!("key {p:?} is a value, but {q:?} is inside it"),
                );
            }
        }
        for k in &s.keys {
            for f in subset_sources(&k.ty) {
                let names = s
                    .key(f)
                    .filter(|n| matches!(&n.ty, Ty::List(i) if **i == Ty::String));
                if names.is_none() {
                    at(
                        format!("path = \"{}\"", k.path),
                        format!("{}: subset source {f:?} is not a list of text", k.path),
                    );
                }
            }
        }
        let mut seen = BTreeSet::new();
        for c in &raw.command {
            let needle = format!("name = \"{}\"", c.name);
            if !ident(&c.name, &['_', '.', '-']) || !seen.insert(c.name.as_str()) {
                at(
                    needle,
                    format!("command name {:?} is not a unique plain name", c.name),
                );
                continue;
            }
            let scope = match c.scope.as_str() {
                "global" => Scope::Global,
                "focused" => Scope::Focused,
                o => {
                    at(
                        needle,
                        format!("{}: `scope` is global or focused, not {o:?}", c.name),
                    );
                    continue;
                }
            };
            if let Err(e) = Chord::parse_list(&c.chord) {
                at(needle, format!("{}: chord {:?}: {e}", c.name, c.chord));
                continue;
            }
            if c.label.trim().is_empty() {
                at(needle, format!("{}: `label` is missing", c.name));
                continue;
            }
            s.put_command(Command {
                name: c.name.clone(),
                chord: c.chord.clone(),
                scope,
                label: c.label.clone(),
                menu: c.menu.clone(),
            });
        }
        if errs.is_empty() {
            let (_, clashes) = resolve_chords(&s.commands, &BTreeMap::new());
            errs.extend(clashes);
        }
        if errs.is_empty() {
            Ok(s)
        } else {
            Err(Invalid(errs))
        }
    }

    fn absorb(&mut self, inc: Schema) {
        for g in inc.groups {
            self.put_group(g);
        }
        for k in inc.keys {
            self.put_key(k);
        }
        for c in inc.commands {
            self.put_command(c);
        }
    }

    fn put_group(&mut self, g: Group) {
        match self.groups.iter_mut().find(|x| x.id == g.id) {
            Some(x) => *x = g,
            None => self.groups.push(g),
        }
    }

    fn put_key(&mut self, k: Key) {
        match self.keys.iter_mut().find(|x| x.path == k.path) {
            Some(x) => *x = k,
            None => self.keys.push(k),
        }
    }

    fn put_command(&mut self, c: Command) {
        match self.commands.iter_mut().find(|x| x.name == c.name) {
            Some(x) => *x = c,
            None => self.commands.push(c),
        }
    }

    pub fn component(&self) -> &str {
        &self.component
    }

    pub fn version(&self) -> i64 {
        self.version
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn without_machine_keys(&self, t: &mut Table) -> Vec<Diagnostic> {
        self.keys
            .iter()
            .filter(|k| k.machine)
            .filter_map(|k| remove_path(t, &k.path).map(|_| k))
            .map(|k| {
                diag(
                    &k.path,
                    format!(
                        "is machine policy: set it in /etc/rot/{}.toml; ignored here",
                        self.component()
                    ),
                )
            })
            .collect()
    }

    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    pub fn key(&self, path: &str) -> Option<&Key> {
        self.keys.iter().find(|k| k.path == path)
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn command(&self, name: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.name == name)
    }

    fn has_inside(&self, prefix: &str) -> bool {
        let p = format!("{prefix}.");
        self.keys.iter().any(|k| k.path.starts_with(&p))
    }

    pub fn defaults(&self) -> Table {
        self.finish(Table::new()).0
    }

    pub fn check_layer(&self, input: &Table) -> (Table, Vec<Diagnostic>) {
        let mut out = Table::new();
        let mut diags = Vec::new();
        for k in &self.keys {
            let Some(v) = get_path(input, &k.path) else {
                continue;
            };
            let valid = match &k.ty {
                Ty::Records { fields, .. } => self.check_records(k, fields, v, &mut diags),
                ty => match validate(ty, v) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        diags.push(diag(&k.path, e));
                        None
                    }
                },
            };
            if let Some(v) = valid {
                insert_path(&mut out, &k.path, v);
            }
        }
        self.unknown(input, "", &mut diags);
        if let Some(keys) = input.get("keys") {
            self.check_keys(keys, &mut out, &mut diags);
        }
        (out, diags)
    }

    fn check_records(
        &self,
        k: &Key,
        fields: &[Key],
        v: &Value,
        diags: &mut Vec<Diagnostic>,
    ) -> Option<Value> {
        let Value::Array(a) = v else {
            diags.push(diag(&k.path, "must be a list of tables"));
            return None;
        };
        let mut good = Vec::new();
        for (i, r) in a.iter().enumerate() {
            match validate_record(fields, r) {
                Ok(r) => good.push(r),
                Err(e) => diags.push(diag(
                    format!("{}[{}]", k.path, i + 1),
                    format!("{e}; record dropped"),
                )),
            }
        }
        Some(Value::Array(good))
    }

    fn unknown(&self, t: &Table, prefix: &str, diags: &mut Vec<Diagnostic>) {
        for (name, v) in t {
            let p = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            };
            if self.key(&p).is_some() || (prefix.is_empty() && RESERVED.contains(&name.as_str())) {
                continue;
            }
            match v {
                Value::Table(n) if self.has_inside(&p) => self.unknown(n, &p, diags),
                _ => diags.push(diag(p, "unknown key; ignored")),
            }
        }
    }

    fn check_keys(&self, v: &Value, out: &mut Table, diags: &mut Vec<Diagnostic>) {
        let Value::Table(t) = v else {
            diags.push(diag("keys", "must be a table of command = chords"));
            return;
        };
        let mut good = Table::new();
        for (name, v) in t {
            let key = format!("keys.{name}");
            if self.command(name).is_none() {
                diags.push(diag(key, "unknown command; ignored"));
                continue;
            }
            let chords = match v {
                Value::String(s) => Chord::parse_list(s).map_err(|e| format!("{s:?}: {e}")),
                _ => Err("must be text such as \"Ctrl+S\" or \"\" to unbind".into()),
            };
            match chords {
                Ok(c) => {
                    good.insert(name.clone(), Value::String(join_chords(&c)));
                }
                Err(e) => diags.push(diag(key, e)),
            }
        }
        out.insert("keys".into(), Value::Table(good));
    }

    pub fn finish(&self, mut merged: Table) -> (Table, Vec<Diagnostic>) {
        for k in &self.keys {
            if get_path(&merged, &k.path).is_none()
                && let Some(d) = &k.default
            {
                insert_path(&mut merged, &k.path, d.clone());
            }
        }
        let mut diags = Vec::new();
        for k in &self.keys {
            if let Some(v) = get_path(&merged, &k.path) {
                unknown_members(&k.ty, v, &merged, &k.path, &mut diags);
            }
        }
        let user: BTreeMap<String, Vec<Chord>> = merged
            .get("keys")
            .and_then(Value::as_table)
            .map(|t| {
                t.iter()
                    .filter_map(|(n, v)| Some((n.clone(), Chord::parse_list(v.as_str()?).ok()?)))
                    .collect()
            })
            .unwrap_or_default();
        let (eff, clashes) = resolve_chords(&self.commands, &user);
        diags.extend(clashes);
        merged.remove("keys");
        if !eff.is_empty() {
            let keys: Table = eff
                .into_iter()
                .map(|(n, c)| (n, Value::String(join_chords(&c))))
                .collect();
            merged.insert("keys".into(), Value::Table(keys));
        }
        (merged, diags)
    }

    pub fn check(&self, input: &Table) -> (Table, Vec<Diagnostic>) {
        let (valid, mut diags) = self.check_layer(input);
        let (table, more) = self.finish(valid);
        diags.extend(more);
        (table, diags)
    }

    pub fn value_from_text(&self, path: &str, text: &str) -> Value {
        let verbatim = match self.key(path).map(|k| &k.ty) {
            Some(
                Ty::String
                | Ty::Choice(_)
                | Ty::Path { .. }
                | Ty::Color { .. }
                | Ty::Font { .. }
                | Ty::Pick { .. }
                | Ty::Time
                | Ty::Chord,
            ) => true,
            None => path.starts_with("keys."),
            _ => false,
        };
        if verbatim {
            Value::String(text.to_string())
        } else {
            crate::config::parse_value(text)
        }
    }

    pub fn render_defaults(&self) -> String {
        let mut out = format!("schema = {}\n", self.version);
        let mut tables: Vec<String> = Vec::new();
        for k in &self.keys {
            let t = k.path.rsplit_once('.').map_or("", |(t, _)| t).to_string();
            if !tables.contains(&t) {
                tables.push(t);
            }
        }
        tables.sort_by(|a, b| (!a.is_empty(), a).cmp(&(!b.is_empty(), b)));
        for table in &tables {
            if !table.is_empty() {
                let _ = write!(out, "\n[{table}]\n");
            }
            for k in self
                .keys
                .iter()
                .filter(|k| k.path.rsplit_once('.').map_or("", |(t, _)| t) == table)
            {
                let name = k.path.rsplit_once('.').map_or(k.path.as_str(), |(_, n)| n);
                if let Some(d) = &k.default {
                    let _ = writeln!(out, "{name} = {d}");
                }
            }
        }
        if !self.commands.is_empty() {
            out.push_str("\n[keys]\n");
            for c in &self.commands {
                let _ = writeln!(out, "\"{}\" = \"{}\"", c.name, c.chord);
            }
        }
        out
    }
}

pub fn load_registry() -> (Vec<Schema>, Vec<Diagnostic>) {
    let mut found: BTreeMap<String, Schema> = BTreeMap::new();
    let mut diags = Vec::new();
    for (name, src) in COMPILED {
        match Schema::parse(src) {
            Ok(s) => {
                found.insert((*name).to_string(), s);
            }
            Err(e) => diags.extend(e.0),
        }
    }
    let dir = crate::appearance::data_dir().join("schema");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".schema.toml"))
        })
        .collect();
    files.sort();
    for f in files {
        match load_file(&f) {
            Ok(s) => {
                found.insert(s.component.clone(), s);
            }
            Err(Invalid(ds)) => diags.extend(ds.into_iter().map(|mut d| {
                d.file = Some(f.clone());
                d
            })),
        }
    }
    (found.into_values().collect(), diags)
}

pub fn builtin(name: &str) -> Option<Schema> {
    COMPILED
        .iter()
        .find(|(n, _)| *n == name)
        .and_then(|(_, src)| Schema::parse(src).ok())
}

pub fn registry() -> Vec<Schema> {
    load_registry().0
}

pub fn shared() -> &'static [Schema] {
    static ALL: std::sync::OnceLock<Vec<Schema>> = std::sync::OnceLock::new();
    ALL.get_or_init(registry)
}

pub fn rot() -> Option<&'static Schema> {
    static ROT: std::sync::OnceLock<Option<Schema>> = std::sync::OnceLock::new();
    ROT.get_or_init(|| builtin("rot")).as_ref()
}

pub fn find(component: &str) -> Option<Schema> {
    registry().into_iter().find(|s| s.component == component)
}

pub fn load_file(path: &Path) -> Result<Schema, Invalid> {
    let text = rot_sys::fsutil::read_capped(path, 1 << 20).map_err(|e| {
        Invalid(vec![Diagnostic {
            file: Some(path.to_path_buf()),
            key: String::new(),
            message: format!("{e:#}"),
        }])
    })?;
    Schema::parse(&text)
}
