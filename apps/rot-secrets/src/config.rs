use rot_ui::KeyMap;
use rot_vault::generate::PresetRow;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/secrets.schema.toml");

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
    pub quick_unlock: bool,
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
