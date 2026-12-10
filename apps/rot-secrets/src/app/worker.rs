use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::secret::Secret;
use rot_ui::Waker;
use rot_vault::edit::{Applied, Edit, EntryDraft, VaultSettings};
use rot_vault::genhistory;
use rot_vault::health::HealthOptions;
use rot_vault::interchange::{self, Format};
use rot_vault::otp::TotpCode;
use rot_vault::session::Synced;
use rot_vault::unlock::{self, Credentials, Security};
use rot_vault::view::{EntryDetail, EntrySummary, GroupSummary, VaultInfo};
use rot_vault::{CompositeKey, NewVault, Session, Uuid, VaultError, conflicts};
use zeroize::Zeroizing;

const MAX_ATTACHMENT: u64 = 256 << 20;
const OPENED_DIR: &str = "rot-secrets-attachments";
const ATTACHMENT_NAME: &str = "attachment";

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

pub struct NewKey {
    pub credentials: Credentials,
    pub generate_key_file: bool,
}

pub struct Tuning {
    pub security: Security,
    pub target: Duration,
}

pub struct Configure {
    pub settings: VaultSettings,
    pub tuning: Option<Tuning>,
    pub key: Option<NewKey>,
}

pub struct SettingsView {
    pub settings: VaultSettings,
    pub security: Security,
}

pub struct Note {
    pub text: String,
    pub urgent: bool,
}

impl Note {
    fn info(text: impl Into<String>) -> Option<Note> {
        Some(Note {
            text: text.into(),
            urgent: false,
        })
    }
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
        key: NewKey,
        tuning: Option<Tuning>,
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
    Revision {
        id: Uuid,
        index: usize,
    },
    Reveal {
        id: Uuid,
        field: String,
        then: Then,
    },
    Totp(Uuid),
    Apply {
        edits: Vec<Edit>,
        select: Option<Uuid>,
        attach: Vec<PathBuf>,
    },
    SaveAttachment {
        id: Uuid,
        name: String,
        to: PathBuf,
    },
    OpenAttachment {
        id: Uuid,
        name: String,
    },
    Settings,
    Configure(Box<Configure>),
    GeneratorPush {
        item: genhistory::Item,
        cap: usize,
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

impl Req {
    pub fn apply(edits: Vec<Edit>, select: Option<Uuid>) -> Req {
        Req::Apply {
            edits,
            select,
            attach: Vec::new(),
        }
    }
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
        note: Option<Note>,
    },
    Locked,
    Searched {
        seq: u64,
        ids: Vec<Uuid>,
    },
    Detail(Option<Box<EntryDetail>>),
    Draft(Option<Box<EntryDraft>>),
    Revision(Option<Box<EntryDraft>>),
    Revealed {
        id: Uuid,
        field: String,
        then: Then,
        secret: Option<Secret>,
    },
    Totp(Uuid, Option<TotpCode>),
    Settings(Box<SettingsView>),
    AttachmentReady(PathBuf),
    Failed(String),
    Unchanged,
    Note(String),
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

#[derive(Default)]
struct State {
    session: Option<Session>,
    opened: Vec<PathBuf>,
}

impl State {
    fn forget_opened(&mut self) {
        for path in self.opened.drain(..) {
            let _ = std::fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

fn run(rx: &mpsc::Receiver<Req>, waker: &Waker) {
    let mut state = State::default();
    for req in rx {
        let msg = handle(&mut state, req);
        if !waker.send(msg) {
            break;
        }
    }
    state.forget_opened();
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
    let key = unlock::key(credentials).map_err(|e| explain(&e))?;
    let backup = unlock::backup(backup).map_err(|e| explain(&e))?;
    Session::open(path, key, backup).map_err(|e| explain(&e))
}

fn new_key(new: &NewKey) -> Result<CompositeKey, String> {
    let credentials = &new.credentials;
    let bytes = match (&credentials.key_file, new.generate_key_file) {
        (Some(file), true) => {
            let fresh = rot_kdbx::keyfile::generate_v2().map_err(|e| e.to_string())?;
            fsutil::atomic_write(file, &fresh, 0o600)
                .map_err(|e| format!("The key file cannot be written: {e:#}"))?;
            Some(fresh)
        }
        (Some(file), false) => Some(unlock::read_key_file(file).map_err(|e| explain(&e))?),
        (None, _) => None,
    };
    unlock::compose(credentials, bytes.as_deref().map(Vec::as_slice)).map_err(|e| explain(&e))
}

fn create(
    path: &Path,
    name: String,
    key: &NewKey,
    tuning: Option<Tuning>,
    backup: &str,
) -> Result<Session, String> {
    let composite = new_key(key)?;
    let backup = unlock::backup(backup).map_err(|e| explain(&e))?;
    let mut session =
        Session::create(path, composite, NewVault { name }, backup).map_err(|e| explain(&e))?;
    if let Some(t) = tuning {
        session
            .set_security(t.security, t.target)
            .map_err(|e| explain(&e))?;
        session.save().map_err(|e| explain(&e))?;
    }
    Ok(session)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || ATTACHMENT_NAME.to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn read_attachment(path: &Path) -> Result<(String, Zeroizing<Vec<u8>>), String> {
    fsutil::read_bytes_capped(path, MAX_ATTACHMENT)
        .map(|data| (file_name(path), Zeroizing::new(data)))
        .map_err(|e| format!("{} cannot be attached: {e}", path.display()))
}

fn save_failed(e: &VaultError) -> Msg {
    Msg::Failed(format!("The vault could not be saved. {}", explain(e)))
}

fn saved(
    session: &mut Session,
    edits: Vec<Edit>,
    select: Option<Uuid>,
    attach: Vec<PathBuf>,
) -> Msg {
    let mut chosen = select;
    let at = rot_core::fmt::now();
    for edit in edits {
        match session.apply(edit, at) {
            Ok(Applied::Created(id)) => chosen = Some(id),
            Ok(Applied::Done) => {}
            Err(e) => return Msg::Failed(explain(&e)),
        }
    }
    if let Some(id) = chosen {
        for path in attach {
            let (name, data) = match read_attachment(&path) {
                Ok(f) => f,
                Err(e) => return Msg::Failed(e),
            };
            if let Err(e) = session.apply(Edit::AddAttachment { id, name, data }, at) {
                return Msg::Failed(explain(&e));
            }
        }
    }
    match session.save() {
        Ok(_) => Msg::Listing {
            listing: listing(session),
            select: chosen,
            note: Note::info("Saved."),
        },
        Err(e) => save_failed(&e),
    }
}

fn handle(state: &mut State, req: Req) -> Msg {
    match req {
        Req::Open {
            path,
            credentials,
            backup,
        } => match open(&path, &credentials, &backup) {
            Ok(s) => {
                let l = listing(&s);
                state.session = Some(s);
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
            key,
            tuning,
            backup,
        } => match create(&path, name, &key, tuning, &backup) {
            Ok(s) => {
                let l = listing(&s);
                state.session = Some(s);
                Msg::Opened {
                    created: true,
                    listing: l,
                }
            }
            Err(e) => Msg::OpenFailed(e),
        },
        Req::Lock => {
            state.session = None;
            state.forget_opened();
            Msg::Locked
        }
        Req::OpenAttachment { id, name } => match state.session.as_ref() {
            Some(s) => match extract(s, id, &name) {
                Ok(path) => {
                    state.opened.push(path.clone());
                    Msg::AttachmentReady(path)
                }
                Err(e) => Msg::Failed(e),
            },
            None => Msg::Failed("The vault is locked.".to_string()),
        },
        other => match state.session.as_mut() {
            Some(s) => unlocked(s, other),
            None => Msg::Failed("The vault is locked.".to_string()),
        },
    }
}

fn extract(s: &Session, id: Uuid, name: &str) -> Result<PathBuf, String> {
    let data = s
        .attachment(id, name)
        .ok_or_else(|| "That attachment no longer exists.".to_string())?;
    let base = fsutil::xdg_runtime_dir()
        .ok_or_else(|| "There is no private runtime folder to open the file from.".to_string())?;
    let path = base
        .join(OPENED_DIR)
        .join(rot_vault::paths::id_hex(id))
        .join(file_name(Path::new(name)));
    fsutil::atomic_write(&path, &data, 0o600)
        .map_err(|e| format!("The attachment cannot be opened: {e:#}"))?;
    Ok(path)
}

fn configure(s: &mut Session, c: Configure) -> Msg {
    let at = rot_core::fmt::now();
    if let Err(e) = s.apply(Edit::Settings(c.settings), at) {
        return Msg::Failed(explain(&e));
    }
    if let Some(t) = c.tuning
        && let Err(e) = s.set_security(t.security, t.target)
    {
        return Msg::Failed(explain(&e));
    }
    if let Some(k) = c.key {
        let key = match new_key(&k) {
            Ok(key) => key,
            Err(e) => return Msg::Failed(e),
        };
        if let Err(e) = s.change_key(key) {
            return Msg::Failed(explain(&e));
        }
    }
    match s.save() {
        Ok(_) => Msg::Listing {
            listing: listing(s),
            select: None,
            note: Note::info("Vault settings saved."),
        },
        Err(e) => save_failed(&e),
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
        Req::Revision { id, index } => Msg::Revision(s.revision(id, index).map(Box::new)),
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
        Req::Apply {
            edits,
            select,
            attach,
        } => saved(s, edits, select, attach),
        Req::SaveAttachment { id, name, to } => match s.attachment(id, &name) {
            Some(data) => match fsutil::atomic_write(&to, &data, 0o600) {
                Ok(()) => Msg::Note(format!("Saved {name} to {}.", to.display())),
                Err(e) => Msg::Failed(format!("The attachment cannot be saved: {e:#}")),
            },
            None => Msg::Failed("That attachment no longer exists.".to_string()),
        },
        Req::Settings => Msg::Settings(Box::new(SettingsView {
            settings: s.settings(),
            security: s.security(),
        })),
        Req::Configure(c) => configure(s, *c),
        Req::GeneratorPush { item, cap } => {
            s.generator_push(&item, cap);
            match s.save() {
                Ok(_) => Msg::Unchanged,
                Err(e) => save_failed(&e),
            }
        }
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
            Ok(()) => Msg::Note(format!("Exported to {}.", path.display())),
            Err(e) => Msg::Failed(explain(&e)),
        },
        Req::MergeConflicts => merge(s),
        Req::Open { .. } | Req::Create { .. } | Req::Lock | Req::OpenAttachment { .. } => {
            Msg::Unchanged
        }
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
        return save_failed(&e);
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
        note: Note::info(note),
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
        return save_failed(&e);
    }
    let unmoved = trash_copies(&found);
    let mut text = format!(
        "Merged {}.",
        rot_core::fmt::count(merged, "conflict copy", "conflict copies")
    );
    if let Some((path, why)) = unmoved.first() {
        text.push_str(&format!(
            " {} could not be moved to the Trash, starting with {}: {why}",
            rot_core::fmt::count(unmoved.len(), "copy", "copies"),
            path.display()
        ));
    }
    Msg::Listing {
        listing: listing(s),
        select: None,
        note: Some(Note {
            text,
            urgent: !unmoved.is_empty(),
        }),
    }
}

fn trash_copies(found: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let home = match fsutil::xdg_data_home() {
        Ok(d) => rot_desktop::trash::home_trash(&d),
        Err(e) => {
            return found
                .iter()
                .map(|p| (p.clone(), format!("{e:#}")))
                .collect();
        }
    };
    let at = rot_core::fmt::iso_local(rot_core::fmt::now());
    found
        .iter()
        .filter_map(|path| {
            rot_desktop::trash::trash_path(path, &home, rot_sys::user::uid(), &at)
                .err()
                .map(|e| (path.clone(), e.to_string()))
        })
        .collect()
}
