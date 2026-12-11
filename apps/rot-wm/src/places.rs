use std::collections::HashMap;
use std::path::PathBuf;

use rot_layout::Remembered;
use tracing::warn;

use crate::state::Rot;

const MAX_FILE: u64 = 4 * 1024 * 1024;

fn path() -> Option<PathBuf> {
    rot_sys::fsutil::xdg_state_home()
        .ok()
        .map(|d| d.join("rot/wm-places.json"))
}

pub fn load() -> HashMap<String, Remembered> {
    let Some(p) = path() else {
        return HashMap::new();
    };
    if !p.exists() {
        return HashMap::new();
    }
    match rot_sys::fsutil::read_capped(&p, MAX_FILE)
        .and_then(|s| serde_json::from_str(&s).map_err(anyhow::Error::from))
    {
        Ok(m) => m,
        Err(e) => {
            warn!(path = %p.display(), error = %format!("{e:#}"), "remembered places unreadable");
            HashMap::new()
        }
    }
}

impl Rot {
    pub fn remember_places(&mut self) {
        if !self.c.wm.state.remember() {
            return;
        }
        let Some(p) = path() else { return };
        let saved = serde_json::to_vec(self.c.wm.state.places())
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                rot_sys::fsutil::atomic_write(&p, &bytes, 0o600)
            });
        if let Err(e) = saved {
            warn!(path = %p.display(), error = %format!("{e:#}"), "saving remembered places");
        }
    }
}
