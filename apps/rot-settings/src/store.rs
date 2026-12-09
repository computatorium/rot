//! The configuration files Settings reads and writes: `rot.toml`
//! (`[appearance]`) and `wm.toml`, each as defaults < machine < user layers.
//!
//! Reads give the effective value, the value without the user layer (what
//! "Reset" returns to) and the user's own entry. Writes touch only the user
//! file, only when the value changes, and validate before replacing it.

use std::path::{Path, PathBuf};

use rot_core::config::{Diagnostic, Invalid};
use toml::{Table, Value};

/// `rot-wm`'s documented defaults, the lowest `wm.toml` layer.
pub const WM_DEFAULTS: &str = include_str!("../../rot-wm/data/wm.toml");

/// Where everything lives; tests point it at a temporary directory.
#[derive(Clone, Debug)]
pub struct Env {
    pub config_home: PathBuf,
    pub etc: PathBuf,
    pub data_dir: PathBuf,
    pub updates_json: PathBuf,
    pub wm_sock: Option<PathBuf>,
    /// greetd's configuration (Login page).
    pub greetd_config: PathBuf,
    /// Where the display manager sessions are listed.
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
            greetd_config: PathBuf::from(crate::backends::login::CONFIG),
            session_dirs: crate::backends::login::SESSION_DIRS
                .iter()
                .map(PathBuf::from)
                .collect(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// `rot.toml`, keys start with `appearance.`.
    Rot,
    /// `wm.toml`, read by the compositor.
    Wm,
}

impl Target {
    pub fn file_name(self) -> &'static str {
        match self {
            Target::Rot => "rot.toml",
            Target::Wm => "wm.toml",
        }
    }
    pub fn user_path(self, env: &Env) -> PathBuf {
        env.config_home.join("rot").join(self.file_name())
    }
    pub fn machine_path(self, env: &Env) -> PathBuf {
        env.etc.join(self.file_name())
    }
}

/// `[appearance]` defaults as the toolkit resolves them when nothing is set.
fn appearance_defaults() -> Table {
    let t = rot_theme::Typography::default();
    let mut a = Table::new();
    a.insert("palette".into(), "rot".into());
    a.insert("mode".into(), "auto".into());
    a.insert("accent".into(), "palette".into());
    a.insert("font".into(), t.ui_family.into());
    a.insert("mono_font".into(), t.mono_family.into());
    a.insert("size".into(), Value::Float(f64::from(t.ui_size_px)));
    a.insert("density".into(), "normal".into());
    let m = rot_theme::Motion::default();
    a.insert("motion".into(), true.into());
    a.insert("motion_ms".into(), i64::from(m.duration_ms).into());
    a.insert("easing".into(), "ease-out".into());
    a.insert("sweep_ms".into(), i64::from(m.sweep_ms).into());
    let mut top = Table::new();
    top.insert("appearance".into(), Value::Table(a));
    top
}

fn lookup<'a>(t: &'a Table, key: &str) -> Option<&'a Value> {
    let mut parts = key.split('.');
    let mut cur = t.get(parts.next()?)?;
    for p in parts {
        cur = cur.as_table()?.get(p)?;
    }
    Some(cur)
}

/// Numbers compare by value whether written as integers or floats.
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

/// The three layers of one file.
#[derive(Clone, Debug, Default)]
pub struct Layers {
    defaults: Table,
    machine: Table,
    user: Table,
}

impl Layers {
    pub fn load(env: &Env, target: Target) -> Result<Layers, String> {
        let defaults = match target {
            Target::Rot => appearance_defaults(),
            Target::Wm => {
                toml::from_str(WM_DEFAULTS).map_err(|e| format!("wm.toml defaults: {e}"))?
            }
        };
        Ok(Layers {
            defaults,
            machine: read_table(&target.machine_path(env))?,
            user: read_table(&target.user_path(env))?,
        })
    }

    #[cfg(test)]
    pub fn from_texts(defaults: &str, machine: &str, user: &str) -> Layers {
        let p = |s: &str| toml::from_str(s).expect("test toml");
        Layers {
            defaults: p(defaults),
            machine: p(machine),
            user: p(user),
        }
    }

    /// The value in force: user, then machine, then defaults.
    pub fn effective(&self, key: &str) -> Option<Value> {
        lookup(&self.user, key)
            .or_else(|| self.base_ref(key))
            .cloned()
    }

    fn base_ref(&self, key: &str) -> Option<&Value> {
        lookup(&self.machine, key).or_else(|| lookup(&self.defaults, key))
    }

    /// The value without the user layer: what Reset returns to.
    pub fn base(&self, key: &str) -> Option<Value> {
        self.base_ref(key).cloned()
    }

    pub fn user(&self, key: &str) -> Option<Value> {
        lookup(&self.user, key).cloned()
    }

    /// True when the user file sets `key` to something other than the base.
    pub fn differs(&self, key: &str) -> bool {
        match (self.user(key), self.base(key)) {
            (Some(u), Some(b)) => !same(&u, &b),
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// Defaults < machine < user merged into one table.
    pub fn merged(&self) -> Table {
        let mut t = self.defaults.clone();
        rot_core::config::merge(&mut t, self.machine.clone());
        rot_core::config::merge(&mut t, self.user.clone());
        t
    }
}

/// The check a whole file must pass before it replaces the user's file:
/// rot.toml's schema with rot-theme's `[appearance]` check, or rot-wm's own
/// validation (semantics and xkb keymaps) of `wm.toml` over its defaults and
/// the machine layer.
type Check = Box<dyn Fn(&str) -> Result<(), Invalid>>;

fn validator(env: &Env, target: Target) -> Check {
    match target {
        Target::Rot => Box::new(rot_core::config::rot_toml_validator(Some(
            &rot_core::appearance::appearance_check,
        ))),
        Target::Wm => {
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

/// Held while a job reads or rewrites the config files, so that workers of
/// different settings never interleave their read-modify-write.
pub static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Both config files' layers, as they are now.
pub fn load_both(env: &Env) -> (Result<Layers, String>, Result<Layers, String>) {
    (
        Layers::load(env, Target::Rot),
        Layers::load(env, Target::Wm),
    )
}

/// Write `key = value` in the user's file. Returns false (and writes
/// nothing) when the effective value already equals `value`.
pub fn write(env: &Env, target: Target, key: &str, value: &Value) -> Result<bool, String> {
    let layers = Layers::load(env, target)?;
    if layers.effective(key).is_some_and(|c| same(&c, value)) {
        return Ok(false);
    }
    let file = target.user_path(env);
    let check = validator(env, target);
    // Going back to what the lower layers say removes the override.
    if layers.base(key).is_some_and(|b| same(&b, value)) {
        return rot_core::config::unset_key(&file, key, &check).map_err(|e| format!("{e:#}"));
    }
    rot_core::config::set_key(&file, key, &value.to_string(), &check)
        .map_err(|e| format!("{e:#}"))?;
    Ok(true)
}

/// Remove the user's entry for `key`.
pub fn reset(env: &Env, target: Target, key: &str) -> Result<bool, String> {
    rot_core::config::unset_key(&target.user_path(env), key, &validator(env, target))
        .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
pub mod testenv {
    use super::Env;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh directory standing in for `~/.config` and `/etc/rot`;
    /// removed on drop.
    pub struct Tmp(pub PathBuf);

    impl Tmp {
        pub fn new() -> Tmp {
            static N: AtomicU32 = AtomicU32::new(0);
            let d = std::env::temp_dir().join(format!(
                "rot-settings-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&d).expect("temp dir");
            Tmp(d)
        }
        pub fn env(&self) -> Env {
            Env {
                config_home: self.0.join("config"),
                etc: self.0.join("etc"),
                data_dir: self.0.join("data"),
                updates_json: self.0.join("updates.json"),
                wm_sock: None,
                greetd_config: self.0.join("greetd/config.toml"),
                session_dirs: vec![self.0.join("wayland-sessions"), self.0.join("xsessions")],
            }
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testenv::Tmp;
    use super::*;

    #[test]
    fn layers_resolve_user_over_machine_over_defaults() {
        let l = Layers::from_texts(
            "[a]\nx = 1\ny = 2\nz = 3\n",
            "[a]\ny = 20\nz = 30\n",
            "[a]\nz = 300\n",
        );
        assert_eq!(l.effective("a.x"), Some(Value::Integer(1)));
        assert_eq!(l.effective("a.y"), Some(Value::Integer(20)));
        assert_eq!(l.effective("a.z"), Some(Value::Integer(300)));
        assert_eq!(l.base("a.z"), Some(Value::Integer(30)));
        assert!(l.differs("a.z"));
        assert!(!l.differs("a.y"));
        assert_eq!(l.effective("a.nope"), None);
    }

    #[test]
    fn same_value_in_user_file_is_not_a_difference() {
        let l = Layers::from_texts("[a]\nx = 1\n", "", "[a]\nx = 1.0\n");
        assert!(!l.differs("a.x"));
    }

    #[test]
    fn appearance_roundtrip_and_no_unchanged_writes() {
        let tmp = Tmp::new();
        let env = tmp.env();
        // Equal to the default: nothing is written.
        let unchanged = write(&env, Target::Rot, "appearance.mode", &"auto".into());
        assert_eq!(unchanged, Ok(false));
        assert!(!Target::Rot.user_path(&env).exists());

        assert_eq!(
            write(&env, Target::Rot, "appearance.mode", &"light".into()),
            Ok(true)
        );
        assert_eq!(
            write(&env, Target::Rot, "appearance.size", &Value::Float(16.0)),
            Ok(true)
        );
        let l = Layers::load(&env, Target::Rot).unwrap();
        assert_eq!(l.effective("appearance.mode"), Some("light".into()));
        assert!(l.differs("appearance.mode"));
        // Same value again: no second write.
        assert_eq!(
            write(&env, Target::Rot, "appearance.mode", &"light".into()),
            Ok(false)
        );

        assert_eq!(reset(&env, Target::Rot, "appearance.mode"), Ok(true));
        let l = Layers::load(&env, Target::Rot).unwrap();
        assert_eq!(l.effective("appearance.mode"), Some("auto".into()));
        assert_eq!(l.effective("appearance.size"), Some(Value::Float(16.0)));
    }

    #[test]
    fn invalid_appearance_is_refused_and_leaves_the_file_alone() {
        let tmp = Tmp::new();
        let env = tmp.env();
        write(&env, Target::Rot, "appearance.mode", &"dark".into()).unwrap();
        let before = rot_sys::fsutil::read_capped(&Target::Rot.user_path(&env), 1 << 20).unwrap();
        let e = write(&env, Target::Rot, "appearance.density", &"huge".into()).unwrap_err();
        assert!(e.contains("density") || e.contains("huge"), "{e}");
        let after = rot_sys::fsutil::read_capped(&Target::Rot.user_path(&env), 1 << 20).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn wm_roundtrip_keeps_other_keys() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Wm.user_path(&env);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        rot_sys::fsutil::atomic_write(
            &f,
            "schema = 1\n[bindings]\n\"Super+d\" = \"none\"\n".as_bytes(),
            0o644,
        )
        .unwrap();
        assert_eq!(
            write(&env, Target::Wm, "general.gaps_inner", &Value::Integer(8)),
            Ok(true)
        );
        let l = Layers::load(&env, Target::Wm).unwrap();
        assert_eq!(l.effective("general.gaps_inner"), Some(Value::Integer(8)));
        assert_eq!(l.effective("general.gaps_outer"), Some(Value::Integer(4)));
        assert!(l.user("bindings").is_some());
        // Choosing the default again drops the override instead of pinning it.
        assert_eq!(
            write(&env, Target::Wm, "general.gaps_inner", &Value::Integer(4)),
            Ok(true)
        );
        let l = Layers::load(&env, Target::Wm).unwrap();
        assert_eq!(l.user("general.gaps_inner"), None);
        assert_eq!(l.effective("general.gaps_inner"), Some(Value::Integer(4)));
        assert_eq!(reset(&env, Target::Wm, "general.gaps_inner"), Ok(false));
    }

    #[test]
    fn wm_writes_are_validated_by_rot_wm_before_replacing_the_file() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Wm.user_path(&env);
        assert_eq!(
            write(&env, Target::Wm, "general.gaps_inner", &Value::Integer(8)),
            Ok(true)
        );
        let before = rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap();
        let e = write(
            &env,
            Target::Wm,
            "general.border_width",
            &Value::Integer(100),
        )
        .unwrap_err();
        assert!(e.contains("general.border_width"), "{e}");
        // The xkb check runs too: a layout that does not compile is refused.
        let e = write(
            &env,
            Target::Wm,
            "input.keyboard.layout",
            &Value::String("no-such-layout".into()),
        );
        assert!(e.is_err(), "{e:?}");
        assert_eq!(rot_sys::fsutil::read_capped(&f, 1 << 20).unwrap(), before);
    }

    #[test]
    fn broken_user_file_is_reported_with_its_path() {
        let tmp = Tmp::new();
        let env = tmp.env();
        let f = Target::Wm.user_path(&env);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        rot_sys::fsutil::atomic_write(&f, "this is not toml".as_bytes(), 0o644).unwrap();
        let e = Layers::load(&env, Target::Wm).unwrap_err();
        assert!(e.contains("wm.toml"), "{e}");
    }

    #[test]
    fn wm_defaults_parse_and_have_the_keys_settings_use() {
        let l = Layers::load(&Tmp::new().env(), Target::Wm).unwrap();
        for k in [
            "general.gaps_inner",
            "general.gaps_outer",
            "general.border_width",
            "general.layout",
            "general.smart_gaps",
            "input.keyboard.layout",
            "input.keyboard.variant",
            "input.keyboard.options",
            "input.keyboard.repeat_rate",
            "input.keyboard.repeat_delay",
        ] {
            assert!(l.effective(k).is_some(), "wm.toml has no {k}");
        }
    }
}
