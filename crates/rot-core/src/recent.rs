use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const MAX: usize = 10;
const READ_CAP: u64 = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recent(Vec<String>);

impl Recent {
    pub fn load(app: &str) -> Recent {
        file(app)
            .and_then(|p| rot_sys::fsutil::read_capped(&p, READ_CAP).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .map(|mut r: Recent| {
                r.0.truncate(MAX);
                r
            })
            .unwrap_or_default()
    }

    pub fn save(&self, app: &str) {
        if let (Some(p), Ok(bytes)) = (file(app), serde_json::to_vec(self)) {
            let _ = rot_sys::fsutil::atomic_write(&p, &bytes, 0o644);
        }
    }

    pub fn push(&mut self, item: impl Into<String>) {
        let item = item.into();
        self.0.retain(|r| *r != item);
        self.0.insert(0, item);
        self.0.truncate(MAX);
    }

    pub fn remove(&mut self, item: &str) {
        self.0.retain(|r| r != item);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.0.get(index).map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn file(app: &str) -> Option<PathBuf> {
    rot_sys::fsutil::xdg_state_home()
        .ok()
        .map(|s| s.join(format!("rot/{app}/recent.json")))
}
