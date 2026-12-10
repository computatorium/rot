use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use rot_sys::fsutil;
use rot_sys::secret::Secret;
use rot_ui::Waker;
use rot_vault::edit::{Applied, Edit, EntryDraft};
use rot_vault::health::HealthOptions;
use rot_vault::otp::TotpCode;
use rot_vault::view::{EntryDetail, EntrySummary, GroupSummary, VaultInfo};
use rot_vault::{Backup, CompositeKey, NewVault, Session, Uuid, VaultError};
use zeroize::Zeroizing;

const MAX_KEY_FILE: u64 = 1 << 20;
const BACKUPS_KEPT: u32 = 10;

pub struct Credentials {
    pub password: Option<Secret>,
    pub key_file: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Show,
    Copy,
}

pub struct Listing {
    pub info: VaultInfo,
    pub entries: Vec<EntrySummary>,
    pub groups: Vec<GroupSummary>,
}

pub enum Req {
    Open {
        path: PathBuf,
        credentials: Credentials,
        backup: String,
    },
    Create {
        path: PathBuf,
        name: String,
        credentials: Credentials,
        generate_key_file: bool,
        backup: String,
    },
    Lock,
    Sync,
    Search {
        seq: u64,
        query: String,
    },
    Detail(Uuid),
    Draft(Uuid),
    Reveal {
        id: Uuid,
        field: String,
        then: Then,
    },
    Totp(Uuid),
    Apply {
        edits: Vec<Edit>,
        select: Option<Uuid>,
    },
    Health(HealthOptions),
}

pub enum Msg {
    Opened { created: bool, listing: Box<Listing> },
    OpenFailed(String),
    Listing { listing: Box<Listing>, select: Option<Uuid>, saved: bool },
    Locked,
    Searched { seq: u64, ids: Vec<Uuid> },
    Detail(Option<Box<EntryDetail>>),
    Draft(Option<Box<EntryDraft>>),
    Revealed { id: Uuid, field: String, then: Then, secret: Option<Secret> },
    Totp(Uuid, Option<TotpCode>),
    Failed(String),
    Unchanged,
}

pub struct Worker {
    tx: mpsc::Sender<Req>,
}

impl Worker {
    pub fn start(waker: Waker) -> Result<Worker, String> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("secrets-vault".into())
            .spawn(move || run(&rx, &waker))
            .map_err(|e| format!("cannot start the vault worker: {e}"))?;
        Ok(Worker { tx })
    }

    pub fn send(&self, req: Req) -> bool {
        self.tx.send(req).is_ok()
    }
}

fn run(rx: &mpsc::Receiver<Req>, waker: &Waker) {
    let mut session: Option<Session> = None;
    for req in rx {
        let msg = handle(&mut session, req);
        if !waker.send(msg) {
            return;
        }
    }
}

pub fn explain(e: &VaultError) -> String {
    match e {
        VaultError::Kdbx(rot_kdbx::Error::WrongKey) => {
            "That password or key file does not open this vault.".to_string()
        }
        VaultError::Kdbx(rot_kdbx::Error::BadSignature) => {
            "That file is not a KeePass vault.".to_string()
        }
        VaultError::Kdbx(rot_kdbx::Error::ChangedOnDisk) => {
            "The vault changed on disk. Lock and unlock it to load the new version.".to_string()
        }
        other => other.to_string(),
    }
}

fn backup_of(kind: &str) -> Result<Backup, String> {
    Ok(match kind {
        "off" => Backup::Off,
        "beside" => Backup::Beside,
        _ => {
            let dir = fsutil::xdg_state_home()
                .map_err(|e| format!("{e:#}"))?
                .join("rot")
                .join("secrets")
                .join("backups");
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("creating {}: {e}", dir.display()))?;
            Backup::Versions {
                dir,
                keep: BACKUPS_KEPT,
            }
        }
    })
}

fn composite(credentials: &Credentials, key_bytes: Option<&[u8]>) -> Result<CompositeKey, String> {
    let mut key = CompositeKey::new();
    if let Some(p) = &credentials.password {
        key = key.with_password(p);
    }
    if let Some(bytes) = key_bytes {
        key = key
            .with_key_file(bytes)
            .map_err(|e| format!("The key file cannot be used: {e}"))?;
    }
    if key.is_empty() {
        return Err("Enter a password or choose a key file.".to_string());
    }
    Ok(key)
}

fn read_key_file(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    fsutil::read_bytes_capped(path, MAX_KEY_FILE)
        .map(Zeroizing::new)
        .map_err(|e| format!("The key file {} cannot be read: {e}", path.display()))
}

fn listing(session: &Session) -> Box<Listing> {
    let (entries, groups) = session.summaries();
    Box::new(Listing {
        info: session.info(),
        entries,
        groups,
    })
}

fn open(
    path: &Path,
    credentials: &Credentials,
    backup: &str,
) -> Result<Session, String> {
    let bytes = credentials
        .key_file
        .as_deref()
        .map(read_key_file)
        .transpose()?;
    let key = composite(credentials, bytes.as_deref().map(Vec::as_slice))?;
    Session::open(path, key, backup_of(backup)?).map_err(|e| explain(&e))
}

fn create(
    path: &Path,
    name: String,
    credentials: &Credentials,
    generate: bool,
    backup: &str,
) -> Result<Session, String> {
    let bytes = match (&credentials.key_file, generate) {
        (Some(file), true) => {
            let fresh = rot_kdbx::keyfile::generate_v2().map_err(|e| e.to_string())?;
            fsutil::atomic_write(file, &fresh, 0o600)
                .map_err(|e| format!("The key file cannot be written: {e:#}"))?;
            Some(fresh)
        }
        (Some(file), false) => Some(read_key_file(file)?),
        (None, _) => None,
    };
    let key = composite(credentials, bytes.as_deref().map(Vec::as_slice))?;
    Session::create(path, key, NewVault { name }, backup_of(backup)?).map_err(|e| explain(&e))
}

fn saved(session: &mut Session, edits: Vec<Edit>, select: Option<Uuid>) -> Msg {
    let mut chosen = select;
    let at = rot_core::fmt::now();
    for edit in edits {
        match session.apply(edit, at) {
            Ok(Applied::Created(id)) => chosen = Some(id),
            Ok(Applied::Done) => {}
            Err(e) => return Msg::Failed(explain(&e)),
        }
    }
    match session.save() {
        Ok(_) => Msg::Listing {
            listing: listing(session),
            select: chosen,
            saved: true,
        },
        Err(e) => Msg::Failed(format!("The vault could not be saved. {}", explain(&e))),
    }
}

fn handle(session: &mut Option<Session>, req: Req) -> Msg {
    match req {
        Req::Open {
            path,
            credentials,
            backup,
        } => match open(&path, &credentials, &backup) {
            Ok(s) => {
                let l = listing(&s);
                *session = Some(s);
                Msg::Opened {
                    created: false,
                    listing: l,
                }
            }
            Err(e) => Msg::OpenFailed(e),
        },
        Req::Create {
            path,
            name,
            credentials,
            generate_key_file,
            backup,
        } => match create(&path, name, &credentials, generate_key_file, &backup) {
            Ok(s) => {
                let l = listing(&s);
                *session = Some(s);
                Msg::Opened {
                    created: true,
                    listing: l,
                }
            }
            Err(e) => Msg::OpenFailed(e),
        },
        Req::Lock => {
            *session = None;
            Msg::Locked
        }
        other => match session.as_mut() {
            Some(s) => unlocked(s, other),
            None => Msg::Failed("The vault is locked.".to_string()),
        },
    }
}

fn unlocked(s: &mut Session, req: Req) -> Msg {
    match req {
        Req::Sync => match s.sync() {
            Ok(true) => Msg::Listing {
                listing: listing(s),
                select: None,
                saved: false,
            },
            Ok(false) => Msg::Unchanged,
            Err(e) => Msg::Failed(explain(&e)),
        },
        Req::Search { seq, query } => Msg::Searched {
            seq,
            ids: s.search(&query),
        },
        Req::Detail(id) => Msg::Detail(s.detail(id).map(Box::new)),
        Req::Draft(id) => Msg::Draft(s.draft(id).map(Box::new)),
        Req::Reveal { id, field, then } => {
            let secret = s.reveal(id, &field);
            Msg::Revealed {
                id,
                field,
                then,
                secret,
            }
        }
        Req::Totp(id) => Msg::Totp(id, s.totp(id, rot_core::fmt::now())),
        Req::Apply { edits, select } => saved(s, edits, select),
        Req::Health(opts) => {
            s.health(&opts);
            Msg::Listing {
                listing: listing(s),
                select: None,
                saved: false,
            }
        }
        Req::Open { .. } | Req::Create { .. } | Req::Lock => Msg::Unchanged,
    }
}
