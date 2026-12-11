use toml::{Table, Value};

use crate::config;

pub const COMPONENT: &str = "lock";
pub const KEY: &str = "lock.fingerprint";
const SCHEMA: i64 = 1;

pub fn lock_enabled() -> bool {
    rot_sys::fsutil::read_opt(&config::machine_file(COMPONENT))
        .ok()
        .flatten()
        .and_then(|t| toml::from_str::<Table>(&t).ok())
        .and_then(|t| config::lookup(&t, KEY).and_then(Value::as_bool))
        .unwrap_or(false)
}

pub fn set_lock(on: bool) -> Result<(), String> {
    let file = config::machine_file(COMPONENT);
    config::set_key(
        &file,
        KEY,
        Value::Boolean(on),
        SCHEMA,
        &config::parses_as_toml,
    )
    .map_err(|e| format!("{}: {e:#}", file.display()))
}
