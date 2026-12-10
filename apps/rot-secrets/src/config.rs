use rot_core::config::Migrations;
use rot_ui::KeyMap;
use rot_vault::generate::PresetRow;
use serde::Deserialize;
use toml::{Table, Value};

pub const SCHEMA: &str = include_str!("../data/secrets.schema.toml");

pub const MIGRATIONS: Migrations<'static> = &[migrate_generator];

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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub secrets: Secrets,
    pub vault: Vault,
    pub generator: Generator,
    pub ssh: Ssh,
    pub gpg: Gpg,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Secrets {
    pub page: String,
    pub confirm_delete: bool,
    pub clear_seconds: u32,
    pub reveal_seconds: u32,
    pub lock_on_quit: bool,
    pub auto_lock_minutes: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Vault {
    pub path: String,
    pub key_file: String,
    pub backup: String,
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
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Gpg {
    pub algorithm: String,
    pub expires: String,
}
