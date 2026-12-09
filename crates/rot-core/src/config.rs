use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};
use toml_edit::{DocumentMut, Item, TableLike};

use crate::schema::Schema;

pub const SCHEMA: i64 = 1;
pub const MACHINE_PATH: &str = "/etc/rot/rot.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub schema: i64,

    pub appearance: Table,
    pub desktop: DesktopConfig,

    pub backup: crate::backup::BackupConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct DesktopConfig {
    pub session: Option<String>,

    pub terminal: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub file: Option<PathBuf>,
    pub key: String,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(p) = &self.file {
            write!(f, "{}: ", p.display())?;
        }
        if self.key.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.key, self.message)
        }
    }
}

#[derive(Debug)]
pub struct Invalid(pub Vec<Diagnostic>);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Invalid {}

type Migration = fn(&mut Table);
const MIGRATIONS: &[Migration] = &[|_| {}];

pub fn migrate(table: &mut Table) -> Result<(), Diagnostic> {
    let mut v = match table.get("schema") {
        None => 0,
        Some(Value::Integer(n)) => *n,
        Some(_) => {
            return Err(Diagnostic {
                file: None,
                key: "schema".into(),
                message: "must be an integer".into(),
            });
        }
    };
    if v > SCHEMA {
        return Err(Diagnostic {
            file: None,
            key: "schema".into(),
            message: format!(
                "written by a newer Rot (schema {v}, this version reads up to {SCHEMA})"
            ),
        });
    }
    while v < SCHEMA {
        let step = usize::try_from(v).map_err(|_| Diagnostic {
            file: None,
            key: "schema".into(),
            message: "must not be negative".into(),
        })?;
        let Some(migrate) = MIGRATIONS.get(step) else {
            return Err(Diagnostic {
                file: None,
                key: "schema".into(),
                message: format!("no migration from schema {v}; this version reads up to {SCHEMA}"),
            });
        };
        migrate(table);
        v += 1;
    }
    table.insert("schema".into(), Value::Integer(SCHEMA));
    Ok(())
}

pub fn merge(base: &mut Table, over: Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(Value::Table(b)), Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

fn parse_layer(text: &str, file: Option<&Path>) -> Result<Table, Diagnostic> {
    let mut t: Table = toml::from_str(text).map_err(|e| Diagnostic {
        file: file.map(Path::to_path_buf),
        key: String::new(),
        message: e.message().to_string(),
    })?;
    migrate(&mut t).map_err(|mut d| {
        d.file = file.map(Path::to_path_buf);
        d
    })?;
    Ok(t)
}

pub type SectionCheck<'a> = &'a dyn Fn(&Table) -> Vec<(String, String)>;

pub fn from_layers(
    layers: &[(Option<&Path>, &str)],
    appearance: Option<SectionCheck<'_>>,
) -> Result<Config, Invalid> {
    let mut merged = Table::new();
    let mut diags = Vec::new();
    for (file, text) in layers {
        match parse_layer(text, *file) {
            Ok(t) => merge(&mut merged, t),
            Err(d) => diags.push(d),
        }
    }
    if !diags.is_empty() {
        return Err(Invalid(diags));
    }
    merged.insert("schema".into(), Value::Integer(SCHEMA));
    let cfg: Config = Config::deserialize(merged).map_err(|e| {
        Invalid(vec![Diagnostic {
            file: None,
            key: String::new(),
            message: e.message().to_string(),
        }])
    })?;
    let mut diags: Vec<Diagnostic> = cfg
        .backup
        .problems()
        .into_iter()
        .map(|(k, m)| Diagnostic {
            file: None,
            key: format!("backup.{k}"),
            message: m,
        })
        .collect();
    if let Some(t) = &cfg.desktop.terminal
        && (t.trim().is_empty() || t.contains(['\0', '\n']))
    {
        diags.push(Diagnostic {
            file: None,
            key: "desktop.terminal".into(),
            message:
                "must be a desktop file id such as \"foot.desktop\" or a command such as \"foot\""
                    .into(),
        });
    }
    if let Some(check) = appearance {
        for (k, m) in check(&cfg.appearance) {
            diags.push(Diagnostic {
                file: None,
                key: if k == "*" {
                    "appearance".into()
                } else {
                    format!("appearance.{k}")
                },
                message: m,
            });
        }
    }
    if diags.is_empty() {
        Ok(cfg)
    } else {
        Err(Invalid(diags))
    }
}

pub struct LegacyComponent<'a> {
    pub name: &'a str,

    pub schema: i64,

    pub migrations: &'a [fn(&mut Table)],
}

pub fn legacy_component_from_layers<T: serde::de::DeserializeOwned>(
    c: &LegacyComponent<'_>,
    layers: &[(Option<&Path>, &str)],
) -> Result<T, Invalid> {
    let mut merged = Table::new();
    let mut diags = Vec::new();
    for (file, text) in layers {
        let at = |message: String, key: &str| Diagnostic {
            file: file.map(Path::to_path_buf),
            key: key.into(),
            message,
        };
        let mut t: Table = match toml::from_str(text) {
            Ok(t) => t,
            Err(e) => {
                diags.push(at(e.message().to_string(), ""));
                continue;
            }
        };
        let v = match t.get("schema") {
            None => 0,
            Some(Value::Integer(n)) if *n >= 0 => *n,
            Some(_) => {
                diags.push(at("must be a non-negative integer".into(), "schema"));
                continue;
            }
        };
        if v > c.schema {
            diags.push(at(
                format!(
                    "written by a newer Rot (schema {v}, this version reads up to {})",
                    c.schema
                ),
                "schema",
            ));
            continue;
        }
        for m in c.migrations.iter().take(c.schema as usize).skip(v as usize) {
            m(&mut t);
        }
        t.remove("schema");
        merge(&mut merged, t);
    }
    if !diags.is_empty() {
        return Err(Invalid(diags));
    }
    T::deserialize(merged).map_err(|e| {
        Invalid(vec![Diagnostic {
            file: None,
            key: String::new(),
            message: e.message().to_string(),
        }])
    })
}

pub fn load_legacy_component<T: serde::de::DeserializeOwned>(c: &LegacyComponent<'_>) -> Result<T> {
    let machine = PathBuf::from(format!("/etc/rot/{}.toml", c.name));
    let user = rot_sys::fsutil::xdg_config_home()?.join(format!("rot/{}.toml", c.name));
    let read = |p: &Path| rot_sys::fsutil::read_opt(p).map(Option::unwrap_or_default);
    let (mt, ut) = (read(&machine)?, read(&user)?);
    legacy_component_from_layers(c, &[(Some(&machine), &mt), (Some(&user), &ut)])
        .map_err(anyhow::Error::from)
}

pub type Migrations<'a> = &'a [fn(&mut Table)];

#[derive(Debug)]
pub struct Loaded<T> {
    pub value: T,
    pub problems: Vec<Diagnostic>,
}

pub fn machine_file(component: &str) -> PathBuf {
    PathBuf::from(format!("/etc/rot/{component}.toml"))
}

pub fn user_file(component: &str) -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join(format!("rot/{component}.toml")))
}

pub fn parse_layer_with(
    schema: &Schema,
    migrations: Migrations<'_>,
    text: &str,
) -> Result<(Table, Vec<Diagnostic>), Diagnostic> {
    let at = |message: String, key: &str| Diagnostic {
        file: None,
        key: key.into(),
        message,
    };
    let mut t: Table = toml::from_str(text).map_err(|e| at(e.message().to_string(), ""))?;
    let v = match t.get("schema") {
        None => 0,
        Some(Value::Integer(n)) if *n >= 0 => *n,
        Some(_) => return Err(at("must be a non-negative integer".into(), "schema")),
    };
    if v > schema.version() {
        return Err(at(
            format!(
                "written by a newer Rot (schema {v}, this version reads up to {})",
                schema.version()
            ),
            "schema",
        ));
    }
    let (from, to) = (usize::try_from(v).unwrap_or(0), schema.version());
    for m in migrations
        .iter()
        .take(usize::try_from(to).unwrap_or(0))
        .skip(from)
    {
        m(&mut t);
    }
    t.remove("schema");
    Ok(schema.check_layer(&t))
}

fn with_file(file: Option<&Path>, mut d: Diagnostic) -> Diagnostic {
    d.file = file.map(Path::to_path_buf);
    d
}

pub fn component_from_layers<T: serde::de::DeserializeOwned + Default>(
    schema: &Schema,
    migrations: Migrations<'_>,
    layers: &[(Option<&Path>, &str)],
) -> Loaded<T> {
    let mut merged = Table::new();
    let mut problems = Vec::new();
    for (file, text) in layers {
        match parse_layer_with(schema, migrations, text) {
            Ok((t, ds)) => {
                problems.extend(ds.into_iter().map(|d| with_file(*file, d)));
                merge(&mut merged, t);
            }
            Err(d) => problems.push(with_file(*file, d)),
        }
    }
    let (table, more) = schema.finish(merged);
    problems.extend(more);
    let value = match T::deserialize(table) {
        Ok(v) => v,
        Err(e) => {
            problems.push(Diagnostic {
                file: None,
                key: schema.component().into(),
                message: format!("the schema and the program disagree: {}", e.message()),
            });
            T::deserialize(schema.defaults()).unwrap_or_default()
        }
    };
    Loaded { value, problems }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerTexts {
    pub component: String,
    pub layers: Vec<(PathBuf, String)>,
    pub problems: Vec<Diagnostic>,
}

pub fn read_layers(component: &str) -> LayerTexts {
    let mut out = LayerTexts {
        component: component.to_string(),
        ..LayerTexts::default()
    };
    let mut files = vec![machine_file(component)];
    match user_file(component) {
        Ok(f) => files.push(f),
        Err(e) => out.problems.push(Diagnostic {
            file: None,
            key: String::new(),
            message: format!("{e:#}"),
        }),
    }
    for f in files {
        match rot_sys::fsutil::read_opt(&f) {
            Ok(t) => out.layers.push((f, t.unwrap_or_default())),
            Err(e) => out.problems.push(Diagnostic {
                file: Some(f),
                key: String::new(),
                message: format!("{e:#}"),
            }),
        }
    }
    out
}

impl LayerTexts {
    pub fn parse<T: serde::de::DeserializeOwned + Default>(
        &self,
        schema: &Schema,
        migrations: Migrations<'_>,
    ) -> Loaded<T> {
        let layers: Vec<(Option<&Path>, &str)> = self
            .layers
            .iter()
            .map(|(f, t)| (Some(f.as_path()), t.as_str()))
            .collect();
        let mut loaded = component_from_layers(schema, migrations, &layers);
        let mut problems = self.problems.clone();
        problems.append(&mut loaded.problems);
        loaded.problems = problems;
        loaded
    }
}

pub fn load_component<T: serde::de::DeserializeOwned + Default>(
    schema: &Schema,
    migrations: Migrations<'_>,
) -> Loaded<T> {
    read_layers(schema.component()).parse(schema, migrations)
}

pub fn schema_validator<'a>(
    schema: &'a Schema,
    migrations: Migrations<'a>,
) -> impl Fn(&str) -> Result<(), Invalid> + 'a {
    move |text| {
        let (t, mut diags) =
            parse_layer_with(schema, migrations, text).map_err(|d| Invalid(vec![d]))?;
        diags.extend(schema.finish(t).1);
        if diags.is_empty() {
            Ok(())
        } else {
            Err(Invalid(diags))
        }
    }
}

pub fn lookup<'a>(table: &'a Table, path: &str) -> Option<&'a Value> {
    if let Some(command) = path.strip_prefix("keys.") {
        return table.get("keys")?.get(command);
    }
    let mut parts = path.split('.');
    let mut cur = table.get(parts.next()?)?;
    for p in parts {
        cur = cur.get(p)?;
    }
    Some(cur)
}

pub fn parses_as_toml(text: &str) -> Result<(), Invalid> {
    toml::from_str::<Table>(text).map(|_| ()).map_err(|e| {
        Invalid(vec![Diagnostic {
            file: None,
            key: String::new(),
            message: e.message().to_string(),
        }])
    })
}

pub fn user_path() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("rot/rot.toml"))
}

pub fn load(appearance: Option<SectionCheck<'_>>) -> Result<Config> {
    let user = user_path()?;
    let machine = PathBuf::from(MACHINE_PATH);
    let read = |p: &Path| rot_sys::fsutil::read_opt(p).map(Option::unwrap_or_default);
    let mt = read(&machine)?;
    let ut = read(&user)?;
    from_layers(&[(Some(&machine), &mt), (Some(&user), &ut)], appearance)
        .map_err(anyhow::Error::from)
}

#[derive(Debug, Default)]
pub struct Live {
    current: Config,
}

impl Live {
    pub fn new(initial: Config) -> Live {
        Live { current: initial }
    }

    pub fn get(&self) -> &Config {
        &self.current
    }

    pub fn reload(&mut self, candidate: Result<Config, Invalid>) -> Result<bool, Invalid> {
        let c = candidate?;
        let changed = c != self.current;
        self.current = c;
        Ok(changed)
    }
}

pub type Validator<'a> = &'a dyn Fn(&str) -> Result<(), Invalid>;

pub fn rot_toml_validator<'a>(
    appearance: Option<SectionCheck<'a>>,
) -> impl Fn(&str) -> Result<(), Invalid> + 'a {
    move |text| from_layers(&[(None, text)], appearance).map(|_| ())
}

fn dotted(path: &str) -> Result<(Vec<&str>, &str)> {
    if let Some(command) = path.strip_prefix("keys.")
        && !command.is_empty()
    {
        return Ok((vec!["keys"], command));
    }
    let keys: Vec<&str> = path.split('.').collect();
    if keys.iter().any(|k| k.is_empty()) {
        anyhow::bail!("invalid key {path:?}");
    }
    let Some((last, parents)) = keys.split_last() else {
        anyhow::bail!("invalid key {path:?}");
    };
    Ok((parents.to_vec(), last))
}

fn load_document(file: &Path) -> Result<Option<DocumentMut>> {
    let Some(text) = rot_sys::fsutil::read_opt(file)? else {
        return Ok(None);
    };
    let doc = text
        .parse::<DocumentMut>()
        .with_context(|| format!("parsing {}", file.display()))?;
    Ok(Some(doc))
}

fn value_item(v: &Value) -> Result<Item> {
    let doc: DocumentMut = format!("v = {v}").parse().context("encoding the value")?;
    doc.get("v").cloned().context("encoding the value")
}

fn store(file: &Path, out: &str, validate: Validator<'_>, path: &str) -> Result<()> {
    validate(out).map_err(|Invalid(mut d)| {
        for x in &mut d {
            if x.key.is_empty() {
                x.key = path.to_string();
            }
        }
        Invalid(d)
    })?;
    rot_sys::fsutil::atomic_write(file, out.as_bytes(), 0o644)
}

pub fn set_key(
    file: &Path,
    path: &str,
    value: Value,
    version: i64,
    validate: Validator<'_>,
) -> Result<()> {
    let mut doc = load_document(file)?.unwrap_or_default();
    let (parents, last) = dotted(path)?;
    let mut t: &mut dyn TableLike = doc.as_table_mut();
    for k in &parents {
        let mut fresh = toml_edit::Table::new();
        fresh.set_implicit(true);
        t = t
            .entry(k)
            .or_insert(Item::Table(fresh))
            .as_table_like_mut()
            .with_context(|| format!("{k} is not a table"))?;
    }
    let item = value_item(&value)?;
    match t.get_mut(last) {
        Some(old) => *old = item,
        None => {
            t.insert(last, item);
        }
    }
    if !doc.contains_key("schema") {
        doc.insert("schema", Item::Value(version.into()));
    }
    store(file, &doc.to_string(), validate, path)
}

pub fn unset_key(file: &Path, path: &str, validate: Validator<'_>) -> Result<bool> {
    let Some(mut doc) = load_document(file)? else {
        return Ok(false);
    };
    let (parents, last) = dotted(path)?;
    let mut t: &mut dyn TableLike = doc.as_table_mut();
    for k in &parents {
        match t.get_mut(k).and_then(Item::as_table_like_mut) {
            Some(n) => t = n,
            None => return Ok(false),
        }
    }
    if t.remove(last).is_none() {
        return Ok(false);
    }
    store(file, &doc.to_string(), validate, path)?;
    Ok(true)
}

pub fn get_key(cfg: &Config, path: &str) -> Result<Option<Value>> {
    let v = Value::try_from(cfg)?;
    let mut cur = &v;
    for k in path.split('.') {
        match cur.get(k) {
            Some(n) => cur = n,
            None => return Ok(None),
        }
    }
    Ok(Some(cur.clone()))
}

pub fn parse_value(s: &str) -> Value {
    #[derive(Deserialize)]
    struct W {
        v: Value,
    }
    toml::from_str::<W>(&format!("v = {s}"))
        .map(|w| w.v)
        .unwrap_or_else(|_| Value::String(s.to_string()))
}
