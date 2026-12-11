use std::sync::OnceLock;

use anyhow::Result;
use rot_core::schema::{Applies, Schema};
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

fn settled(saved: Result<Saved, String>) -> Result<Saved> {
    let saved = saved.map_err(|e| anyhow::Error::new(rot_core::cli::Diagnosed(e)))?;
    saved.applied.clone().map_err(anyhow::Error::msg)?;
    Ok(saved)
}

pub fn write(
    env: &Env,
    scope: Scope,
    target: Target,
    key: &str,
    value: &toml::Value,
) -> Result<Saved> {
    settled(store::write_in(env, scope, target, key, value))
}

pub fn reset(env: &Env, scope: Scope, target: Target, key: &str) -> Result<Saved> {
    settled(store::reset_in(env, scope, &[(target, key.to_string())]))
}

pub fn report(env: &Env, scope: Scope, target: Target, key: &str, saved: &Saved) {
    let file = scope.path(env, target);
    let file = file.display();
    if !saved.changed {
        eprintln!("{key} already has that value in {file}; nothing was changed.");
    } else if saved.removed {
        eprintln!("{key} removed from {file}; the default applies.");
    } else {
        eprintln!("{key} set in {file}.");
    }
    if saved.changed {
        match saved.applies {
            Applies::Live => {}
            Applies::Restart => eprintln!("Restart the application for this to take effect."),
            Applies::Login => eprintln!("Log out and in again for this to take effect."),
            Applies::Boot => eprintln!("Restart the computer for this to take effect."),
        }
    }
}
