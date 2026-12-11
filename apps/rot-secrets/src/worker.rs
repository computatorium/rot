use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::secret::Secret;
use rot_ui::Waker;

use crate::service::{Event, Fdo, Hub, Reply, browser};
use rot_vault::agent::{Agent, SshEntry};
use rot_vault::edit::{Applied, Edit, EntryDraft, VaultSettings};
use rot_vault::fdo::Root;
use rot_vault::genhistory;
use rot_vault::health::{HealthOptions, HealthReport};
use rot_vault::interchange::{self, Format, ImportReport};
use rot_vault::otp::TotpCode;
use rot_vault::quick::Held;
use rot_vault::session::Synced;
use rot_vault::unlock::{self, Credentials, Security};
use rot_vault::view::{EntryDetail, EntrySummary, GroupSummary, VaultInfo};
use rot_vault::{CompositeKey, NewVault, Session, Uuid, VaultError, autotype, conflicts};
use zeroize::Zeroizing;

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
    pub browsers: Vec<ConnectedBrowser>,
}

#[derive(Clone)]
pub struct ConnectedBrowser {
    pub id: String,
    pub name: String,
    pub detail: String,
}

fn connected_browsers(s: &Session) -> Vec<ConnectedBrowser> {
    s.browser_associations()
        .into_iter()
        .map(|a| {
            let name = std::path::Path::new(&a.browser)
                .file_name()
                .map_or_else(|| a.browser.clone(), |n| n.to_string_lossy().into_owned());
            let sites = match a.sites.len() {
                1 => "1 site".to_string(),
                n => format!("{n} sites"),
            };
            ConnectedBrowser {
                detail: format!("{} \u{b7} key {} \u{b7} {sites}", a.caller, a.fingerprint()),
                id: a.id,
                name,
            }
        })
        .collect()
}

pub struct SshView {
    pub entries: Vec<SshEntry>,
    pub loaded: HashSet<String>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    Off,
    For(u32),
}

pub enum Req {
    Open {
        path: PathBuf,
        credentials: Credentials,
        backup: String,
        agent: bool,
        quick: Quick,
    },
    QuickOpen {
        path: PathBuf,
        backup: String,
        agent: bool,
    },
    Create {
        path: PathBuf,
        name: String,
        key: NewKey,
        tuning: Option<Tuning>,
        backup: String,
    },
    Lock {
        forget: bool,
    },
    ForgetQuick,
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
    DisconnectBrowsers(Vec<String>),
    Configure(Box<Configure>),
    GeneratorPush {
        item: genhistory::Item,
        cap: usize,
    },
    GeneratorHistory,
    GeneratorClear,
    Health {
        opts: HealthOptions,
        cancel: CancelToken,
    },
    Import {
        path: PathBuf,
        format: Format,
        into: Vec<String>,
        cancel: CancelToken,
    },
    Verify(Credentials),
    SshList,
    SshAdd(Uuid),
    SshRemove(Uuid),
    AutoType {
        id: Uuid,
        delay: Duration,
    },
    Export {
        path: PathBuf,
        format: Format,
    },
    MergeConflicts,
    Resume,
    Fdo {
        root: Root,
        call: Fdo,
        reply: async_channel::Sender<Reply>,
    },
    Browser {
        call: browser::Call,
        reply: async_channel::Sender<browser::Answer>,
    },
}

impl Req {
    fn changes(&self) -> bool {
        match self {
            Req::Fdo { call, .. } => call.mutates(),
            Req::Apply { .. }
            | Req::Sync
            | Req::Configure(_)
            | Req::Import { .. }
            | Req::MergeConflicts
            | Req::GeneratorPush { .. }
            | Req::GeneratorClear
            | Req::DisconnectBrowsers(_) => true,
            _ => false,
        }
    }

    pub fn apply(edits: Vec<Edit>, select: Option<Uuid>) -> Req {
        Req::Apply {
            edits,
            select,
            attach: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Created,
    Unlocked,
    Resumed,
}

pub enum Msg {
    Opened {
        how: How,
        listing: Box<Listing>,
        agent_failed: Vec<String>,
    },
    Changed(Box<Listing>),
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
    GeneratorHistory(Vec<genhistory::Item>),
    Health {
        listing: Box<Listing>,
        report: Box<HealthReport>,
    },
    Progress {
        done: usize,
        total: usize,
    },
    Imported {
        listing: Box<Listing>,
        report: Box<ImportReport>,
    },
    KeyVerified,
    KeyRejected(String),
    Ssh(Box<SshView>),
    AutoTyping,
    AttachmentReady(PathBuf),
    Failed(String),
    Unchanged,
    QuickForgotten,
    Note(String),
}

type QuickStatus = Arc<Mutex<Option<(PathBuf, Duration)>>>;

#[derive(Clone)]
pub struct Worker {
    tx: mpsc::Sender<Req>,
    quick: QuickStatus,
}

impl Worker {
    pub fn start(
        waker: Waker,
        hub: Hub,
        agent: Agent,
    ) -> Result<Worker, crate::service::ServiceError> {
        let (tx, rx) = mpsc::channel();
        let quick = QuickStatus::default();
        let status = quick.clone();
        thread::Builder::new()
            .name("secrets-vault".into())
            .spawn(move || run(&rx, &waker, &hub, agent, status))
            .map_err(crate::service::ServiceError::Thread)?;
        Ok(Worker { tx, quick })
    }

    pub fn send(&self, req: Req) -> bool {
        self.tx.send(req).is_ok()
    }

    pub fn quick_ready(&self, vault: &Path) -> bool {
        let canonical = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
        self.quick
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(held, until)| {
                *held == canonical && rot_sys::sysconf::boot_time() < *until
            })
    }

    pub async fn fdo(&self, root: Root, call: Fdo) -> Reply {
        let (reply, answer) = async_channel::bounded(1);
        if !self.send(Req::Fdo { root, call, reply }) {
            return Reply::Failed("the vault worker is not running".into());
        }
        answer
            .recv()
            .await
            .unwrap_or_else(|_| Reply::Failed("the vault worker stopped".into()))
    }
}

struct State {
    session: Option<Session>,
    opened: Vec<PathBuf>,
    agent: Agent,
    quick: Option<Held>,
    status: QuickStatus,
}

impl State {
    fn hold(&mut self, quick: Option<Held>) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) =
            quick.as_ref().map(|h| (h.vault().to_path_buf(), h.until()));
        self.quick = quick;
    }

    fn expire(&mut self) {
        if self.quick.as_ref().is_some_and(Held::expired) {
            self.hold(None);
        }
    }

    fn wait(&self) -> Option<Duration> {
        self.quick.as_ref().map(Held::left)
    }

    fn unload_agent(&self) {
        if self.session.is_some() {
            self.agent.vault_closed();
        }
    }

    fn load_agent(&self, s: &Session) -> Vec<String> {
        s.ssh_keys_at_open()
            .into_iter()
            .filter_map(|key| key.and_then(|k| self.agent.add(k)).err())
            .map(|e| explain(&e))
            .collect()
    }

    fn forget_opened(&mut self) {
        for path in self.opened.drain(..) {
            let _ = std::fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

fn next(rx: &mpsc::Receiver<Req>, state: &mut State) -> Option<Req> {
    loop {
        state.expire();
        match state.wait() {
            None => return rx.recv().ok(),
            Some(wait) => match rx.recv_timeout(wait) {
                Ok(req) => return Some(req),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            },
        }
    }
}

fn run(rx: &mpsc::Receiver<Req>, waker: &Waker, hub: &Hub, agent: Agent, status: QuickStatus) {
    let mut state = State {
        session: None,
        opened: Vec::new(),
        agent,
        quick: None,
        status,
    };
    while let Some(req) = next(rx, &mut state) {
        let was_open = state.session.is_some();
        let changes = req.changes();
        let msg = match req {
            Req::Browser { call, reply } => {
                let _ = reply.send_blocking(browser_answer(&mut state, call));
                None
            }
            Req::Fdo { root, call, reply } => {
                let answer = fdo(&mut state, &root, call);
                let _ = reply.send_blocking(answer);
                changes
                    .then(|| state.session.as_ref().map(|s| Msg::Changed(listing(s))))
                    .flatten()
            }
            other => Some(handle(&mut state, other, waker)),
        };
        match (was_open, state.session.is_some()) {
            (false, true) => hub.send(Event::Unlocked),
            (true, false) => hub.send(Event::Locked),
            (true, true) if changes => hub.send(Event::Changed),
            _ => {}
        }
        if let Some(msg) = msg
            && !waker.send(msg)
        {
            break;
        }
    }
    state.unload_agent();
    state.forget_opened();
    state.hold(None);
}

fn browser_saved(s: &mut Session, changed: rot_vault::Result<()>) -> browser::Answer {
    match changed.and_then(|()| s.save()) {
        Ok(_) => browser::Answer::Done,
        Err(e) => browser::Answer::Failed(explain(&e)),
    }
}

fn browser_answer(state: &mut State, call: browser::Call) -> browser::Answer {
    let Some(s) = state.session.as_mut() else {
        return browser::Answer::Locked;
    };
    match call {
        browser::Call::Status => browser::Answer::Open,
        browser::Call::Association(id) => browser::Answer::Association(s.browser_association(&id)),
        browser::Call::Associate(association) => {
            let changed = s.browser_associate(&association);
            browser_saved(s, changed)
        }
        browser::Call::Allow(id, site) => {
            let changed = s.browser_allow(&id, &site);
            browser_saved(s, changed)
        }
        browser::Call::Logins(origin) => browser::Answer::Logins(s.browser_logins(&origin)),
        browser::Call::Fill(origin, id) => {
            browser::Answer::Credential(s.browser_credential(&origin, &id))
        }
    }
}

fn fdo_failed(e: &VaultError) -> Reply {
    match e {
        VaultError::NoEntry | VaultError::NoGroup(_) => Reply::Missing(explain(e)),
        other => Reply::Failed(explain(other)),
    }
}

fn fdo(state: &mut State, root: &Root, call: Fdo) -> Reply {
    let Some(s) = state.session.as_mut() else {
        return Reply::Locked;
    };
    let at = rot_core::fmt::now();
    let mutates = call.mutates();
    let done = |r: rot_vault::Result<()>| match r {
        Ok(()) => Reply::Done,
        Err(e) => fdo_failed(&e),
    };
    let reply = match call {
        Fdo::Snapshot => Reply::Snapshot(s.fdo_collections(root)),
        Fdo::Secret(id) => match s.fdo_secret(root, id) {
            Ok(p) => Reply::Secret(p),
            Err(e) => fdo_failed(&e),
        },
        Fdo::CreateItem { collection, item } => match s.fdo_create_item(root, collection, item, at)
        {
            Ok(id) => Reply::Created(id),
            Err(e) => fdo_failed(&e),
        },
        Fdo::AppKey(app_id) => match s.fdo_app_key(root, &app_id, at) {
            Ok(p) => Reply::Secret(p),
            Err(e) => fdo_failed(&e),
        },
        Fdo::SetSecret(id, payload) => done(s.fdo_set_secret(root, id, payload, at)),
        Fdo::SetLabel(id, label) => done(s.fdo_set_label(root, id, label, at)),
        Fdo::SetAttributes(id, attributes) => done(s.fdo_set_attributes(root, id, attributes, at)),
        Fdo::DeleteItem(id) => done(s.fdo_delete_item(root, id, at)),
        Fdo::CreateCollection(label) => match s.fdo_create_collection(root, &label, at) {
            Ok(id) => Reply::Created(id),
            Err(e) => fdo_failed(&e),
        },
        Fdo::DeleteCollection(id) => done(s.fdo_delete_collection(root, id, at)),
        Fdo::RenameCollection(id, label) => done(s.fdo_set_collection_label(root, id, &label, at)),
    };
    if mutates
        && s.dirty()
        && !matches!(reply, Reply::Failed(_) | Reply::Missing(_))
        && let Err(e) = s.save()
    {
        return Reply::Failed(format!("The vault could not be saved. {}", explain(&e)));
    }
    reply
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

fn open(state: &mut State, path: &Path, key: CompositeKey, backup: &str, agent: bool) -> Msg {
    let session = unlock::backup(backup).and_then(|backup| Session::open(path, key, backup));
    match session {
        Ok(s) => {
            let agent_failed = if agent {
                state.load_agent(&s)
            } else {
                Vec::new()
            };
            let l = listing(&s);
            state.session = Some(s);
            Msg::Opened {
                how: How::Unlocked,
                listing: l,
                agent_failed,
            }
        }
        Err(e) => Msg::OpenFailed(explain(&e)),
    }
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
    rot_vault::edit::read_attachment(path)
        .map(|data| (file_name(path), data))
        .map_err(|e| format!("{} cannot be attached: {e}", path.display()))
}

fn save_failed(e: &VaultError) -> Msg {
    Msg::Failed(format!("The vault could not be saved. {}", explain(e)))
}

fn saved_text(base: &str, report: &rot_vault::SaveReport) -> String {
    match &report.upgrade {
        Some(up) => format!(
            "{base} The vault was upgraded from KDBX {}.{} to {}.{}; the original is kept as {}.",
            up.from.0,
            up.from.1,
            up.to.0,
            up.to.1,
            up.backup.display()
        ),
        None => base.to_string(),
    }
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
        Ok(report) => Msg::Listing {
            listing: listing(session),
            select: chosen,
            note: Note::info(saved_text("Saved.", &report)),
        },
        Err(e) => save_failed(&e),
    }
}

fn handle(state: &mut State, req: Req, waker: &Waker) -> Msg {
    match req {
        Req::Open {
            path,
            credentials,
            backup,
            agent,
            quick,
        } => {
            let key = match unlock::key(&credentials) {
                Ok(key) => key,
                Err(e) => return Msg::OpenFailed(explain(&e)),
            };
            let held = match quick {
                Quick::For(hours) => match Held::hold(&path, &key, hours) {
                    Ok(held) => Some(held),
                    Err(e) => {
                        waker.send(Msg::Note(explain(&e)));
                        None
                    }
                },
                Quick::Off => None,
            };
            let opened = open(state, &path, key, &backup, agent);
            if matches!(opened, Msg::Opened { .. }) {
                state.hold(held);
            }
            opened
        }
        Req::QuickOpen {
            path,
            backup,
            agent,
        } => {
            let Some(held) = state.quick.as_ref().filter(|h| h.covers(&path)) else {
                state.hold(None);
                return Msg::OpenFailed(
                    "Quick unlock has expired. Enter the master password.".to_string(),
                );
            };
            if let Err(e) = crate::service::fprint::verify() {
                return Msg::OpenFailed(format!("Fingerprint: {e}. Enter the master password."));
            }
            match held.key() {
                Ok(key) => open(state, &path, key, &backup, agent),
                Err(e) => {
                    state.hold(None);
                    Msg::OpenFailed(format!("{} Enter the master password.", explain(&e)))
                }
            }
        }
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
                    how: How::Created,
                    listing: l,
                    agent_failed: Vec::new(),
                }
            }
            Err(e) => Msg::OpenFailed(e),
        },
        Req::ForgetQuick => {
            state.hold(None);
            Msg::QuickForgotten
        }
        Req::Lock { forget } => {
            state.unload_agent();
            state.session = None;
            state.forget_opened();
            if forget {
                state.hold(None);
            }
            Msg::Locked
        }
        Req::Resume => match state.session.as_ref() {
            Some(s) => Msg::Opened {
                how: How::Resumed,
                listing: listing(s),
                agent_failed: Vec::new(),
            },
            None => Msg::Locked,
        },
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
            Some(s) => {
                if matches!(&other, Req::Configure(c) if c.key.is_some()) {
                    *state.status.lock().unwrap_or_else(PoisonError::into_inner) = None;
                    state.quick = None;
                }
                unlocked(s, other, waker, &state.agent)
            }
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
        Ok(report) => Msg::Listing {
            listing: listing(s),
            select: None,
            note: Note::info(saved_text("Vault settings saved.", &report)),
        },
        Err(e) => save_failed(&e),
    }
}

fn unlocked(s: &mut Session, req: Req, waker: &Waker, agent: &Agent) -> Msg {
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
            browsers: connected_browsers(s),
        })),
        Req::DisconnectBrowsers(ids) => {
            let gone = ids.iter().filter(|id| s.browser_disconnect(id)).count();
            match s.save() {
                Ok(_) if gone == 1 => Msg::Note("Disconnected the browser.".to_string()),
                Ok(_) => Msg::Note(format!("Disconnected {gone} browsers.")),
                Err(e) => save_failed(&e),
            }
        }
        Req::Configure(c) => configure(s, *c),
        Req::GeneratorPush { item, cap } => {
            s.generator_push(&item, cap);
            match s.save() {
                Ok(_) => Msg::Unchanged,
                Err(e) => save_failed(&e),
            }
        }
        Req::GeneratorHistory => Msg::GeneratorHistory(s.generator_history()),
        Req::GeneratorClear => {
            s.generator_clear();
            match s.save() {
                Ok(_) => Msg::Note("Generator history cleared.".to_string()),
                Err(e) => save_failed(&e),
            }
        }
        Req::Health { opts, cancel } => {
            let report = s.health_cancellable(&opts, &cancel);
            Msg::Health {
                listing: listing(s),
                report: Box::new(report),
            }
        }
        Req::Import {
            path,
            format,
            into,
            cancel,
        } => import(s, &path, &format, into, &cancel, waker),
        Req::Verify(credentials) => verify(s, &credentials),
        Req::SshList => ssh_view(s, agent),
        Req::SshAdd(id) => match s.ssh_key(id).and_then(|k| agent.add(k)) {
            Ok(()) => ssh_view(s, agent),
            Err(e) => Msg::Failed(explain(&e)),
        },
        Req::SshRemove(id) => {
            agent.remove_entry(id);
            ssh_view(s, agent)
        }
        Req::AutoType { id, delay } => autotype_run(s, id, delay, waker),
        Req::Export { path, format } => match interchange::export(s, &format, &path) {
            Ok(()) => Msg::Note(format!("Exported to {}.", path.display())),
            Err(e) => Msg::Failed(explain(&e)),
        },
        Req::MergeConflicts => merge(s),
        Req::Open { .. }
        | Req::Create { .. }
        | Req::Lock { .. }
        | Req::ForgetQuick
        | Req::QuickOpen { .. }
        | Req::OpenAttachment { .. }
        | Req::Resume
        | Req::Browser { .. }
        | Req::Fdo { .. } => Msg::Unchanged,
    }
}

fn import(
    s: &mut Session,
    path: &Path,
    format: &Format,
    into: Vec<String>,
    cancel: &CancelToken,
    waker: &Waker,
) -> Msg {
    let imported = interchange::import_with_progress(format, path, cancel, &mut |done, total| {
        waker.send(Msg::Progress { done, total });
    });
    let imported = match imported {
        Ok(i) => i,
        Err(e) => return Msg::Failed(explain(&e)),
    };
    let report = interchange::apply(s, imported, into);
    if let Err(e) = s.save() {
        return save_failed(&e);
    }
    Msg::Imported {
        listing: listing(s),
        report: Box::new(report),
    }
}

fn verify(s: &Session, credentials: &Credentials) -> Msg {
    let opened = unlock::key(credentials)
        .and_then(|key| {
            unlock::backup("off").and_then(|backup| Session::open(s.path(), key, backup))
        })
        .map(drop);
    match opened {
        Ok(()) => Msg::KeyVerified,
        Err(e) => Msg::KeyRejected(explain(&e)),
    }
}

fn ssh_view(s: &Session, agent: &Agent) -> Msg {
    Msg::Ssh(Box::new(SshView {
        entries: s.ssh_entries(),
        loaded: agent.fingerprints(),
    }))
}

fn autotype_run(s: &Session, id: Uuid, delay: Duration, waker: &Waker) -> Msg {
    if let Err(e) = s.autotype(id, None, None) {
        return Msg::Failed(explain(&e));
    }
    waker.send(Msg::AutoTyping);
    let cancel = CancelToken::new();
    cancel.wait_timeout(delay);
    match s
        .autotype(id, None, None)
        .and_then(|steps| autotype::run(&steps, &cancel))
    {
        Ok(()) => Msg::Note("Typed into the window.".to_string()),
        Err(e) => Msg::Failed(explain(&e)),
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
