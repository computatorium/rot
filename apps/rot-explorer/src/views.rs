use std::path::Path;

use rot_core::state::{self, Encoding};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 500;
const FILE: &str = "explorer-views.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    #[serde(default)]
    pub view: String,
    pub sort: usize,
    pub desc: bool,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub columns: Vec<u8>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Views {
    #[serde(default, rename = "view")]
    entries: Vec<Entry>,
}

impl Views {
    pub fn load() -> Views {
        state::load(FILE, Encoding::Toml)
    }

    pub fn get(&self, dir: &Path) -> Option<&Entry> {
        let key = dir.to_str()?;
        self.entries.iter().find(|e| e.path == key)
    }

    pub fn set(&mut self, dir: &Path, entry: Entry) {
        let Some(key) = dir.to_str() else { return };
        let entry = Entry {
            path: key.to_string(),
            ..entry
        };
        if self.entries.last() == Some(&entry) {
            return;
        }
        self.entries.retain(|e| e.path != key);
        self.entries.push(entry);
        let extra = self.entries.len().saturating_sub(LIMIT);
        self.entries.drain(..extra);
        state::keep(FILE, Encoding::Toml, self);
    }
}
