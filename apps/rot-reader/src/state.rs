use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const RECENT_MAX: usize = 25;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub path: String,
    pub page: usize,
    pub zoom: String,
    pub rotation: u8,
    pub bookmarks: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub docs: Vec<Entry>,
}

fn file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/reader/docs.toml"))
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
        let text = toml::to_string(self).context("writing the reading state")?;
        rot_sys::fsutil::atomic_write(&file()?, text.as_bytes(), 0o600)
    }

    pub fn find(&self, path: &Path) -> Option<&Entry> {
        let p = path.to_string_lossy();
        self.docs.iter().find(|e| e.path == p)
    }

    pub fn remember(&mut self, entry: Entry) {
        self.docs.retain(|e| e.path != entry.path);
        self.docs.insert(0, entry);
        self.docs.truncate(RECENT_MAX);
    }

    pub fn forget(&mut self, path: &Path) {
        let p = path.to_string_lossy();
        self.docs.retain(|e| e.path != p);
    }
}
