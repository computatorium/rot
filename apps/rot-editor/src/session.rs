use rot_core::recent::Recent;
use rot_core::state::{self, Encoding};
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

const FILE: &str = "editor/state.toml";

pub fn load() -> State {
    state::load(FILE, Encoding::Toml)
}

pub fn save(session: &State) {
    state::keep(FILE, Encoding::Toml, session);
}
