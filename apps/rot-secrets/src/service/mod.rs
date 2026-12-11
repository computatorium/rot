pub mod agent;
pub mod approve;
pub mod browser;
pub mod dbus;
pub mod fprint;

use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_vault::Uuid;
use rot_vault::fdo::{Collection, NewItem, Payload};

pub const DIR: &str = "rot-secrets";

pub fn runtime_dir() -> Result<PathBuf, String> {
    let base = rot_sys::fsutil::xdg_runtime_dir()
        .ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_string())?;
    let dir = base.join(DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("cannot protect {}: {e}", dir.display()))?;
    Ok(dir)
}

pub enum Event {
    Unlocked,
    Locked,
    Changed,
    Dismissed,
    Root(Vec<String>),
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
    Failed(String),
}

pub enum Ask {
    Unlock,
}
