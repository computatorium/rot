use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rot_kdbx::CompositeKey;
use rot_sys::secret::LockedBytes;

use crate::error::{Result, VaultError};

const MAX_HOURS: u32 = 24 * 7;

fn invalid(what: impl std::fmt::Display) -> VaultError {
    VaultError::Invalid(format!("Quick unlock: {what}"))
}

fn canonical(vault: &Path) -> PathBuf {
    vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf())
}

pub struct Held {
    vault: PathBuf,
    hashes: LockedBytes,
    until: Instant,
}

impl Held {
    pub fn hold(vault: &Path, key: &CompositeKey, hours: u32) -> Result<Held> {
        let hashes = key
            .hashes()
            .ok_or_else(|| invalid("keys with a hardware key cannot be held"))?;
        let hours = u64::from(hours.clamp(1, MAX_HOURS));
        Ok(Held {
            vault: canonical(vault),
            hashes: LockedBytes::copy_of(&hashes).map_err(invalid)?,
            until: Instant::now() + Duration::from_secs(hours * 3600),
        })
    }

    pub fn until(&self) -> Instant {
        self.until
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.until
    }

    pub fn covers(&self, vault: &Path) -> bool {
        !self.expired() && self.vault == canonical(vault)
    }

    pub fn vault(&self) -> &Path {
        &self.vault
    }

    pub fn key(&self) -> Result<CompositeKey> {
        CompositeKey::from_hashes(self.hashes.as_bytes()).map_err(invalid)
    }
}
