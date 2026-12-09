use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const RECENT_MAX: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub top: usize,
    pub charset: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub docs: Vec<Entry>,
    pub active: usize,
    pub recent: Vec<String>,
    pub folder: Option<String>,
    pub zoom: i8,
    pub closed: Vec<String>,
}

fn file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/editor/state.toml"))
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

pub fn save(state: &State) -> Result<()> {
    let f = file()?;
    let text = toml::to_string(state).context("writing the session")?;
    rot_sys::fsutil::atomic_write(&f, text.as_bytes(), 0o600)
}

impl State {
    pub fn remember(&mut self, path: &Path) {
        let p = path.to_string_lossy().into_owned();
        self.recent.retain(|r| *r != p);
        self.recent.insert(0, p);
        self.recent.truncate(RECENT_MAX);
    }

    pub fn forget(&mut self, path: &Path) {
        let p = path.to_string_lossy();
        self.recent.retain(|r| *r != p);
    }
}
