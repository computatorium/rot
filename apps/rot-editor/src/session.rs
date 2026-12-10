use std::path::PathBuf;

use anyhow::{Context, Result};
use rot_core::recent::Recent;
use serde::{Deserialize, Serialize};

pub const CLOSED_MAX: usize = 20;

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
    pub recent: Recent,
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
