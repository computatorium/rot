use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const MAX_GRANTS: usize = 512;
pub const MAX_PER_APP: usize = 64;
pub const MAX_ID: usize = 128;
pub const MAX_DESCRIPTION: usize = 256;
const MAX_FILE: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub app: String,
    pub id: String,
    pub description: String,
    pub keys: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    grant: Vec<Grant>,
}

#[derive(Debug)]
pub enum StoreError {
    Location(String),
    Read(String),
    Parse(String),
    Write(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Location(e) => write!(f, "no place for the shortcut grants: {e}"),
            StoreError::Read(e) => write!(f, "cannot read the shortcut grants: {e}"),
            StoreError::Parse(e) => write!(f, "the shortcut grants file is damaged: {e}"),
            StoreError::Write(e) => write!(f, "cannot save the shortcut grants: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

pub fn path() -> Result<PathBuf, StoreError> {
    rot_sys::fsutil::xdg_state_home()
        .map(|s| s.join("rot/shortcuts.toml"))
        .map_err(|e| StoreError::Location(format!("{e:#}")))
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(char::is_control)
}

pub fn clean_description(d: &str) -> String {
    d.chars()
        .filter(|c| !c.is_control())
        .take(MAX_DESCRIPTION)
        .collect()
}

pub fn load() -> Result<Vec<Grant>, StoreError> {
    let p = path()?;
    if !p.exists() {
        return Ok(Vec::new());
    }
    let text = rot_sys::fsutil::read_capped(&p, MAX_FILE)
        .map_err(|e| StoreError::Read(format!("{e:#}")))?;
    let mut f: File = toml::from_str(&text).map_err(|e| StoreError::Parse(e.to_string()))?;
    f.grant
        .retain(|g| valid_id(&g.id) && valid_id(&g.app) && g.description.len() <= MAX_DESCRIPTION);
    f.grant.truncate(MAX_GRANTS);
    Ok(f.grant)
}

pub fn save(list: &[Grant]) -> Result<(), StoreError> {
    let p = path()?;
    let text = toml::to_string(&File {
        grant: list.iter().take(MAX_GRANTS).cloned().collect(),
    })
    .map_err(|e| StoreError::Write(e.to_string()))?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| StoreError::Write(e.to_string()))?;
    }
    rot_sys::fsutil::atomic_write(&p, text.as_bytes(), 0o600)
        .map_err(|e| StoreError::Write(format!("{e:#}")))
}

pub fn replace_app(app: &str, grants: Vec<Grant>) -> Result<(), StoreError> {
    let mut all = load()?;
    all.retain(|g| g.app != app);
    all.extend(grants.into_iter().take(MAX_PER_APP));
    save(&all)
}

pub fn revoke(app: &str) -> Result<usize, StoreError> {
    let mut all = load()?;
    let before = all.len();
    all.retain(|g| g.app != app);
    let gone = before - all.len();
    if gone > 0 {
        save(&all)?;
    }
    Ok(gone)
}

const HOST: &str = "host:";

pub fn host_app_of(pid: u32) -> Option<String> {
    rot_sys::ipc::app_of(pid).map(|id| format!("{HOST}{id}"))
}

pub fn app_label(app: &str) -> String {
    match app.strip_prefix(HOST) {
        Some(id) => format!("{id} (not sandboxed)"),
        None => app.to_string(),
    }
}
