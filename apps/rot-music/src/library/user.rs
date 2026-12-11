use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_sys::fsutil;
use serde::{Deserialize, Serialize};

use super::Library;

const CAP: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub rating: u32,
    pub plays: u32,
    pub last_played: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UserData {
    entries: BTreeMap<String, Stats>,
}

fn path() -> Option<PathBuf> {
    fsutil::xdg_data_home()
        .ok()
        .map(|d| d.join("rot/music/user.json"))
}

impl UserData {
    pub fn load() -> UserData {
        path()
            .and_then(|p| fsutil::read_capped(&p, CAP).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = path().ok_or_else(|| anyhow::anyhow!("no data directory"))?;
        fsutil::atomic_write(&p, &serde_json::to_vec(self)?, 0o644)
    }

    pub fn apply(&self, lib: &mut Library) {
        let paths: Vec<String> = lib
            .recs
            .iter()
            .map(|r| lib.strings.get(r.location).to_owned())
            .collect();
        for (rec, p) in lib.recs.iter_mut().zip(&paths) {
            if let Some(s) = self.entries.get(p) {
                rec.rating = s.rating;
                rec.plays = s.plays;
                rec.last_played = s.last_played;
            }
        }
    }

    pub fn set(&mut self, location: &str, stats: Stats) {
        if stats == Stats::default() {
            self.entries.remove(location);
        } else {
            self.entries.insert(location.to_owned(), stats);
        }
    }

    pub fn get(&self, location: &str) -> Stats {
        self.entries.get(location).copied().unwrap_or_default()
    }
}
