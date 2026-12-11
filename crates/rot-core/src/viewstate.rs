use serde::{Deserialize, Serialize};

use crate::state::{self, Encoding};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub toolbar: bool,
    pub zoom: Option<u8>,
    pub window: Option<(u32, u32)>,
}

impl Default for ViewState {
    fn default() -> ViewState {
        ViewState {
            toolbar: true,
            zoom: None,
            window: None,
        }
    }
}

impl ViewState {
    pub fn load(app: &str) -> ViewState {
        state::load(&file(app), Encoding::Json)
    }

    pub fn save(&self, app: &str) {
        state::keep(&file(app), Encoding::Json, self);
    }
}

fn file(app: &str) -> String {
    format!("{app}/view.json")
}
