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
    pub updates: Updates,
    pub snapshots: Snapshots,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct DesktopConfig {
    /// Session started by the login manager; a catalog desktop id.
    pub session: Option<String>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        DesktopConfig { session: None }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Updates {
    /// Discover available updates in the background (systemd timer running
    /// `checkupdates`, which never touches the system sync database).
    pub check: bool,
    /// Optional scheduled full upgrade as a systemd OnCalendar expression.
    /// Absent: upgrades only happen when the user runs `rot update`.
    pub schedule: Option<String>,
}

impl Default for Updates {
    fn default() -> Self {
        Updates {
            check: true,
            schedule: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Snapshots {
    /// Take a snapshot before each upgrade (Btrfs root only).
    pub before_upgrade: bool,
    /// Pre-upgrade snapshots kept.
    pub keep: u32,
}

impl Default for Snapshots {
    fn default() -> Self {
        Snapshots {
            before_upgrade: true,
            keep: 10,
        }
    }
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
        MIGRATIONS[usize::try_from(v).map_err(|_| Diagnostic {
            file: None,
            key: "schema".into(),
            message: "must not be negative".into(),
        })?](table);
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
    let mut diags = Vec::new();
    if let Some(check) = appearance {
        for (k, m) in check(&cfg.appearance) {
            diags.push(Diagnostic {
                file: None,
                key: format!("appearance.{k}"),
                message: m,
            });
        }
    }
    if let Some(s) = &cfg.updates.schedule
        && (s.trim().is_empty() || s.contains(['\n', '\0']))
    {
        diags.push(Diagnostic {
            file: None,
            key: "updates.schedule".into(),
            message: "must be a systemd OnCalendar expression".into(),
        });
    }
    if diags.is_empty() {
        Ok(cfg)
    } else {
        Err(Invalid(diags))
    }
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

/// Read-modify-write of one key in a TOML file, validated before the atomic
/// replace. `path` is dotted (`updates.check`); `value` is TOML syntax
/// (`true`, `"dark"`, `10`); bare words are taken as strings.
pub fn set_key(
    file: &Path,
    path: &str,
    value: &str,
    appearance: Option<SectionCheck<'_>>,
) -> Result<()> {
    let text = rot_sys::fsutil::read_opt(file)?.unwrap_or_default();
    let mut table: Table =
        toml::from_str(&text).with_context(|| format!("parsing {}", file.display()))?;
    let parsed = parse_value(value);
    let keys: Vec<&str> = path.split('.').collect();
    if keys.iter().any(|k| k.is_empty()) {
        anyhow::bail!("invalid key {path:?}");
    }
    let mut t = &mut table;
    for k in &keys[..keys.len() - 1] {
        let e = t
            .entry((*k).to_string())
            .or_insert_with(|| Value::Table(Table::new()));
        t = e
            .as_table_mut()
            .with_context(|| format!("{k} is not a table"))?;
    }
    t.insert(keys[keys.len() - 1].to_string(), parsed);
    if !table.contains_key("schema") {
        table.insert("schema".into(), Value::Integer(SCHEMA));
    }
    let out = toml::to_string(&table)?;
    from_layers(&[(Some(file), &out)], appearance)?;
    rot_sys::fsutil::atomic_write(file, out.as_bytes(), 0o644)
}

/// Remove a key from a TOML file (reset to default). Returns whether it existed.
pub fn unset_key(file: &Path, path: &str) -> Result<bool> {
    let Some(text) = rot_sys::fsutil::read_opt(file)? else {
        return Ok(false);
    };
    let mut table: Table = toml::from_str(&text)?;
    let keys: Vec<&str> = path.split('.').collect();
    let mut t = &mut table;
    for k in &keys[..keys.len() - 1] {
        match t.get_mut(*k).and_then(Value::as_table_mut) {
            Some(n) => t = n,
            None => return Ok(false),
        }
    }
    let removed = t.remove(keys[keys.len() - 1]).is_some();
    if removed {
        rot_sys::fsutil::atomic_write(file, toml::to_string(&table)?.as_bytes(), 0o644)?;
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
        assert!(c.updates.check);
        assert_eq!(c.snapshots.keep, 10);
    }

    #[test]
    fn user_overrides_machine_per_key() {
        let c = load(&[
            "[snapshots]\nkeep = 3\nbefore_upgrade = false\n[appearance]\nmode = \"light\"\npalette = \"rot\"",
            "[snapshots]\nkeep = 5\n[appearance]\nmode = \"dark\"",
        ])
        .unwrap();
        assert_eq!(c.snapshots.keep, 5);
        assert!(!c.snapshots.before_upgrade);
        assert_eq!(c.appearance["mode"].as_str(), Some("dark"));
        assert_eq!(c.appearance["palette"].as_str(), Some("rot"));
    }

    #[test]
    fn unknown_keys_and_newer_schema_rejected() {
        assert!(load(&["[updates]\nchekc = true"]).is_err());
        assert!(load(&["bogus = 1"]).is_err());
        let e = load(&["schema = 99"]).unwrap_err();
        assert!(e.to_string().contains("newer Rot"));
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
    fn live_keeps_last_good() {
        let mut live = Live::new(load(&[""]).unwrap());
        assert!(live.reload(load(&["[snapshots]\nkeep = 2"])).unwrap());
        assert!(live.reload(load(&["[snapshots]\nkeep = \"x\""])).is_err());
        assert_eq!(live.get().snapshots.keep, 2);
    }

    #[test]
    fn set_get_unset_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rot-core-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("rot.toml");
        set_key(&f, "snapshots.keep", "4", None).unwrap();
        set_key(&f, "appearance.mode", "light", None).unwrap();
        assert!(set_key(&f, "snapshots.keep", "\"four\"", None).is_err());
        let text = std::fs::read_to_string(&f).unwrap();
        let c = from_layers(&[(None, &text)], None).unwrap();
        assert_eq!(c.snapshots.keep, 4);
        assert_eq!(
            get_key(&c, "appearance.mode").unwrap(),
            Some(Value::String("light".into()))
        );
        assert!(unset_key(&f, "snapshots.keep").unwrap());
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(
            from_layers(&[(None, &text)], None).unwrap().snapshots.keep,
            10
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
