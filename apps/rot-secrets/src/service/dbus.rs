use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_lite::{StreamExt, future};
use rot_ui::Waker;
use rot_vault::Uuid;
use rot_vault::fdo::{self, Collection, Item, NewItem, Payload, Root};
use rot_vault::paths::{id_hex, parse_id};
use rot_vault::transport::{MAX_SECRET_BYTES, Transport};
use serde::{Deserialize, Serialize};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Type, Value};
use zbus::{Connection, ObjectServer, interface};
use zeroize::{Zeroize, Zeroizing};

use super::{Ask, Event, Fdo, Reply, ServiceError};
use crate::worker::{Req, Worker};

pub const NAME: &str = "org.freedesktop.secrets";
const SERVICE: &str = "/org/freedesktop/secrets";
const COLLECTIONS: &str = "/org/freedesktop/secrets/collection/";
const DEFAULT_ALIAS: &str = "/org/freedesktop/secrets/aliases/default";
const SESSIONS: &str = "/org/freedesktop/secrets/session/";
const PROMPTS: &str = "/org/freedesktop/secrets/prompt/";
const NOTHING: &str = "/";
const LOGIN: &str = "login";
const LABEL_PROPERTY: &str = "org.freedesktop.Secret.Item.Label";
const ATTRIBUTES_PROPERTY: &str = "org.freedesktop.Secret.Item.Attributes";
const COLLECTION_LABEL_PROPERTY: &str = "org.freedesktop.Secret.Collection.Label";
const MAX_SESSIONS: usize = 512;
const MAX_SESSIONS_PER_PEER: usize = 32;
const MAX_PROMPTS: usize = 256;
const MAX_PROMPTS_PER_PEER: usize = 8;
const MAX_KEY_BYTES: usize = 512;
const MAX_OBJECTS: usize = 4096;
const SEARCH_WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(250);
const ASK_AGAIN: Duration = Duration::from_secs(60);
const PORTAL: &str = "/org/freedesktop/portal/desktop";
const PORTAL_FRONTEND: &str = "org.freedesktop.portal.Desktop";
const MAX_APP_ID: usize = 255;
const PORTAL_DONE: u32 = 0;
const PORTAL_CANCELLED: u32 = 1;
const PORTAL_FAILED: u32 = 2;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.Secret.Error")]
pub enum SecretError {
    #[zbus(error)]
    ZBus(zbus::Error),
    IsLocked(String),
    NoSession(String),
    NoSuchObject(String),
    NotSupported(String),
}

type Result<T> = std::result::Result<T, SecretError>;

#[derive(Serialize, Deserialize, Type)]
pub struct WireSecret {
    session: OwnedObjectPath,
    parameters: Vec<u8>,
    value: Vec<u8>,
    content_type: String,
}

impl Drop for WireSecret {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

struct Session {
    owner: String,
    transport: Transport,
}

struct Prompt {
    owner: String,
    objects: Vec<OwnedObjectPath>,
    waiting: bool,
}

#[derive(Default)]
struct State {
    open: bool,
    collections: Vec<Collection>,
    sessions: HashMap<String, Session>,
    prompts: HashMap<String, Prompt>,
    serial: u64,
    asked: Option<Instant>,
}

struct Shared {
    worker: Worker,
    asker: Mutex<Waker>,
    root: Mutex<Root>,
    unlock_on_search: bool,
    state: Mutex<State>,
    refreshing: async_lock::Mutex<()>,
}

fn path(text: &str) -> OwnedObjectPath {
    ObjectPath::try_from(text.to_string())
        .map(OwnedObjectPath::from)
        .unwrap_or_else(|_| OwnedObjectPath::from(ObjectPath::from_static_str_unchecked(NOTHING)))
}

fn nothing() -> OwnedObjectPath {
    path(NOTHING)
}

fn collection_path(c: &Collection) -> String {
    match (c.default, c.id) {
        (true, _) | (false, None) => format!("{COLLECTIONS}{LOGIN}"),
        (false, Some(id)) => format!("{COLLECTIONS}c{}", id_hex(id)),
    }
}

fn item_path(c: &Collection, i: &Item) -> String {
    format!("{}/{}", collection_path(c), id_hex(i.id))
}

fn matches(item: &Item, wanted: &HashMap<String, String>) -> bool {
    wanted
        .iter()
        .all(|(k, v)| item.attributes.get(k).is_some_and(|have| have == v))
}

fn locked_view(root: &Root) -> Vec<Collection> {
    vec![Collection {
        id: None,
        label: root.label().to_string(),
        default: true,
        created: 0,
        modified: 0,
        items: Vec::new(),
    }]
}

fn stamp(t: i64) -> u64 {
    u64::try_from(t).unwrap_or(0)
}

impl State {
    fn collection(&self, key: Key) -> Option<&Collection> {
        self.collections.iter().find(|c| match key {
            Key::Default => c.default,
            Key::Id(id) => !c.default && c.id == Some(id),
        })
    }

    fn item(&self, id: Uuid) -> Option<(&Collection, &Item)> {
        self.collections
            .iter()
            .find_map(|c| c.items.iter().find(|i| i.id == id).map(|i| (c, i)))
    }

    fn item_at(&self, at: &str) -> Option<Uuid> {
        let id = parse_id(at.rsplit('/').next()?)?;
        let (c, i) = self.item(id)?;
        (item_path(c, i) == at).then_some(id)
    }

    fn next(&mut self, base: &str) -> String {
        self.serial += 1;
        format!("{base}{}", self.serial)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Default,
    Id(Uuid),
}

impl Key {
    fn of(c: &Collection) -> Key {
        match (c.default, c.id) {
            (false, Some(id)) => Key::Id(id),
            _ => Key::Default,
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn root(&self) -> Root {
        self.root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn ask_unlock(&self) {
        if let Ok(w) = self.asker.lock() {
            w.send(Ask::Unlock);
        }
    }

    async fn call(&self, call: Fdo) -> Result<Reply> {
        match self.worker.fdo(self.root(), call).await {
            Reply::Locked => Err(SecretError::IsLocked("the vault is locked".into())),
            Reply::Missing(e) => Err(SecretError::NoSuchObject(e)),
            Reply::Failed(e) => Err(SecretError::ZBus(zbus::Error::Failure(e))),
            other => Ok(other),
        }
    }

    fn require_open(&self) -> Result<()> {
        if self.state().open {
            Ok(())
        } else {
            Err(SecretError::IsLocked("the vault is locked".into()))
        }
    }

    fn search(&self, wanted: &HashMap<String, String>) -> Vec<OwnedObjectPath> {
        let st = self.state();
        if !st.open {
            return Vec::new();
        }
        st.collections
            .iter()
            .flat_map(|c| {
                c.items
                    .iter()
                    .filter(|i| matches(i, wanted))
                    .map(move |i| path(&item_path(c, i)))
            })
            .collect()
    }

    fn open_payload(&self, secret: &WireSecret, sender: &str) -> Result<Payload> {
        let st = self.state();
        let session = st
            .sessions
            .get(secret.session.as_str())
            .filter(|s| s.owner == sender)
            .ok_or_else(|| SecretError::NoSession("no such session".into()))?;
        let value = session
            .transport
            .open(&secret.parameters, &secret.value)
            .map_err(|e| SecretError::NotSupported(e.to_string()))?;
        fdo::check_text(&secret.content_type, "content type")
            .map_err(|e| SecretError::NotSupported(e.to_string()))?;
        Ok(Payload {
            value,
            content_type: secret.content_type.clone(),
        })
    }

    async fn secret_for(&self, id: Uuid, session: &str, sender: &str) -> Result<WireSecret> {
        let payload = match self.call(Fdo::Secret(id)).await? {
            Reply::Secret(p) => p,
            _ => return Err(SecretError::NoSuchObject("no such item".into())),
        };
        let st = self.state();
        let s = st
            .sessions
            .get(session)
            .filter(|s| s.owner == sender)
            .ok_or_else(|| SecretError::NoSession("no such session".into()))?;
        let sealed = s
            .transport
            .seal(&payload.value)
            .map_err(|e| SecretError::NotSupported(e.to_string()))?;
        Ok(WireSecret {
            session: path(session),
            parameters: sealed.parameters,
            value: sealed.value.to_vec(),
            content_type: payload.content_type,
        })
    }

    async fn wait_open(&self, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if self.state().open {
                return true;
            }
            async_io::Timer::after(POLL).await;
        }
        self.state().open
    }
}

struct PortalIface {
    shared: Arc<Shared>,
}

impl PortalIface {
    async fn from_frontend(conn: &Connection, hdr: &Header<'_>) -> bool {
        let Ok(bus) = zbus::fdo::DBusProxy::new(conn).await else {
            return false;
        };
        let Ok(name) = zbus::names::BusName::try_from(PORTAL_FRONTEND) else {
            return false;
        };
        let Ok(owner) = bus.get_name_owner(name).await else {
            return false;
        };
        hdr.sender().is_some_and(|s| s.as_str() == owner.as_str())
    }

    async fn app_key(&self, conn: &Connection, app_id: &str) -> Option<Zeroizing<Vec<u8>>> {
        let reply = self.shared.call(Fdo::AppKey(app_id.to_string())).await;
        refresh(conn, &self.shared).await;
        match reply {
            Ok(Reply::Secret(p)) => Some(p.value),
            _ => None,
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.Secret")]
impl PortalIface {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    async fn retrieve_secret(
        &self,
        _handle: OwnedObjectPath,
        app_id: &str,
        fd: zbus::zvariant::OwnedFd,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let done = |code| (code, HashMap::new());
        if app_id.is_empty() || app_id.len() > MAX_APP_ID || !Self::from_frontend(conn, &hdr).await
        {
            return done(PORTAL_FAILED);
        }
        if !self.shared.state().open {
            self.shared.ask_unlock();
            if !self.shared.wait_open(SEARCH_WAIT).await {
                return done(PORTAL_CANCELLED);
            }
        }
        let Some(key) = self.app_key(conn, app_id).await else {
            return done(PORTAL_FAILED);
        };
        let mut out = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
        match std::io::Write::write_all(&mut out, &key) {
            Ok(()) => done(PORTAL_DONE),
            Err(_) => done(PORTAL_FAILED),
        }
    }
}

fn sender_of(hdr: &Header<'_>) -> String {
    hdr.sender().map(ToString::to_string).unwrap_or_default()
}

fn text_property(props: &HashMap<String, OwnedValue>, key: &str) -> String {
    props
        .get(key)
        .and_then(|v| v.downcast_ref::<&str>().ok().map(str::to_string))
        .unwrap_or_default()
}

fn attributes_property(props: &HashMap<String, OwnedValue>) -> BTreeMap<String, String> {
    props
        .get(ATTRIBUTES_PROPERTY)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| HashMap::<String, String>::try_from(v).ok())
        .map(|m| m.into_iter().collect())
        .unwrap_or_default()
}

fn not_found() -> SecretError {
    SecretError::NoSuchObject("no such object".into())
}

fn limited<T>(list: &[T]) -> Result<()> {
    if list.len() > MAX_OBJECTS {
        return Err(SecretError::NotSupported(
            "too many objects in one call".into(),
        ));
    }
    Ok(())
}

struct ServiceIface {
    shared: Arc<Shared>,
}

#[interface(name = "org.freedesktop.Secret.Service")]
impl ServiceIface {
    async fn open_session(
        &self,
        algorithm: &str,
        input: Value<'_>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> Result<(Value<'static>, OwnedObjectPath)> {
        let owner = sender_of(&hdr);
        let bytes = match input {
            Value::Array(a) if a.len() <= MAX_KEY_BYTES => Zeroizing::new(
                Vec::<u8>::try_from(a).map_err(|e| SecretError::NotSupported(e.to_string()))?,
            ),
            _ => Zeroizing::new(Vec::new()),
        };
        let (transport, output) = Transport::negotiate(algorithm, &bytes)
            .map_err(|e| SecretError::NotSupported(e.to_string()))?;
        let at = {
            let mut st = self.shared.state();
            let mine = st.sessions.values().filter(|s| s.owner == owner).count();
            if st.sessions.len() >= MAX_SESSIONS || mine >= MAX_SESSIONS_PER_PEER {
                return Err(SecretError::NotSupported("too many open sessions".into()));
            }
            let at = st.next(SESSIONS);
            st.sessions.insert(at.clone(), Session { owner, transport });
            at
        };
        server
            .at(
                at.as_str(),
                SessionIface {
                    shared: self.shared.clone(),
                    at: at.clone(),
                },
            )
            .await?;
        let output = if algorithm == rot_vault::transport::PLAIN {
            Value::from("")
        } else {
            Value::from(output)
        };
        Ok((output, path(&at)))
    }

    async fn create_collection(
        &self,
        properties: HashMap<String, OwnedValue>,
        _alias: &str,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(OwnedObjectPath, OwnedObjectPath)> {
        self.shared.require_open()?;
        let label = text_property(&properties, COLLECTION_LABEL_PROPERTY);
        let id = match self.shared.call(Fdo::CreateCollection(label)).await? {
            Reply::Created(id) => id,
            _ => return Err(not_found()),
        };
        refresh(conn, &self.shared).await;
        let st = self.shared.state();
        let at = st
            .collection(Key::Id(id))
            .map(collection_path)
            .ok_or_else(not_found)?;
        Ok((path(&at), nothing()))
    }

    async fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
        let ask = self.shared.unlock_on_search && {
            let mut st = self.shared.state();
            let due = !st.open && st.asked.is_none_or(|t| t.elapsed() > ASK_AGAIN);
            if due {
                st.asked = Some(Instant::now());
            }
            due
        };
        if ask {
            self.shared.ask_unlock();
            self.shared.wait_open(SEARCH_WAIT).await;
        }
        Ok((self.shared.search(&attributes), Vec::new()))
    }

    async fn unlock(
        &self,
        objects: Vec<OwnedObjectPath>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> Result<(Vec<OwnedObjectPath>, OwnedObjectPath)> {
        limited(&objects)?;
        let owner = sender_of(&hdr);
        let at = {
            let mut st = self.shared.state();
            if st.open {
                return Ok((objects, nothing()));
            }
            let mine = st.prompts.values().filter(|p| p.owner == owner).count();
            if st.prompts.len() >= MAX_PROMPTS || mine >= MAX_PROMPTS_PER_PEER {
                return Err(SecretError::NotSupported("too many open prompts".into()));
            }
            let at = st.next(PROMPTS);
            st.prompts.insert(
                at.clone(),
                Prompt {
                    owner,
                    objects,
                    waiting: false,
                },
            );
            at
        };
        server
            .at(
                at.as_str(),
                PromptIface {
                    shared: self.shared.clone(),
                    at: at.clone(),
                },
            )
            .await?;
        Ok((Vec::new(), path(&at)))
    }

    async fn lock(
        &self,
        objects: Vec<OwnedObjectPath>,
    ) -> Result<(Vec<OwnedObjectPath>, OwnedObjectPath)> {
        limited(&objects)?;
        self.shared.worker.send(Req::Lock { forget: false });
        Ok((objects, nothing()))
    }

    async fn get_secrets(
        &self,
        items: Vec<OwnedObjectPath>,
        session: OwnedObjectPath,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<HashMap<OwnedObjectPath, WireSecret>> {
        limited(&items)?;
        self.shared.require_open()?;
        let sender = sender_of(&hdr);
        let mut out = HashMap::new();
        for item in items {
            let Some(id) = self.shared.state().item_at(item.as_str()) else {
                continue;
            };
            let secret = self
                .shared
                .secret_for(id, session.as_str(), &sender)
                .await?;
            out.insert(item, secret);
        }
        Ok(out)
    }

    async fn read_alias(&self, name: &str) -> OwnedObjectPath {
        if name == "default" || name == LOGIN {
            path(&format!("{COLLECTIONS}{LOGIN}"))
        } else {
            nothing()
        }
    }

    async fn set_alias(&self, name: &str, collection: OwnedObjectPath) -> Result<()> {
        let login = format!("{COLLECTIONS}{LOGIN}");
        if (name == "default" || name == LOGIN) && collection.as_str() == login {
            Ok(())
        } else {
            Err(SecretError::NotSupported(
                "only the login collection can be the default".into(),
            ))
        }
    }

    #[zbus(property)]
    async fn collections(&self) -> Vec<OwnedObjectPath> {
        self.shared
            .state()
            .collections
            .iter()
            .map(|c| path(&collection_path(c)))
            .collect()
    }

    #[zbus(signal)]
    async fn collection_created(
        emitter: &SignalEmitter<'_>,
        collection: ObjectPath<'_>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn collection_deleted(
        emitter: &SignalEmitter<'_>,
        collection: ObjectPath<'_>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn collection_changed(
        emitter: &SignalEmitter<'_>,
        collection: ObjectPath<'_>,
    ) -> zbus::Result<()>;
}

struct CollectionIface {
    shared: Arc<Shared>,
    key: Key,
}

impl CollectionIface {
    fn get<T>(&self, f: impl FnOnce(&Collection) -> T) -> Option<T> {
        self.shared.state().collection(self.key).map(f)
    }

    fn id(&self) -> Option<Uuid> {
        self.get(|c| c.id).flatten()
    }
}

#[interface(name = "org.freedesktop.Secret.Collection")]
impl CollectionIface {
    async fn delete(&self) -> Result<OwnedObjectPath> {
        self.shared.require_open()?;
        let id = match self.key {
            Key::Default => {
                return Err(SecretError::NotSupported(
                    "the login collection cannot be deleted".into(),
                ));
            }
            Key::Id(id) => id,
        };
        self.shared.call(Fdo::DeleteCollection(id)).await?;
        Ok(nothing())
    }

    async fn search_items(&self, attributes: HashMap<String, String>) -> Vec<OwnedObjectPath> {
        let st = self.shared.state();
        if !st.open {
            return Vec::new();
        }
        st.collection(self.key)
            .map(|c| {
                c.items
                    .iter()
                    .filter(|i| matches(i, &attributes))
                    .map(|i| path(&item_path(c, i)))
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn create_item(
        &self,
        properties: HashMap<String, OwnedValue>,
        secret: WireSecret,
        replace: bool,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(OwnedObjectPath, OwnedObjectPath)> {
        self.shared.require_open()?;
        if secret.value.len() > MAX_SECRET_BYTES + 32 {
            return Err(SecretError::NotSupported("the secret is too large".into()));
        }
        let payload = self.shared.open_payload(&secret, &sender_of(&hdr))?;
        let item = NewItem {
            label: text_property(&properties, LABEL_PROPERTY),
            attributes: attributes_property(&properties),
            payload,
            replace,
        };
        let collection = self.id();
        let id = match self
            .shared
            .call(Fdo::CreateItem { collection, item })
            .await?
        {
            Reply::Created(id) => id,
            _ => return Err(not_found()),
        };
        refresh(conn, &self.shared).await;
        let st = self.shared.state();
        let at = st
            .item(id)
            .map(|(c, i)| item_path(c, i))
            .ok_or_else(not_found)?;
        Ok((path(&at), nothing()))
    }

    #[zbus(property)]
    async fn items(&self) -> Vec<OwnedObjectPath> {
        let open = self.shared.state().open;
        if !open {
            return Vec::new();
        }
        self.get(|c| c.items.iter().map(|i| path(&item_path(c, i))).collect())
            .unwrap_or_default()
    }

    #[zbus(property)]
    async fn label(&self) -> String {
        self.get(|c| c.label.clone()).unwrap_or_default()
    }

    #[zbus(property)]
    async fn set_label(&mut self, label: String) -> zbus::fdo::Result<()> {
        let Key::Id(id) = self.key else {
            return Err(zbus::fdo::Error::NotSupported(
                "the login collection is named after its vault folder".into(),
            ));
        };
        match self
            .shared
            .worker
            .fdo(self.shared.root(), Fdo::RenameCollection(id, label))
            .await
        {
            Reply::Done => Ok(()),
            Reply::Locked => Err(zbus::fdo::Error::AccessDenied("the vault is locked".into())),
            Reply::Missing(e) => Err(zbus::fdo::Error::UnknownObject(e)),
            Reply::Failed(e) => Err(zbus::fdo::Error::Failed(e)),
            _ => Ok(()),
        }
    }

    #[zbus(property)]
    async fn locked(&self) -> bool {
        !self.shared.state().open
    }

    #[zbus(property)]
    async fn created(&self) -> u64 {
        self.get(|c| stamp(c.created)).unwrap_or(0)
    }

    #[zbus(property)]
    async fn modified(&self) -> u64 {
        self.get(|c| stamp(c.modified)).unwrap_or(0)
    }

    #[zbus(signal)]
    async fn item_created(emitter: &SignalEmitter<'_>, item: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_deleted(emitter: &SignalEmitter<'_>, item: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_changed(emitter: &SignalEmitter<'_>, item: ObjectPath<'_>) -> zbus::Result<()>;
}

struct ItemIface {
    shared: Arc<Shared>,
    id: Uuid,
}

impl ItemIface {
    fn get<T>(&self, f: impl FnOnce(&Item) -> T) -> Option<T> {
        self.shared.state().item(self.id).map(|(_, i)| f(i))
    }

    async fn change(&self, call: Fdo) -> zbus::fdo::Result<()> {
        match self.shared.worker.fdo(self.shared.root(), call).await {
            Reply::Locked => Err(zbus::fdo::Error::AccessDenied("the vault is locked".into())),
            Reply::Missing(e) => Err(zbus::fdo::Error::UnknownObject(e)),
            Reply::Failed(e) => Err(zbus::fdo::Error::Failed(e)),
            _ => Ok(()),
        }
    }
}

#[interface(name = "org.freedesktop.Secret.Item")]
impl ItemIface {
    async fn delete(&self) -> Result<OwnedObjectPath> {
        self.shared.require_open()?;
        self.shared.call(Fdo::DeleteItem(self.id)).await?;
        Ok(nothing())
    }

    async fn get_secret(
        &self,
        session: OwnedObjectPath,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<WireSecret> {
        self.shared.require_open()?;
        self.shared
            .secret_for(self.id, session.as_str(), &sender_of(&hdr))
            .await
    }

    async fn set_secret(&self, secret: WireSecret, #[zbus(header)] hdr: Header<'_>) -> Result<()> {
        self.shared.require_open()?;
        let payload = self.shared.open_payload(&secret, &sender_of(&hdr))?;
        self.shared.call(Fdo::SetSecret(self.id, payload)).await?;
        Ok(())
    }

    #[zbus(property)]
    async fn locked(&self) -> bool {
        !self.shared.state().open
    }

    #[zbus(property)]
    async fn attributes(&self) -> HashMap<String, String> {
        self.get(|i| i.attributes.clone().into_iter().collect())
            .unwrap_or_default()
    }

    #[zbus(property)]
    async fn set_attributes(
        &mut self,
        attributes: HashMap<String, String>,
    ) -> zbus::fdo::Result<()> {
        self.change(Fdo::SetAttributes(
            self.id,
            attributes.into_iter().collect(),
        ))
        .await
    }

    #[zbus(property)]
    async fn label(&self) -> String {
        self.get(|i| i.label.clone()).unwrap_or_default()
    }

    #[zbus(property)]
    async fn set_label(&mut self, label: String) -> zbus::fdo::Result<()> {
        self.change(Fdo::SetLabel(self.id, label)).await
    }

    #[zbus(property)]
    async fn created(&self) -> u64 {
        self.get(|i| stamp(i.created)).unwrap_or(0)
    }

    #[zbus(property)]
    async fn modified(&self) -> u64 {
        self.get(|i| stamp(i.modified)).unwrap_or(0)
    }
}

struct SessionIface {
    shared: Arc<Shared>,
    at: String,
}

#[interface(name = "org.freedesktop.Secret.Session")]
impl SessionIface {
    async fn close(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> Result<()> {
        let sender = sender_of(&hdr);
        let removed = {
            let mut st = self.shared.state();
            let mine = st.sessions.get(&self.at).is_some_and(|s| s.owner == sender);
            mine && st.sessions.remove(&self.at).is_some()
        };
        if !removed {
            return Err(SecretError::NoSession("no such session".into()));
        }
        server.remove::<SessionIface, _>(self.at.as_str()).await?;
        Ok(())
    }
}

struct PromptIface {
    shared: Arc<Shared>,
    at: String,
}

#[interface(name = "org.freedesktop.Secret.Prompt")]
impl PromptIface {
    async fn prompt(
        &self,
        _window_id: &str,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let sender = sender_of(&hdr);
        let open = {
            let mut st = self.shared.state();
            let open = st.open;
            let prompt = st
                .prompts
                .get_mut(&self.at)
                .filter(|p| p.owner == sender)
                .ok_or_else(not_found)?;
            prompt.waiting = true;
            open
        };
        if open {
            let (owned, shared) = (conn.clone(), self.shared.clone());
            conn.executor()
                .spawn(
                    async move {
                        async_io::Timer::after(Duration::from_millis(20)).await;
                        complete(&owned, &shared, Completion::Unlocked).await;
                    },
                    "secret-prompt",
                )
                .detach();
        } else {
            self.shared.ask_unlock();
        }
        Ok(())
    }

    async fn dismiss(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let sender = sender_of(&hdr);
        let prompt = {
            let mut st = self.shared.state();
            if st.prompts.get(&self.at).is_none_or(|p| p.owner != sender) {
                return Err(not_found());
            }
            st.prompts.remove(&self.at)
        };
        if let Some(p) = prompt {
            finish(conn, &self.at, true, p.objects).await;
        }
        Ok(())
    }

    #[zbus(signal)]
    async fn completed(
        emitter: &SignalEmitter<'_>,
        dismissed: bool,
        result: Value<'_>,
    ) -> zbus::Result<()>;
}

async fn finish(conn: &Connection, at: &str, dismissed: bool, objects: Vec<OwnedObjectPath>) {
    if let Ok(emitter) = SignalEmitter::new(conn, at.to_string()) {
        let result = if dismissed {
            Value::from(Vec::<OwnedObjectPath>::new())
        } else {
            Value::from(objects)
        };
        let _ = PromptIface::completed(&emitter, dismissed, result).await;
    }
    let _ = conn.object_server().remove::<PromptIface, _>(at).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Completion {
    Unlocked,
    Dismissed,
}

async fn complete(conn: &Connection, shared: &Shared, how: Completion) {
    let done: Vec<(String, Prompt)> = {
        let mut st = shared.state();
        let ready: Vec<String> = st
            .prompts
            .iter()
            .filter(|(_, p)| how == Completion::Unlocked || p.waiting)
            .map(|(k, _)| k.clone())
            .collect();
        ready
            .into_iter()
            .filter_map(|k| st.prompts.remove(&k).map(|p| (k, p)))
            .collect()
    };
    for (at, prompt) in done {
        finish(conn, &at, how == Completion::Dismissed, prompt.objects).await;
    }
}

#[derive(Clone, Copy)]
enum Signal<'a> {
    CollectionCreated(&'a str),
    CollectionDeleted(&'a str),
    CollectionChanged(&'a str),
    ItemCreated(&'a str),
    ItemDeleted(&'a str),
    ItemChanged(&'a str),
}

async fn emit(conn: &Connection, at: &str, signal: Signal<'_>) {
    let Ok(e) = SignalEmitter::new(conn, at.to_string()) else {
        return;
    };
    let object = |p: &str| ObjectPath::try_from(p.to_string()).ok();
    let sent = match signal {
        Signal::CollectionCreated(p) => match object(p) {
            Some(o) => ServiceIface::collection_created(&e, o).await,
            None => Ok(()),
        },
        Signal::CollectionDeleted(p) => match object(p) {
            Some(o) => ServiceIface::collection_deleted(&e, o).await,
            None => Ok(()),
        },
        Signal::CollectionChanged(p) => match object(p) {
            Some(o) => ServiceIface::collection_changed(&e, o).await,
            None => Ok(()),
        },
        Signal::ItemCreated(p) => match object(p) {
            Some(o) => CollectionIface::item_created(&e, o).await,
            None => Ok(()),
        },
        Signal::ItemDeleted(p) => match object(p) {
            Some(o) => CollectionIface::item_deleted(&e, o).await,
            None => Ok(()),
        },
        Signal::ItemChanged(p) => match object(p) {
            Some(o) => CollectionIface::item_changed(&e, o).await,
            None => Ok(()),
        },
    };
    drop(sent);
}

async fn register_collection(conn: &Connection, shared: &Arc<Shared>, c: &Collection) {
    let server = conn.object_server();
    let key = Key::of(c);
    let at = collection_path(c);
    let _ = server
        .at(
            at.as_str(),
            CollectionIface {
                shared: shared.clone(),
                key,
            },
        )
        .await;
    if c.default {
        let _ = server
            .at(
                DEFAULT_ALIAS,
                CollectionIface {
                    shared: shared.clone(),
                    key,
                },
            )
            .await;
    }
}

async fn unregister_collection(conn: &Connection, c: &Collection) {
    let server = conn.object_server();
    for i in &c.items {
        let _ = server
            .remove::<ItemIface, _>(item_path(c, i).as_str())
            .await;
    }
    let _ = server
        .remove::<CollectionIface, _>(collection_path(c).as_str())
        .await;
}

async fn register_item(conn: &Connection, shared: &Arc<Shared>, c: &Collection, i: &Item) {
    let _ = conn
        .object_server()
        .at(
            item_path(c, i).as_str(),
            ItemIface {
                shared: shared.clone(),
                id: i.id,
            },
        )
        .await;
}

async fn refresh(conn: &Connection, shared: &Arc<Shared>) {
    let _turn = shared.refreshing.lock().await;
    let root = shared.root();
    let open = shared.state().open;
    let fresh = if open {
        match shared.worker.fdo(root.clone(), Fdo::Snapshot).await {
            Reply::Snapshot(list) => list,
            Reply::Locked => locked_view(&root),
            _ => return,
        }
    } else {
        locked_view(&root)
    };
    let old = std::mem::replace(&mut shared.state().collections, fresh.clone());
    let path_of = |list: &[Collection]| -> HashMap<String, Collection> {
        list.iter()
            .map(|c| (collection_path(c), c.clone()))
            .collect()
    };
    let (before, after) = (path_of(&old), path_of(&fresh));
    let mut collections_changed = false;
    for (at, c) in &before {
        if !after.contains_key(at) {
            unregister_collection(conn, c).await;
            emit(conn, SERVICE, Signal::CollectionDeleted(at)).await;
            collections_changed = true;
        }
    }
    for (at, c) in &after {
        let previous = before.get(at);
        if previous.is_none() {
            register_collection(conn, shared, c).await;
            emit(conn, SERVICE, Signal::CollectionCreated(at)).await;
            collections_changed = true;
        }
        let old_items: HashMap<Uuid, &Item> = previous
            .map(|p| p.items.iter().map(|i| (i.id, i)).collect())
            .unwrap_or_default();
        let new_ids: Vec<Uuid> = c.items.iter().map(|i| i.id).collect();
        let mut changed = previous.is_some_and(|p| p.label != c.label);
        if let Some(p) = previous {
            for gone in p.items.iter().filter(|i| !new_ids.contains(&i.id)) {
                let item_at = item_path(p, gone);
                let _ = conn
                    .object_server()
                    .remove::<ItemIface, _>(item_at.as_str())
                    .await;
                emit(conn, at, Signal::ItemDeleted(&item_at)).await;
                changed = true;
            }
        }
        for item in &c.items {
            let item_at = item_path(c, item);
            match old_items.get(&item.id) {
                None => {
                    register_item(conn, shared, c, item).await;
                    emit(conn, at, Signal::ItemCreated(&item_at)).await;
                    changed = true;
                }
                Some(was) if *was != item => {
                    emit(conn, at, Signal::ItemChanged(&item_at)).await;
                    changed = true;
                }
                Some(_) => {}
            }
        }
        if changed {
            emit(conn, SERVICE, Signal::CollectionChanged(at)).await;
        }
    }
    if collections_changed
        && let Ok(iface) = conn
            .object_server()
            .interface::<_, ServiceIface>(SERVICE)
            .await
    {
        let _ = iface
            .get()
            .await
            .collections_changed(iface.signal_emitter())
            .await;
    }
}

async fn forget_peer(conn: &Connection, shared: &Shared, name: &str) {
    let (sessions, prompts) = {
        let mut st = shared.state();
        let mut sessions = Vec::new();
        st.sessions.retain(|k, s| {
            let keep = s.owner != name;
            if !keep {
                sessions.push(k.clone());
            }
            keep
        });
        let mut prompts = Vec::new();
        st.prompts.retain(|k, p| {
            let keep = p.owner != name;
            if !keep {
                prompts.push(k.clone());
            }
            keep
        });
        (sessions, prompts)
    };
    for at in sessions {
        let _ = conn
            .object_server()
            .remove::<SessionIface, _>(at.as_str())
            .await;
    }
    for at in prompts {
        let _ = conn
            .object_server()
            .remove::<PromptIface, _>(at.as_str())
            .await;
    }
}

async fn watch_peers(
    conn: Connection,
    shared: Arc<Shared>,
) -> std::result::Result<(), ServiceError> {
    let proxy = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut changes = proxy.receive_name_owner_changed().await?;
    while let Some(change) = changes.next().await {
        let Ok(args) = change.args() else { continue };
        if args.new_owner().is_none() {
            forget_peer(&conn, &shared, args.name().as_str()).await;
        }
    }
    Err(ServiceError::Stream(
        "the bus stopped reporting departed clients",
    ))
}

async fn follow(
    conn: Connection,
    shared: Arc<Shared>,
    events: async_channel::Receiver<Event>,
) -> std::result::Result<(), ServiceError> {
    refresh(&conn, &shared).await;
    while let Ok(event) = events.recv().await {
        match event {
            Event::Unlocked => {
                shared.state().open = true;
                refresh(&conn, &shared).await;
                complete(&conn, &shared, Completion::Unlocked).await;
            }
            Event::Locked => {
                shared.state().open = false;
                refresh(&conn, &shared).await;
            }
            Event::Changed => refresh(&conn, &shared).await,
            Event::Dismissed => complete(&conn, &shared, Completion::Dismissed).await,
            Event::Root(root) => {
                *shared
                    .root
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = root;
                refresh(&conn, &shared).await;
            }
        }
    }
    Ok(())
}

async fn serve(
    shared: Arc<Shared>,
    events: async_channel::Receiver<Event>,
) -> std::result::Result<(), ServiceError> {
    let conn = zbus::connection::Builder::session()
        .and_then(|b| {
            b.serve_at(
                SERVICE,
                ServiceIface {
                    shared: shared.clone(),
                },
            )
        })
        .and_then(|b| {
            b.serve_at(
                PORTAL,
                PortalIface {
                    shared: shared.clone(),
                },
            )
        })
        .and_then(|b| b.name(NAME))?
        .build()
        .await
        .map_err(|e| match e {
            zbus::Error::NameTaken => ServiceError::NameTaken(NAME),
            other => ServiceError::Bus(other),
        })?;
    future::or(
        follow(conn.clone(), shared.clone(), events),
        watch_peers(conn, shared),
    )
    .await
}

pub struct Options {
    pub root: Root,
    pub unlock_on_search: bool,
}

pub fn start(
    worker: Worker,
    asker: Waker,
    events: async_channel::Receiver<Event>,
    options: Options,
) {
    let shared = Arc::new(Shared {
        worker,
        asker: Mutex::new(asker),
        root: Mutex::new(options.root),
        unlock_on_search: options.unlock_on_search,
        state: Mutex::new(State::default()),
        refreshing: async_lock::Mutex::new(()),
    });
    let spawned = std::thread::Builder::new()
        .name("secrets-dbus".into())
        .spawn(move || {
            if let Err(e) = async_io::block_on(serve(shared, events)) {
                eprintln!("rot-secrets: Secret Service: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("rot-secrets: cannot start the Secret Service: {e}");
    }
}
