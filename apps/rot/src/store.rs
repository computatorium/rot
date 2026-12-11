use std::sync::OnceLock;

use anyhow::Result;
use rot_core::schema::Schema;
use rot_desktop::store::{self, Env, Saved, Scope, Target};

pub fn catalog() -> &'static [Schema] {
    static ALL: OnceLock<Vec<Schema>> = OnceLock::new();
    ALL.get_or_init(|| store::catalog(&[rot_wm::config::SCHEMA]))
}

pub fn env() -> Result<Env> {
    Env::system(catalog(), |layers| {
        rot_wm::validate_layers(layers).map(|_| ())
    })
}

fn settled(saved: Result<Saved, String>) -> Result<bool> {
    let saved = saved.map_err(|e| anyhow::Error::new(rot_core::cli::Diagnosed(e)))?;
    saved.applied.map_err(anyhow::Error::msg)?;
    Ok(saved.changed)
}

pub fn write(
    env: &Env,
    scope: Scope,
    target: Target,
    key: &str,
    value: &toml::Value,
) -> Result<bool> {
    settled(store::write_in(env, scope, target, key, value))
}

pub fn reset(env: &Env, scope: Scope, target: Target, key: &str) -> Result<bool> {
    settled(store::reset_in(env, scope, &[(target, key.to_string())]))
}
