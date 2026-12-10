use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;

use rot_kdbx::yubikey::{Slot, YubiKey};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::secret::Secret;
use rot_ui::Waker;
use rot_vault::edit::{Applied, Edit, EntryDraft};
use rot_vault::health::HealthOptions;
use rot_vault::interchange::{self, Format};
use rot_vault::otp::TotpCode;
use rot_vault::session::Synced;
use rot_vault::view::{EntryDetail, EntrySummary, GroupSummary, VaultInfo};
use rot_vault::{Backup, CompositeKey, NewVault, Session, Uuid, VaultError, conflicts};
use zeroize::Zeroizing;

const MAX_KEY_FILE: u64 = 1 << 20;
const BACKUPS_KEPT: u32 = 10;

pub struct Credentials {
    pub password: Option<Secret>,
    pub key_file: Option<PathBuf>,
    pub yubikey: Option<Slot>,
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
    pub conflicts: Vec<PathBuf>,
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
    Import {
        path: PathBuf,
        format: Option<Format>,
        into: Vec<String>,
    },
    Export {
        path: PathBuf,
        format: Format,
    },
    MergeConflicts,
}

pub enum Msg {
    Opened {
        created: bool,
        listing: Box<Listing>,
    },
    OpenFailed(String),
    Listing {
        listing: Box<Listing>,
        select: Option<Uuid>,
        note: Option<String>,
    },
    Locked,
    Searched {
        seq: u64,
        ids: Vec<Uuid>,
    },
    Detail(Option<Box<EntryDetail>>),
    Draft(Option<Box<EntryDraft>>),
    Revealed {
        id: Uuid,
        field: String,
        then: Then,
        secret: Option<Secret>,
    },
    Totp(Uuid, Option<TotpCode>),
    Failed(String),
    Unchanged,
    Exported(String),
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
    if let Some(slot) = credentials.yubikey {
        key = key.with_challenge(Arc::new(YubiKey::new(slot)));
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
        conflicts: conflicts(session.path()),
    })
}

fn open(path: &Path, credentials: &Credentials, backup: &str) -> Result<Session, String> {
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
            note: Some("Saved.".to_string()),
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
            Ok(Synced::Unchanged) => Msg::Unchanged,
            Ok(_) => Msg::Listing {
                listing: listing(s),
                select: None,
                note: None,
            },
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
                note: None,
            }
        }
        Req::Import { path, format, into } => import(s, &path, format, into),
        Req::Export { path, format } => match interchange::export(s, &format, &path) {
            Ok(()) => Msg::Exported(path.display().to_string()),
            Err(e) => Msg::Failed(explain(&e)),
        },
        Req::MergeConflicts => merge(s),
        Req::Open { .. } | Req::Create { .. } | Req::Lock => Msg::Unchanged,
    }
}

fn import(s: &mut Session, path: &Path, format: Option<Format>, into: Vec<String>) -> Msg {
    let Some(format) = format.or_else(|| interchange::detect(path)) else {
        return Msg::Failed("That file is not in a format Secrets can import.".to_string());
    };
    let imported = match interchange::import(&format, path, &CancelToken::new()) {
        Ok(i) => i,
        Err(e) => return Msg::Failed(explain(&e)),
    };
    let report = interchange::apply(s, imported, into);
    if let Err(e) = s.save() {
        return Msg::Failed(format!("The vault could not be saved. {}", explain(&e)));
    }
    let mut note = format!(
        "Imported {}",
        rot_core::fmt::count(report.added, "item", "items")
    );
    if report.duplicates > 0 {
        note.push_str(&format!(", skipped {} already there", report.duplicates));
    }
    if !report.failed.is_empty() {
        note.push_str(&format!(", {} could not be read", report.failed.len()));
    }
    note.push('.');
    Msg::Listing {
        listing: listing(s),
        select: None,
        note: Some(note),
    }
}

fn merge(s: &mut Session) -> Msg {
    let found = conflicts(s.path());
    let mut merged = 0;
    for path in &found {
        match s.merge_file(path, None) {
            Ok(_) => merged += 1,
            Err(e) => return Msg::Failed(explain(&e)),
        }
    }
    if let Err(e) = s.save() {
        return Msg::Failed(format!("The vault could not be saved. {}", explain(&e)));
    }
    let home = fsutil::xdg_data_home().map(|d| rot_desktop::trash::home_trash(&d));
    if let Ok(home) = home {
        let at = rot_core::fmt::iso_local(rot_core::fmt::now());
        for path in &found {
            let _ = rot_desktop::trash::trash_path(path, &home, rot_sys::user::uid(), &at);
        }
    }
    Msg::Listing {
        listing: listing(s),
        select: None,
        note: Some(format!(
            "Merged {}.",
            rot_core::fmt::count(merged, "conflict copy", "conflict copies")
        )),
    }
}
