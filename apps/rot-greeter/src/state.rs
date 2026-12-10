use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub user: String,
    pub session: String,
}

fn path() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/greeter.toml"))
}

pub fn load() -> Remembered {
    path()
        .ok()
        .and_then(|p| rot_sys::fsutil::read_opt(&p).ok().flatten())
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(state: &Remembered) -> Result<()> {
    rot_sys::fsutil::atomic_write(&path()?, toml::to_string(state)?.as_bytes(), 0o600)
}
