use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Json,
    Toml,
}

pub fn path(rel: &str) -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot").join(rel))
}

pub fn load<T: DeserializeOwned + Default>(rel: &str, encoding: Encoding) -> T {
    path(rel)
        .ok()
        .and_then(|p| rot_sys::fsutil::read_opt(&p).ok().flatten())
        .and_then(|t| match encoding {
            Encoding::Json => serde_json::from_str(&t).ok(),
            Encoding::Toml => toml::from_str(&t).ok(),
        })
        .unwrap_or_default()
}

pub fn save<T: Serialize>(rel: &str, encoding: Encoding, value: &T) -> Result<()> {
    let p = path(rel)?;
    let text = match encoding {
        Encoding::Json => serde_json::to_string(value)?,
        Encoding::Toml => toml::to_string(value)?,
    };
    rot_sys::fsutil::atomic_write(&p, text.as_bytes(), 0o600)
        .with_context(|| format!("saving {}", p.display()))
}

pub fn keep<T: Serialize>(rel: &str, encoding: Encoding, value: &T) {
    if let Err(e) = save(rel, encoding, value) {
        eprintln!("rot: {e:#}");
    }
}
