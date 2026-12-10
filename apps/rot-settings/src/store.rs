use std::path::{Path, PathBuf};

use rot_core::config::{Diagnostic, Invalid};
use rot_core::schema::Schema;
use toml::{Table, Value};

use crate::sys;

#[derive(Clone, Debug)]
pub struct Env {
    pub config_home: PathBuf,
    pub etc: PathBuf,
    pub data_dir: PathBuf,
    pub updates_json: PathBuf,
    pub wm_sock: Option<PathBuf>,

    pub greetd_config: PathBuf,

    pub session_dirs: Vec<PathBuf>,
}

impl Env {
    pub fn system() -> anyhow::Result<Env> {
        Ok(Env {
            config_home: rot_sys::fsutil::xdg_config_home()?,
            etc: PathBuf::from("/etc/rot"),
            data_dir: std::env::var_os("ROT_DATA_DIR")
                .map_or_else(|| PathBuf::from("/usr/share/rot"), PathBuf::from),
            updates_json: PathBuf::from("/var/lib/rot/updates.json"),
            wm_sock: rot_desktop::wm::socket(),
            greetd_config: PathBuf::from(rot_core::greeter::CONFIG),
            session_dirs: rot_core::greeter::session_dirs(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target(&'static str);

impl Target {
    pub const ROT: Target = Target("rot");
    pub const WM: Target = Target("wm");

    pub fn of(schema: &'static Schema) -> Target {
        Target(schema.component())
    }

    pub fn component(self) -> &'static str {
        self.0
    }

    pub fn user_path(self, env: &Env) -> PathBuf {
        env.config_home.join("rot").join(format!("{}.toml", self.0))
    }

    pub fn machine_path(self, env: &Env) -> PathBuf {
        env.etc.join(format!("{}.toml", self.0))
    }
}

pub fn targets() -> Vec<Target> {
    let mut v = vec![Target::ROT, Target::WM];
    for s in crate::schemas::all() {
        let t = Target::of(s);
        if !v.contains(&t) {
            v.push(t);
        }
    }
    v
}

fn lookup<'a>(t: &'a Table, key: &str) -> Option<&'a Value> {
    let mut parts = key.split('.');
    let mut cur = t.get(parts.next()?)?;
    for p in parts {
        cur = cur.as_table()?.get(p)?;
    }
    Some(cur)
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

fn read_table(path: &Path) -> Result<Table, String> {
    let text = rot_sys::fsutil::read_opt(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?
        .unwrap_or_default();
    toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.message()))
}

#[derive(Clone, Debug, Default)]
pub struct Layers {
    defaults: Table,
    machine: Table,
    user: Table,
}

impl Layers {
    pub fn load(env: &Env, target: Target) -> Result<Layers, String> {
        let defaults = match crate::schemas::find(target.component()) {
            Some(s) => s.defaults(),
            None => Table::new(),
        };
        Ok(Layers {
            defaults,
            machine: read_table(&target.machine_path(env))?,
            user: read_table(&target.user_path(env))?,
        })
    }

    pub fn effective(&self, key: &str) -> Option<Value> {
        lookup(&self.user, key)
            .or_else(|| self.base_ref(key))
            .cloned()
    }

    fn base_ref(&self, key: &str) -> Option<&Value> {
        lookup(&self.machine, key).or_else(|| lookup(&self.defaults, key))
    }

    pub fn base(&self, key: &str) -> Option<Value> {
        self.base_ref(key).cloned()
    }

    pub fn user(&self, key: &str) -> Option<Value> {
        lookup(&self.user, key).cloned()
    }

    pub fn differs(&self, key: &str) -> bool {
        match (self.user(key), self.base(key)) {
            (Some(u), Some(b)) => !same(&u, &b),
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub fn merged(&self) -> Table {
        let mut t = self.defaults.clone();
        rot_core::config::merge(&mut t, self.machine.clone());
        rot_core::config::merge(&mut t, self.user.clone());
        t
    }
}

type Check = Box<dyn Fn(&str) -> Result<(), Invalid>>;

fn validator(env: &Env, target: Target) -> Check {
    match target {
        Target::ROT => Box::new(rot_core::config::rot_toml_validator(Some(
            &rot_core::appearance::appearance_check,
        ))),
        Target::WM => {
            let machine_path = target.machine_path(env);
            Box::new(move |text| {
                let machine = rot_sys::fsutil::read_opt(&machine_path)
                    .map(Option::unwrap_or_default)
                    .map_err(|e| invalid(format!("{}: {e:#}", machine_path.display())))?;
                rot_wm::validate_layers(&[(None, &machine), (None, text)])
                    .map(|_| ())
                    .map_err(|errs| Invalid(errs.into_iter().map(diagnostic).collect()))
            })
        }
        other => match crate::schemas::find(other.component()) {
            Some(s) => Box::new(rot_core::config::schema_validator(s, &[])),
            None => Box::new(rot_core::config::parses_as_toml),
        },
    }
}

fn diagnostic(message: String) -> Diagnostic {
    Diagnostic {
        file: None,
        key: String::new(),
        message,
    }
}

fn invalid(message: String) -> Invalid {
    Invalid(vec![diagnostic(message)])
}

static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug)]
pub struct Saved {
    pub changed: bool,
    pub applied: Result<(), String>,
}

impl Saved {
    pub fn unchanged() -> Saved {
        Saved {
            changed: false,
            applied: Ok(()),
        }
    }

    pub fn into_result(self) -> Result<(), String> {
        self.applied
    }
}

fn apply(env: &Env, target: Target) -> Result<(), String> {
    match target {
        Target::ROT => sys::theme_apply(),
        Target::WM => match &env.wm_sock {
            Some(s) => sys::wm_reload(s),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

fn settle(env: &Env, target: Target, changed: bool) -> Saved {
    Saved {
        changed,
        applied: if changed { apply(env, target) } else { Ok(()) },
    }
}

pub type Loaded = Vec<(Target, Result<Layers, String>)>;

pub fn load_all(env: &Env) -> Loaded {
    targets()
        .into_iter()
        .map(|t| (t, Layers::load(env, t)))
        .collect()
}

pub fn write(env: &Env, target: Target, key: &str, value: &Value) -> Result<Saved, String> {
    let _files = FILES.lock();
    let changed = write_file(env, target, key, value)?;
    Ok(settle(env, target, changed))
}

fn write_file(env: &Env, target: Target, key: &str, value: &Value) -> Result<bool, String> {
    let layers = Layers::load(env, target)?;
    if layers.effective(key).is_some_and(|c| same(&c, value)) {
        return Ok(false);
    }
    let file = target.user_path(env);
    let check = validator(env, target);

    if layers.base(key).is_some_and(|b| same(&b, value)) {
        return rot_core::config::unset_key(&file, key, &check).map_err(|e| format!("{e:#}"));
    }
    rot_core::config::set_key(&file, key, value.clone(), rot_core::config::SCHEMA, &check)
        .map_err(|e| format!("{e:#}"))?;
    Ok(true)
}

pub fn reset(env: &Env, target: Target, key: &str) -> Result<Saved, String> {
    let _files = FILES.lock();
    let changed = rot_core::config::unset_key(&target.user_path(env), key, &validator(env, target))
        .map_err(|e| format!("{e:#}"))?;
    Ok(settle(env, target, changed))
}
