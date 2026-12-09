use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const LIMIT: usize = 500;
const FILE_MAX: u64 = 1 << 20;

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
struct Stored {
    #[serde(default)]
    view: Vec<Entry>,
}

pub struct Views {
    entries: Vec<Entry>,
    file: Option<PathBuf>,
}

impl Views {
    pub fn load() -> Views {
        let file = rot_sys::fsutil::xdg_state_home()
            .ok()
            .map(|s| s.join("rot").join("explorer-views.toml"));
        let entries = file
            .as_deref()
            .and_then(|f| rot_sys::fsutil::read_capped(f, FILE_MAX).ok())
            .and_then(|t| toml::from_str::<Stored>(&t).ok())
            .map(|s| s.view)
            .unwrap_or_default();
        Views { entries, file }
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
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let stored = Stored {
            view: self.entries.clone(),
        };
        if let Ok(text) = toml::to_string(&stored) {
            let _ = rot_sys::fsutil::atomic_write(file, text.as_bytes(), 0o644);
        }
    }
}
