//! `rot.toml`: versioned, layered, validated configuration.
//!
//! Machine defaults live in `/etc/rot/rot.toml`, user settings in
//! `~/.config/rot/rot.toml`. Loading is parse → migrate → validate; the
//! user layer overrides the machine layer key by key. A failed reload keeps
//! the last known good value ([`Live`]). Unknown keys are errors.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

pub const SCHEMA: i64 = 1;
pub const MACHINE_PATH: &str = "/etc/rot/rot.toml";

/// The effective configuration.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub schema: i64,
    /// Appearance overrides; the schema is owned by `rot-theme`, which
    /// validates this table.
    pub appearance: Table,
    pub desktop: DesktopConfig,
    /// User data backups (`rot backup`).
    pub backup: crate::backup::BackupConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct DesktopConfig {
    /// Session started by the login manager; a catalog desktop id.
    pub session: Option<String>,
    /// Default-applications "Terminal" role: a desktop file id
    /// (`foot.desktop`) or a command (`foot`, `alacritty --class x`) that
    /// takes `-e program args…`. Unset: `foot`.
    pub terminal: Option<String>,
}

/// A located configuration problem.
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

/// Migrations from schema N to N+1, indexed by N. Each rewrites the raw
/// table so old files keep loading after a schema change.
type Migration = fn(&mut Table);
const MIGRATIONS: &[Migration] = &[
    // 0 → 1: files written before versioning had no `schema` key.
    |_| {},
];

/// Bring a raw layer to the current schema.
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

/// Deep-merge `over` into `base`: tables merge recursively, other values replace.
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

/// Validator for sections owned by other crates (e.g. appearance by
/// rot-theme). Returns diagnostics with keys relative to the section.
pub type SectionCheck<'a> = &'a dyn Fn(&Table) -> Vec<(String, String)>;

/// Parse, migrate, merge and validate layers (lowest priority first).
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

/// Schema metadata a component passes to [`load_component`].
pub struct Component<'a> {
    /// File stem: `wm` → `/etc/rot/wm.toml`, `~/.config/rot/wm.toml`.
    pub name: &'a str,
    /// Current schema version written into new files.
    pub schema: i64,
    /// Migrations from version N to N+1, indexed by N (index 0 upgrades
    /// files without a `schema` key).
    pub migrations: &'a [fn(&mut Table)],
}

/// Parse, migrate and merge layers (lowest priority first) into a
/// component's own schema type. Unknown keys are rejected by `T`'s
/// `deny_unknown_fields`; semantic checks belong to the caller, who keeps
/// the previous value on error (see [`Live`] for the pattern).
pub fn component_from_layers<T: serde::de::DeserializeOwned>(
    c: &Component<'_>,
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

/// Load a component's machine and user layers from disk.
pub fn load_component<T: serde::de::DeserializeOwned>(c: &Component<'_>) -> Result<T> {
    let machine = PathBuf::from(format!("/etc/rot/{}.toml", c.name));
    let user = rot_sys::fsutil::xdg_config_home()?.join(format!("rot/{}.toml", c.name));
    let read = |p: &Path| rot_sys::fsutil::read_opt(p).map(Option::unwrap_or_default);
    let (mt, ut) = (read(&machine)?, read(&user)?);
    component_from_layers(c, &[(Some(&machine), &mt), (Some(&user), &ut)])
        .map_err(anyhow::Error::from)
}

/// Default user configuration path (`$XDG_CONFIG_HOME/rot/rot.toml`).
pub fn user_path() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("rot/rot.toml"))
}

/// Load machine and user layers from disk. Missing files are empty layers.
pub fn load(appearance: Option<SectionCheck<'_>>) -> Result<Config> {
    let user = user_path()?;
    let machine = PathBuf::from(MACHINE_PATH);
    let read = |p: &Path| rot_sys::fsutil::read_opt(p).map(Option::unwrap_or_default);
    let mt = read(&machine)?;
    let ut = read(&user)?;
    from_layers(&[(Some(&machine), &mt), (Some(&user), &ut)], appearance)
        .map_err(anyhow::Error::from)
}

/// Holds the last known good configuration across reloads.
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

    /// Replace the configuration only if the candidate validates; on error
    /// the previous value stays active and the diagnostics are returned.
    pub fn reload(&mut self, candidate: Result<Config, Invalid>) -> Result<bool, Invalid> {
        let c = candidate?;
        let changed = c != self.current;
        self.current = c;
        Ok(changed)
    }
}

/// Validates the complete text of a configuration file before it replaces
/// the old one. Each component supplies its own (the schema lives with the
/// component); [`rot_toml_validator`] is the one for `rot.toml`.
pub type Validator<'a> = &'a dyn Fn(&str) -> Result<(), Invalid>;

/// The validator for `rot.toml`: the full schema plus the `[appearance]`
/// check owned by rot-theme.
pub fn rot_toml_validator<'a>(
    appearance: Option<SectionCheck<'a>>,
) -> impl Fn(&str) -> Result<(), Invalid> + 'a {
    move |text| from_layers(&[(None, text)], appearance).map(|_| ())
}

/// Split a dotted key into its parent tables and the final key.
fn dotted(path: &str) -> Result<(Vec<&str>, &str)> {
    let keys: Vec<&str> = path.split('.').collect();
    if keys.iter().any(|k| k.is_empty()) {
        anyhow::bail!("invalid key {path:?}");
    }
    let Some((last, parents)) = keys.split_last() else {
        anyhow::bail!("invalid key {path:?}");
    };
    Ok((parents.to_vec(), last))
}

/// Read-modify-write of one key in a TOML file, validated before the atomic
/// replace: `validate` sees the whole resulting text and a refusal leaves
/// the file untouched. `path` is dotted (`desktop.session`); `value` is TOML
/// syntax (`true`, `"dark"`, `10`); bare words are taken as strings.
pub fn set_key(file: &Path, path: &str, value: &str, validate: Validator<'_>) -> Result<()> {
    let text = rot_sys::fsutil::read_opt(file)?.unwrap_or_default();
    let mut table: Table =
        toml::from_str(&text).with_context(|| format!("parsing {}", file.display()))?;
    let parsed = parse_value(value);
    let (parents, last) = dotted(path)?;
    let mut t = &mut table;
    for k in &parents {
        let e = t
            .entry((*k).to_string())
            .or_insert_with(|| Value::Table(Table::new()));
        t = e
            .as_table_mut()
            .with_context(|| format!("{k} is not a table"))?;
    }
    t.insert(last.to_string(), parsed);
    if !table.contains_key("schema") {
        table.insert("schema".into(), Value::Integer(SCHEMA));
    }
    let out = toml::to_string(&table)?;
    // Name the key being set when the schema's message does not.
    validate(&out).map_err(|Invalid(mut d)| {
        for x in &mut d {
            if x.key.is_empty() {
                x.key = path.to_string();
            }
        }
        Invalid(d)
    })?;
    rot_sys::fsutil::atomic_write(file, out.as_bytes(), 0o644)
}

/// Remove a key from a TOML file (reset to default), validated like
/// [`set_key`]. Returns whether it existed.
pub fn unset_key(file: &Path, path: &str, validate: Validator<'_>) -> Result<bool> {
    let Some(text) = rot_sys::fsutil::read_opt(file)? else {
        return Ok(false);
    };
    let mut table: Table =
        toml::from_str(&text).with_context(|| format!("parsing {}", file.display()))?;
    let (parents, last) = dotted(path)?;
    let mut t = &mut table;
    for k in &parents {
        match t.get_mut(*k).and_then(Value::as_table_mut) {
            Some(n) => t = n,
            None => return Ok(false),
        }
    }
    let removed = t.remove(last).is_some();
    if removed {
        let out = toml::to_string(&table)?;
        validate(&out)?;
        rot_sys::fsutil::atomic_write(file, out.as_bytes(), 0o644)?;
    }
    Ok(removed)
}

/// Look up a dotted key in the effective configuration.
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

fn parse_value(s: &str) -> Value {
    #[derive(Deserialize)]
    struct W {
        v: Value,
    }
    toml::from_str::<W>(&format!("v = {s}"))
        .map(|w| w.v)
        .unwrap_or_else(|_| Value::String(s.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(layers: &[&str]) -> Result<Config, Invalid> {
        let l: Vec<(Option<&Path>, &str)> = layers.iter().map(|t| (None, *t)).collect();
        from_layers(&l, None)
    }

    #[test]
    fn empty_is_defaults() {
        let c = load(&[""]).unwrap();
        assert_eq!(c.schema, SCHEMA);
        assert_eq!(c.desktop.session, None);
    }

    #[test]
    fn user_overrides_machine_per_key() {
        let c = load(&[
            "[desktop]\nsession = \"sway\"\n[appearance]\nmode = \"light\"\npalette = \"rot\"",
            "[appearance]\nmode = \"dark\"",
        ])
        .unwrap();
        assert_eq!(c.desktop.session.as_deref(), Some("sway"));
        assert_eq!(c.appearance["mode"].as_str(), Some("dark"));
        assert_eq!(c.appearance["palette"].as_str(), Some("rot"));
    }

    #[test]
    fn unknown_keys_and_newer_schema_rejected() {
        assert!(load(&["[desktop]\nsesion = \"x\""]).is_err());
        assert!(load(&["bogus = 1"]).is_err());
        let e = load(&["schema = 99"]).unwrap_err();
        assert!(e.to_string().contains("newer Rot"));
    }

    #[test]
    fn terminal_role_is_a_non_empty_single_line() {
        let c = load(&["[desktop]\nterminal = \"foot.desktop\""]).unwrap();
        assert_eq!(c.desktop.terminal.as_deref(), Some("foot.desktop"));
        assert!(load(&["[desktop]\nterminal = \" \""]).is_err());
        assert!(load(&["[desktop]\nterminal = \"a\\nb\""]).is_err());
    }

    #[test]
    fn backup_section_is_validated() {
        let c = load(&["[backup]\nrepository = \"/mnt/b\"\nkeep_daily = 3"]).unwrap();
        assert_eq!(c.backup.repository.as_deref(), Some("/mnt/b"));
        assert_eq!(c.backup.keep_daily, 3);
        assert_eq!(c.backup.keep_weekly, 4);
        let e = load(&["[backup]\npaths = []"]).unwrap_err();
        assert_eq!(e.0[0].key, "backup.paths");
        assert!(load(&["[backup]\nrepo = \"x\""]).is_err());
    }

    #[test]
    fn section_check_reports_paths() {
        let check = |t: &Table| {
            if t.contains_key("bad") {
                vec![("bad".to_string(), "nope".to_string())]
            } else {
                vec![]
            }
        };
        let e = from_layers(&[(None, "[appearance]\nbad = 1")], Some(&check)).unwrap_err();
        assert_eq!(e.0[0].key, "appearance.bad");
    }

    #[test]
    fn component_layers_and_migrations() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(deny_unknown_fields)]
        struct Wm {
            gaps: u32,
            #[serde(default)]
            border: u32,
        }
        // v0 called it `gap`.
        let c = Component {
            name: "wm",
            schema: 1,
            migrations: &[|t| {
                if let Some(v) = t.remove("gap") {
                    t.insert("gaps".into(), v);
                }
            }],
        };
        let w: Wm = component_from_layers(
            &c,
            &[
                (None, "gap = 3\nborder = 1"),
                (None, "schema = 1\ngaps = 4"),
            ],
        )
        .unwrap();
        assert_eq!(w, Wm { gaps: 4, border: 1 });
        assert!(component_from_layers::<Wm>(&c, &[(None, "schema = 2\ngaps = 1")]).is_err());
        assert!(
            component_from_layers::<Wm>(&c, &[(None, "schema = 1\ngaps = 1\nbogus = 1")]).is_err()
        );
    }

    #[test]
    fn live_keeps_last_good() {
        let mut live = Live::new(load(&[""]).unwrap());
        assert!(
            live.reload(load(&["[desktop]\nsession = \"niri\""]))
                .unwrap()
        );
        assert!(live.reload(load(&["[desktop]\nsession = 3"])).is_err());
        assert_eq!(live.get().desktop.session.as_deref(), Some("niri"));
    }

    #[test]
    fn set_get_unset_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rot-core-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rot.toml");
        let v = rot_toml_validator(None);
        set_key(&f, "desktop.session", "niri", &v).unwrap();
        set_key(&f, "appearance.mode", "light", &v).unwrap();
        assert!(set_key(&f, "desktop.session", "4", &v).is_err());
        let text = rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap();
        let c = from_layers(&[(None, &text)], None).unwrap();
        assert_eq!(c.desktop.session.as_deref(), Some("niri"));
        assert_eq!(
            get_key(&c, "appearance.mode").unwrap(),
            Some(Value::String("light".into()))
        );
        assert!(unset_key(&f, "desktop.session", &v).unwrap());
        let text = rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap();
        let c = from_layers(&[(None, &text)], None).unwrap();
        assert_eq!(c.desktop.session, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn custom_validator_refuses_and_leaves_file_unchanged() {
        let dir = std::env::temp_dir().join(format!("rot-core-validator-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("wm.toml");
        // A component-style validator: gaps must be 0..=10.
        let v = |text: &str| {
            let t: Table = toml::from_str(text).unwrap();
            match t.get("gaps").and_then(Value::as_integer) {
                Some(n) if !(0..=10).contains(&n) => Err(Invalid(vec![Diagnostic {
                    file: None,
                    key: "gaps".into(),
                    message: "out of range".into(),
                }])),
                _ => Ok(()),
            }
        };
        set_key(&f, "gaps", "4", &v).unwrap();
        let before = rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap();
        assert!(before.contains("schema = 1"));
        let e = set_key(&f, "gaps", "40", &v).unwrap_err();
        assert!(e.to_string().contains("out of range"));
        assert_eq!(rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap(), before);
        // Unsetting is validated too.
        let never = |_: &str| {
            Err(Invalid(vec![Diagnostic {
                file: None,
                key: String::new(),
                message: "no".into(),
            }]))
        };
        assert!(unset_key(&f, "gaps", &never).is_err());
        assert_eq!(rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap(), before);
        assert!(unset_key(&f, "gaps", &v).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
