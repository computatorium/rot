use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const READ_CAP: u64 = 1 << 16;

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
        file(app)
            .and_then(|p| rot_sys::fsutil::read_capped(&p, READ_CAP).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, app: &str) {
        if let (Some(p), Ok(bytes)) = (file(app), serde_json::to_vec(self)) {
            let _ = rot_sys::fsutil::atomic_write(&p, &bytes, 0o644);
        }
    }
}

fn file(app: &str) -> Option<PathBuf> {
    rot_sys::fsutil::xdg_state_home()
        .ok()
        .map(|s| s.join(format!("rot/{app}/view.json")))
}
