use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_sys::fsutil;
use serde::{Deserialize, Serialize};

use super::Library;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub rating: u32,
    pub plays: u32,
    pub last_played: i64,
    #[serde(default)]
    pub added: i64,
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
    pub fn load() -> (UserData, Option<String>) {
        let Some(p) = path() else {
            return (UserData::default(), None);
        };
        let Ok(Some(text)) = fsutil::read_opt(&p) else {
            return (UserData::default(), None);
        };
        match serde_json::from_str(&text) {
            Ok(d) => (d, None),
            Err(e) => {
                let aside = p.with_extension("json.bad");
                let note = match std::fs::rename(&p, &aside) {
                    Ok(()) => format!(
                        "The ratings file was unreadable ({e}); it was kept as {}.",
                        aside.display()
                    ),
                    Err(m) => format!(
                        "The ratings file is unreadable ({e}) and could not be moved aside: {m}."
                    ),
                };
                (UserData::default(), Some(note))
            }
        }
    }

    pub fn rekey(&mut self, from: &str, to: &str) {
        if let Some(s) = self.entries.remove(from) {
            self.entries.insert(to.to_owned(), s);
        }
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
                rec.rating.set(s.rating);
                rec.plays.set(s.plays);
                rec.last_played.set(s.last_played);
                if s.added != 0 {
                    rec.added = s.added;
                }
            }
        }
    }

    pub fn unstamped(&self, lib: &Library) -> Vec<(String, i64)> {
        lib.recs
            .iter()
            .filter(|r| r.added != 0)
            .map(|r| (lib.strings.get(r.location), r.added))
            .filter(|(p, _)| self.entries.get(*p).is_none_or(|s| s.added == 0))
            .map(|(p, a)| (p.to_owned(), a))
            .collect()
    }

    pub fn stamp(&mut self, stamps: Vec<(String, i64)>) {
        for (path, added) in stamps {
            self.entries.entry(path).or_default().added = added;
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
