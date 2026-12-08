//! Progress kept for recovery after a restart: device names and identifiers only, never secrets.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::common::fsutil::{atomic_write, read_opt};
use crate::install::log::WORK_DIR;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    pub version: u32,
    pub started: u64,
    pub host: String,
    pub root_device: String,
    pub esp_device: String,
    pub encrypted: bool,
    pub completed: Vec<String>,
    /// Whether any partition or file system was written.
    pub formatted: bool,
    pub finished: bool,
}

pub fn path() -> PathBuf {
    Path::new(WORK_DIR).join("state.json")
}

impl InstallState {
    pub fn load() -> Option<InstallState> {
        let text = read_opt(&path()).ok().flatten()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("serializing state")?;
        atomic_write(&path(), text.as_bytes(), 0o600)
    }

    pub fn done(&self, step: &str) -> bool {
        self.completed.iter().any(|s| s == step)
    }

    pub fn mark(&mut self, step: &str) -> Result<()> {
        if !self.done(step) {
            self.completed.push(step.to_string());
        }
        self.save()
    }
}
