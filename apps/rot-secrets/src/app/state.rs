use anyhow::Result;
use rot_core::state::{self, Encoding};
use serde::{Deserialize, Serialize};

const RECENT_MAX: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recent {
    pub path: String,
    pub key_file: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub recent: Vec<Recent>,
}

const FILE: &str = "secrets/state.toml";

pub fn load() -> State {
    state::load(FILE, Encoding::Toml)
}

impl State {
    pub fn save(&self) -> Result<()> {
        state::save(FILE, Encoding::Toml, self)
    }

    pub fn find(&self, path: &str) -> Option<&Recent> {
        self.recent.iter().find(|r| r.path == path)
    }

    pub fn name(&mut self, path: &str, name: &str) -> bool {
        match self.recent.iter_mut().find(|r| r.path == path) {
            Some(r) if r.name != name => {
                r.name = name.to_string();
                true
            }
            _ => false,
        }
    }

    pub fn remember(&mut self, path: &str, key_file: &str) {
        let name = self.find(path).map(|r| r.name.clone()).unwrap_or_default();
        self.recent.retain(|r| r.path != path);
        self.recent.insert(
            0,
            Recent {
                path: path.to_string(),
                key_file: key_file.to_string(),
                name,
            },
        );
        self.recent.truncate(RECENT_MAX);
    }
}
