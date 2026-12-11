use serde::{Deserialize, Serialize};

use crate::state::{self, Encoding};

pub const MAX: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recent(Vec<String>);

impl Recent {
    pub fn load(app: &str) -> Recent {
        let mut r: Recent = state::load(&file(app), Encoding::Json);
        r.0.truncate(MAX);
        r
    }

    pub fn save(&self, app: &str) {
        state::keep(&file(app), Encoding::Json, self);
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

fn file(app: &str) -> String {
    format!("{app}/recent.json")
}
