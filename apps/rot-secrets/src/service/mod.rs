pub mod agent;
pub mod approve;
pub mod browser;
pub mod dbus;
pub mod fprint;

use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_vault::Uuid;
use rot_vault::fdo::{Collection, NewItem, Payload, Root};

pub const DIR: &str = "rot-secrets";

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("XDG_RUNTIME_DIR is not set")]
    NoRuntimeDir,
    #[error("cannot prepare {0}: {1}")]
    Directory(PathBuf, std::io::Error),
    #[error("cannot listen on {0}: {1}")]
    Socket(PathBuf, std::io::Error),
    #[error("cannot start a service thread: {0}")]
    Thread(std::io::Error),
    #[error("cannot find the rot-secrets programs: {0}")]
    Programs(std::io::Error),
    #[error("D-Bus: {0}")]
    Bus(#[from] zbus::Error),
    #[error("another program already provides {0}, so the vault is not served")]
    NameTaken(&'static str),
    #[error("{0}")]
    Stream(&'static str),
}

pub fn runtime_dir() -> Result<PathBuf, ServiceError> {
    use std::os::unix::fs::PermissionsExt;
    let dir = rot_sys::fsutil::xdg_runtime_dir()
        .ok_or(ServiceError::NoRuntimeDir)?
        .join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| ServiceError::Directory(dir.clone(), e))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| ServiceError::Directory(dir.clone(), e))?;
    Ok(dir)
}

pub enum Event {
    Unlocked,
    Locked,
    Changed,
    Dismissed,
    Root(Root),
}

#[derive(Clone)]
pub struct Hub {
    tx: async_channel::Sender<Event>,
}

impl Hub {
    pub fn new() -> (Hub, async_channel::Receiver<Event>) {
        let (tx, rx) = async_channel::unbounded();
        (Hub { tx }, rx)
    }

    pub fn send(&self, e: Event) {
        let _ = self.tx.try_send(e);
    }
}

pub enum Fdo {
    Snapshot,
    Secret(Uuid),
    AppKey(String),
    CreateItem {
        collection: Option<Uuid>,
        item: NewItem,
    },
    SetSecret(Uuid, Payload),
    SetLabel(Uuid, String),
    SetAttributes(Uuid, BTreeMap<String, String>),
    DeleteItem(Uuid),
    CreateCollection(String),
    DeleteCollection(Uuid),
    RenameCollection(Uuid, String),
}

impl Fdo {
    pub fn mutates(&self) -> bool {
        !matches!(self, Fdo::Snapshot | Fdo::Secret(_))
    }
}

pub enum Reply {
    Snapshot(Vec<Collection>),
    Secret(Payload),
    Created(Uuid),
    Done,
    Locked,
    Missing(String),
    Failed(String),
}

pub enum Ask {
    Unlock,
}
