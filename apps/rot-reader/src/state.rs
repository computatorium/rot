use std::path::Path;

use anyhow::Result;
use rot_core::state::{self, Encoding};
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

const FILE: &str = "reader/docs.toml";

pub fn load() -> State {
    state::load(FILE, Encoding::Toml)
}

impl State {
    pub fn save(&self) -> Result<()> {
        state::save(FILE, Encoding::Toml, self)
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
