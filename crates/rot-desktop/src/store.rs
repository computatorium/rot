use std::path::{Path, PathBuf};

use rot_core::config::{Diagnostic, Invalid};
use rot_core::schema::{Key, Schema, same};
use rot_search::{Field, Index};
use toml::{Table, Value};

pub type WmCheck = fn(&[(Option<&Path>, &str)]) -> Result<(), Vec<String>>;

pub fn catalog(extra: &[&str]) -> Vec<Schema> {
    let mut v: Vec<Schema> = rot_core::schema::shared()
        .iter()
        .filter(|s| !matches!(s.component(), "standard" | "platform"))
        .cloned()
        .collect();
    for src in extra {
        if let Ok(s) = Schema::parse(src)
            && v.iter().all(|x| x.component() != s.component())
        {
            v.push(s);
        }
    }
    v.sort_by(|a, b| a.title().cmp(b.title()));
    v
}

#[derive(Clone, Debug)]
pub struct Env {
    pub config_home: PathBuf,
    pub etc: PathBuf,
    pub updates_json: PathBuf,
    pub wm_sock: Option<PathBuf>,
    pub greetd_config: PathBuf,
    pub session_dirs: Vec<PathBuf>,
    pub catalog: &'static [Schema],
    pub wm_check: WmCheck,
}

impl Env {
    pub fn system(catalog: &'static [Schema], wm_check: WmCheck) -> anyhow::Result<Env> {
        Ok(Env {
            config_home: rot_sys::fsutil::xdg_config_home()?,
            etc: PathBuf::from("/etc/rot"),
            updates_json: PathBuf::from("/var/lib/rot/updates.json"),
            wm_sock: crate::wm::socket(),
            greetd_config: PathBuf::from(rot_core::greeter::CONFIG),
            session_dirs: rot_core::greeter::session_dirs(),
            catalog,
            wm_check,
        })
    }

    pub fn schema(&self, component: &str) -> Option<&'static Schema> {
        self.catalog.iter().find(|s| s.component() == component)
    }

    pub fn targets(&self) -> Vec<Target> {
        let mut v = vec![Target::ROT, Target::WM];
        for s in self.catalog {
            let t = Target::of(s);
            if !v.contains(&t) {
                v.push(t);
            }
        }
        v
    }

    pub fn target(&self, component: &str) -> Option<Target> {
        self.schema(component).map(Target::of)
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
        let defaults = env
            .schema(target.component())
            .map(Schema::defaults)
            .unwrap_or_default();
        Ok(Layers {
            defaults,
            machine: read_table(&target.machine_path(env))?,
            user: read_table(&target.user_path(env))?,
        })
    }

    pub fn effective(&self, key: &str) -> Option<Value> {
        rot_core::config::lookup(&self.user, key)
            .or_else(|| self.base_ref(key))
            .cloned()
    }

    fn base_ref(&self, key: &str) -> Option<&Value> {
        rot_core::config::lookup(&self.machine, key)
            .or_else(|| rot_core::config::lookup(&self.defaults, key))
    }

    pub fn base(&self, key: &str) -> Option<Value> {
        self.base_ref(key).cloned()
    }

    pub fn user(&self, key: &str) -> Option<Value> {
        rot_core::config::lookup(&self.user, key).cloned()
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

pub type Loaded = Vec<(Target, Result<Layers, String>)>;

pub fn load_all(env: &Env) -> Loaded {
    env.targets()
        .into_iter()
        .map(|t| (t, Layers::load(env, t)))
        .collect()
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

type Check<'a> = Box<dyn Fn(&str) -> Result<(), Invalid> + 'a>;

fn validator(env: &Env, target: Target) -> Check<'_> {
    match target {
        Target::ROT => Box::new(rot_core::config::rot_toml_validator(Some(
            &rot_core::appearance::appearance_check,
        ))),
        Target::WM => {
            let machine_path = target.machine_path(env);
            let check = env.wm_check;
            Box::new(move |text| {
                let machine = rot_sys::fsutil::read_opt(&machine_path)
                    .map(Option::unwrap_or_default)
                    .map_err(|e| invalid(format!("{}: {e:#}", machine_path.display())))?;
                check(&[(None, &machine), (None, text)])
                    .map_err(|errs| Invalid(errs.into_iter().map(diagnostic).collect()))
            })
        }
        other => match env.schema(other.component()) {
            Some(s) => Box::new(rot_core::config::schema_validator(s, &[])),
            None => Box::new(rot_core::config::parses_as_toml),
        },
    }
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

fn affects_theme(target: Target, key: &str) -> bool {
    target == Target::ROT && (key == "appearance" || key.starts_with("appearance."))
}

fn settle(changed: bool, theme: bool) -> Saved {
    Saved {
        changed,
        applied: if changed && theme {
            crate::appearance::apply_user()
                .map(|_| ())
                .map_err(|e| format!("theme not applied: {e:#}"))
        } else {
            Ok(())
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    Machine,
}

impl Scope {
    pub fn path(self, env: &Env, target: Target) -> PathBuf {
        match self {
            Scope::User => target.user_path(env),
            Scope::Machine => target.machine_path(env),
        }
    }
}

pub fn write(env: &Env, target: Target, key: &str, value: &Value) -> Result<Saved, String> {
    write_in(env, Scope::User, target, key, value)
}

pub fn write_in(
    env: &Env,
    scope: Scope,
    target: Target,
    key: &str,
    value: &Value,
) -> Result<Saved, String> {
    let _files = FILES.lock();
    let layers = Layers::load(env, target)?;
    let file = scope.path(env, target);
    let check = validator(env, target);
    let set = || {
        rot_core::config::set_key(&file, key, value.clone(), rot_core::config::SCHEMA, &check)
            .map(|()| true)
    };
    let changed = match scope {
        Scope::Machine => set(),
        Scope::User if layers.effective(key).is_some_and(|c| same(&c, value)) => Ok(false),
        Scope::User if layers.base(key).is_some_and(|b| same(&b, value)) => {
            rot_core::config::unset_key(&file, key, &check)
        }
        Scope::User => set(),
    }
    .map_err(|e| format!("{e:#}"))?;
    Ok(settle(
        changed,
        scope == Scope::User && affects_theme(target, key),
    ))
}

pub fn reset(env: &Env, keys: &[(Target, String)]) -> Result<Saved, String> {
    reset_in(env, Scope::User, keys)
}

pub fn reset_in(env: &Env, scope: Scope, keys: &[(Target, String)]) -> Result<Saved, String> {
    let _files = FILES.lock();
    let mut changed = false;
    let mut theme = false;
    for (target, key) in keys {
        let removed =
            rot_core::config::unset_key(&scope.path(env, *target), key, &validator(env, *target))
                .map_err(|e| format!("{e:#}"))?;
        changed |= removed;
        theme |= removed && affects_theme(*target, key);
    }
    Ok(settle(changed, scope == Scope::User && theme))
}

pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(['.', '_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

pub fn group_title<'a>(schema: &'a Schema, key: &Key) -> &'a str {
    schema
        .groups()
        .iter()
        .find(|g| g.id == key.group)
        .map(|g| g.title.as_str())
        .unwrap_or_default()
}

pub fn key_keywords(schema: &Schema, key: &Key) -> Vec<String> {
    words(&key.path)
        .chain(words(group_title(schema, key)))
        .chain(words(schema.title()))
        .chain(key.keywords.iter().cloned())
        .collect()
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct KeyHit {
    pub component: String,
    pub key: String,
    pub label: String,
    pub group: String,
    pub help: String,
}

pub fn find_keys(catalog: &[Schema], query: &str) -> Vec<KeyHit> {
    let mut index = Index::new();
    let mut hits: Vec<KeyHit> = Vec::new();
    for schema in catalog {
        for key in schema.keys() {
            let group = group_title(schema, key);
            index.add(
                hits.len() as u32,
                [
                    (Field::Title, key.label.as_str()),
                    (
                        Field::Keywords,
                        key_keywords(schema, key).join(" ").as_str(),
                    ),
                    (Field::Description, key.help.as_str()),
                    (Field::Crumb, format!("{} {group}", schema.title()).as_str()),
                ],
            );
            hits.push(KeyHit {
                component: schema.component().to_string(),
                key: key.path.clone(),
                label: key.label.clone(),
                group: group.to_string(),
                help: key.help.clone(),
            });
        }
    }
    index
        .search(query)
        .into_iter()
        .filter_map(|h| hits.get(h.id as usize).cloned())
        .collect()
}
