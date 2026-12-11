use rot_core::config::Migrations;
use rot_ui::KeyMap;
use rot_vault::generate::PresetRow;
use serde::Deserialize;
use toml::{Table, Value};

pub const SCHEMA: &str = include_str!("../data/secrets.schema.toml");

pub const MIGRATIONS: Migrations<'static> =
    &[migrate_generator, migrate_vault_layout, migrate_gpg_expiry];

const OLD_GENERATOR_KEYS: [&str; 10] = [
    "length",
    "lower",
    "upper",
    "digits",
    "symbols",
    "exclude_ambiguous",
    "passphrase",
    "words",
    "separator",
    "wordlist",
];

fn migrate_generator(t: &mut Table) {
    let Some(Value::Table(g)) = t.get_mut("generator") else {
        return;
    };
    let mut old = Table::new();
    for key in OLD_GENERATOR_KEYS {
        if let Some(v) = g.remove(key) {
            old.insert(key.to_string(), v);
        }
    }
    if old.is_empty() || g.contains_key("presets") {
        return;
    }
    let mut row = Table::new();
    row.insert("name".into(), Value::String("Custom".into()));
    row.insert("default".into(), Value::Boolean(true));
    row.insert("symbol_set".into(), Value::String("ascii".into()));
    let passphrase = old.get("passphrase").and_then(Value::as_bool) == Some(true);
    let mode = if passphrase {
        "passphrase"
    } else {
        "characters"
    };
    row.insert("mode".into(), Value::String(mode.into()));
    for (from, to) in [
        ("length", "length"),
        ("lower", "use_lower"),
        ("upper", "use_upper"),
        ("digits", "use_digits"),
        ("symbols", "use_symbols"),
        ("exclude_ambiguous", "exclude_lookalike"),
        ("words", "words"),
        ("separator", "separator"),
        ("wordlist", "word_list"),
    ] {
        if let Some(v) = old.remove(from) {
            row.insert(to.into(), v);
        }
    }
    let mut presets: Vec<Value> = rot_core::schema::Schema::parse(SCHEMA)
        .ok()
        .and_then(|s| s.key("generator.presets").and_then(|k| k.default.clone()))
        .and_then(|v| match v {
            Value::Array(a) => Some(a),
            _ => None,
        })
        .unwrap_or_default();
    for p in &mut presets {
        if let Value::Table(p) = p {
            p.insert("default".into(), Value::Boolean(false));
        }
    }
    presets.push(Value::Table(row));
    g.insert("presets".into(), Value::Array(presets));
}

fn migrate_vault_layout(t: &mut Table) {
    let mut moved: Vec<(&str, &str, Value)> = Vec::new();
    if let Some(Value::Table(s)) = t.get_mut("secrets") {
        for (from, group, to) in [
            ("auto_lock_minutes", "lock", "idle_minutes"),
            ("lock_on_quit", "lock", "on_quit"),
        ] {
            if let Some(v) = s.remove(from) {
                moved.push((group, to, v));
            }
        }
        if let Some(Value::String(page)) = s.remove("page") {
            let page = if page == "passwords" { "vault" } else { "keys" };
            moved.push(("view", "start_page", Value::String(page.into())));
        }
    }
    for (group, key, value) in moved {
        if let Value::Table(g) = t.entry(group).or_insert_with(|| Value::Table(Table::new())) {
            g.insert(key.into(), value);
        }
    }
}

fn migrate_gpg_expiry(t: &mut Table) {
    let Some(Value::Table(g)) = t.get_mut("gpg") else {
        return;
    };
    let Some(Value::String(old)) = g.remove("expires") else {
        return;
    };
    let old = old.trim().to_ascii_lowercase();
    let months = if old == "never" || old == "0" {
        Some(0)
    } else {
        let split = old.find(|c: char| !c.is_ascii_digit()).unwrap_or(old.len());
        let (n, unit) = old.split_at(split);
        n.parse::<i64>().ok().map(|n| match unit {
            "y" => n * 12,
            "m" => n,
            "w" => (n + 3) / 4,
            _ => (n + 29) / 30,
        })
    };
    if let Some(m) = months {
        g.insert("expires_months".into(), Value::Integer(m.clamp(0, 600)));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub secrets: Secrets,
    pub vault: Vault,
    pub lock: Lock,
    pub view: View,
    pub health: Health,
    pub generator: Generator,
    pub autotype: Autotype,
    pub ssh: Ssh,
    pub gpg: Gpg,
    pub service: Service,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Service {
    pub enabled: bool,
    pub folder: String,
    pub unlock_on_search: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Secrets {
    pub confirm_delete: bool,
    pub clear_seconds: u32,
    pub reveal_seconds: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Lock {
    pub idle_minutes: u32,
    pub on_screen_lock: bool,
    pub on_suspend: bool,
    pub on_quit: bool,
    pub clear_clipboard: bool,
    pub quick_unlock: String,
    pub quick_hours: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct View {
    pub start_page: String,
    pub sidebar: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Health {
    pub weak_below: String,
    pub max_age_days: u32,
    pub expiring_days: u32,
    pub pwned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Vault {
    pub path: String,
    pub key_file: String,
    pub backup: String,
    pub remember_key_file: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Generator {
    pub presets: Vec<PresetRow>,
    pub history: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Ssh {
    pub kind: String,
    pub rsa_bits: u32,
    pub agent_seconds: u32,
    pub agent_on_generate: bool,
    pub agent_from_vault: bool,
    pub approve: String,
    pub remember_minutes: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Autotype {
    pub delay_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Gpg {
    pub algorithm: String,
    pub expires_months: u32,
}
