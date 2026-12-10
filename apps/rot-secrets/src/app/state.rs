use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const RECENT_MAX: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recent {
    pub path: String,
    pub key_file: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub recent: Vec<Recent>,
}

fn file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/secrets/state.toml"))
}

pub fn load() -> State {
    let Ok(f) = file() else {
        return State::default();
    };
    rot_sys::fsutil::read_opt(&f)
        .ok()
        .flatten()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

impl State {
    pub fn save(&self) -> Result<()> {
        let text = toml::to_string(self).context("writing the vault list")?;
        rot_sys::fsutil::atomic_write(&file()?, text.as_bytes(), 0o600)
    }

    pub fn find(&self, path: &str) -> Option<&Recent> {
        self.recent.iter().find(|r| r.path == path)
    }

    pub fn remember(&mut self, path: &str, key_file: &str) {
        self.recent.retain(|r| r.path != path);
        self.recent.insert(
            0,
            Recent {
                path: path.to_string(),
                key_file: key_file.to_string(),
            },
        );
        self.recent.truncate(RECENT_MAX);
    }

    pub fn forget(&mut self, path: &str) {
        self.recent.retain(|r| r.path != path);
    }
}
