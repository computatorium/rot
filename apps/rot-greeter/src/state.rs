use rot_core::state::{self, Encoding};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub user: String,
    pub session: String,
}

const FILE: &str = "greeter.toml";

pub fn load() -> Remembered {
    state::load(FILE, Encoding::Toml)
}

pub fn save(remembered: &Remembered) {
    state::keep(FILE, Encoding::Toml, remembered);
}
