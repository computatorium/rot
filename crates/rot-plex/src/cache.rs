use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rot_sys::fsutil;

use crate::error::{PlexError, Result};

pub struct DownloadCache {
    dir: PathBuf,
    limit: u64,
}

impl DownloadCache {
    pub fn open(limit: u64) -> Result<DownloadCache> {
        let dir = fsutil::xdg_data_home()
            .map_err(|e| PlexError::Disk(format!("{e:#}")))?
            .join("rot/music/downloads");
        std::fs::create_dir_all(&dir).map_err(|e| PlexError::Disk(e.to_string()))?;
        Ok(DownloadCache { dir, limit })
    }

    pub fn artwork(limit: u64) -> Result<DownloadCache> {
        let dir = fsutil::xdg_cache_home()
            .map_err(|e| PlexError::Disk(format!("{e:#}")))?
            .join("rot/plex/artwork");
        std::fs::create_dir_all(&dir).map_err(|e| PlexError::Disk(e.to_string()))?;
        Ok(DownloadCache { dir, limit })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    pub fn path_for(&self, machine_id: &str, rating_key: &str, extension: &str) -> PathBuf {
        let clean = |s: &str| -> String {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect()
        };
        self.dir.join(format!(
            "{}-{}.{}",
            clean(machine_id),
            clean(rating_key),
            clean(extension)
        ))
    }

    pub fn lookup(&self, machine_id: &str, rating_key: &str, extension: &str) -> Option<PathBuf> {
        let p = self.path_for(machine_id, rating_key, extension);
        if !p.is_file() {
            return None;
        }
        let at = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(u64::try_from(rot_core::fmt::now()).unwrap_or(0));
        let _ = std::fs::File::open(&p).and_then(|f| f.set_modified(at));
        Some(p)
    }

    fn entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                let when = meta.modified().ok()?;
                (meta.is_file() && e.path().extension().is_some_and(|x| x != "part"))
                    .then(|| (e.path(), meta.len(), when))
            })
            .collect()
    }

    pub fn used(&self) -> u64 {
        self.entries().iter().map(|e| e.1).sum()
    }

    pub fn evict(&self, keep: &[PathBuf]) -> u64 {
        let mut entries = self.entries();
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        entries.sort_by_key(|e| e.2);
        let mut freed = 0;
        for (path, size, _) in entries {
            if total <= self.limit {
                break;
            }
            if keep.contains(&path) {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
                freed += size;
            }
        }
        freed
    }

    pub fn clear(&self) -> u64 {
        let mut freed = 0;
        for (path, size, _) in self.entries() {
            if std::fs::remove_file(&path).is_ok() {
                freed += size;
            }
        }
        freed
    }
}
