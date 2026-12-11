use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_lite::future;
use rot_desktop::abus::{self, supervise_bus};
use rot_desktop::nm_types::{Dict, number, text};
use rot_sys::secret::Secret;
use rot_ui::Waker;
use rot_vault::fdo::{Collection, NewItem, Payload, Root};
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};
use zeroize::Zeroizing;

use super::nm_prompt::{Close, Field, Request};
use super::{Ask, Fdo, Reply};
use crate::worker::Worker;

const NM: &str = "org.freedesktop.NetworkManager";
const MANAGER_PATH: &str = "/org/freedesktop/NetworkManager/AgentManager";
const MANAGER: &str = "org.freedesktop.NetworkManager.AgentManager";
const AGENT_PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const IDENTIFIER: &str = "org.rot.Secrets.NetworkAgent";
const GROUP: &str = "Network connections";
const SCHEMA: &str = "org.rot.NetworkManager";
const CAPABILITY_VPN_HINTS: u32 = 1;
const ALLOW_INTERACTION: u32 = 1;
const REQUEST_NEW: u32 = 2;
const AGENT_OWNED: u32 = 1;
const ASK_FOR: Duration = Duration::from_secs(110);
const UNLOCK_FOR: Duration = Duration::from_secs(60);
const UNLOCK_POLL: Duration = Duration::from_millis(500);
const MAX_FIELDS: usize = 8;
const MAX_TEXT: usize = 96;
const MAX_KEY: usize = 64;
const MAX_PENDING: usize = 8;
const PLAIN_KEYS: &[&str] = &["psk", "password", "private-key-password", "leap-password"];

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.NetworkManager.SecretAgent")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotAuthorized(String),
    NoSecrets(String),
    UserCanceled(String),
    AgentCanceled(String),
    InternalError(String),
}

impl AgentError {
    fn not_nm() -> AgentError {
        AgentError::NotAuthorized("only NetworkManager may ask for network secrets".into())
    }

    fn none() -> AgentError {
        AgentError::NoSecrets("no secrets are available for this connection".into())
    }

    fn locked() -> AgentError {
        AgentError::NoSecrets(
            "the vault is locked; unlock Secrets and connect again".into(),
        )
    }

    fn cancelled() -> AgentError {
        AgentError::UserCanceled("the sign-in was cancelled".into())
    }
}

struct Shared {
    worker: Worker,
    asker: Waker,
    pending: std::sync::Mutex<Vec<(u64, String, String)>>,
    cancelled: std::sync::Mutex<Vec<u64>>,
    owner: std::sync::Mutex<Option<String>>,
}

struct Agent {
    shared: Arc<Shared>,
}

static REQUESTS: AtomicU64 = AtomicU64::new(1);

fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn label_for(key: &str) -> String {
    match key {
        "psk" => "Wi-Fi password".into(),
        "password" | "leap-password" => "Password".into(),
        "private-key-password" | "cert-pass" => "Private key password".into(),
        "Auth" | "otp" | "challenge" => "One-time code".into(),
        other => clean(other, MAX_KEY),
    }
}

fn vpn_data(connection: &Dict) -> HashMap<String, String> {
    connection
        .get("vpn")
        .and_then(|v| v.get("data"))
        .and_then(|d| HashMap::<String, String>::try_from(d.try_clone().ok()?).ok())
        .unwrap_or_default()
}

fn flags_of(connection: &Dict, setting: &str, key: &str) -> u32 {
    let flag_key = format!("{key}-flags");
    if setting == "vpn" {
        vpn_data(connection)
            .get(&flag_key)
            .and_then(|f| f.parse().ok())
            .unwrap_or(0)
    } else {
        connection
            .get(setting)
            .and_then(|s| number::<u32>(s, &flag_key))
            .unwrap_or(0)
    }
}

fn agent_owned(connection: &Dict, setting: &str, key: &str) -> bool {
    flags_of(connection, setting, key) & AGENT_OWNED != 0
}

struct Plan {
    setting: String,
    keys: Vec<String>,
    message: Option<String>,
    uuid: String,
    id: String,
    title: String,
}

fn plan(connection: &Dict, setting: &str, hints: &[String]) -> Result<Plan, AgentError> {
    let head = connection.get("connection").ok_or_else(AgentError::none)?;
    let uuid = clean(&text(head, "uuid").ok_or_else(AgentError::none)?, MAX_KEY);
    let id = clean(&text(head, "id").unwrap_or_default(), MAX_TEXT);
    let mut message = None;
    let mut keys: Vec<String> = Vec::new();
    for h in hints.iter().take(MAX_FIELDS * 2) {
        if let Some(m) = h.strip_prefix("x-vpn-message:") {
            message = Some(clean(m, MAX_TEXT * 4));
        } else if !h.starts_with("x-") {
            let k = clean(h, MAX_KEY);
            if !k.is_empty() && !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    if keys.is_empty() {
        keys = match setting {
            "802-11-wireless-security" => vec!["psk".into()],
            "802-1x" => {
                let eap = connection
                    .get("802-1x")
                    .and_then(|s| s.get("eap"))
                    .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
                    .unwrap_or_default();
                if eap.iter().any(|e| e == "tls") {
                    vec!["private-key-password".into()]
                } else {
                    vec!["password".into()]
                }
            }
            "vpn" => vec!["password".into()],
            "wireguard" => vec!["private-key".into()],
            _ => return Err(AgentError::none()),
        };
    }
    keys.truncate(MAX_FIELDS);
    Ok(Plan {
        setting: clean(setting, MAX_KEY),
        keys,
        message,
        uuid,
        title: if id.is_empty() {
            "Network sign-in".into()
        } else {
            format!("Sign in to {id}")
        },
        id,
    })
}

fn root_for(id: &str) -> Option<Root> {
    let name: String = clean(id, MAX_TEXT)
        .replace('\\', "\\\\")
        .replace('/', "\\/");
    let name = if name.trim().is_empty() {
        "Unnamed".to_string()
    } else {
        name
    };
    Root::parse(&format!("{GROUP}/{name}"))
}

fn attributes(uuid: &str, setting: &str, key: &str) -> std::collections::BTreeMap<String, String> {
    std::collections::BTreeMap::from([
        ("xdg:schema".to_string(), SCHEMA.to_string()),
        ("connection".to_string(), uuid.to_string()),
        ("setting".to_string(), setting.to_string()),
        ("key".to_string(), key.to_string()),
    ])
}

type Reply2 = HashMap<String, HashMap<String, OwnedValue>>;

impl Shared {
    fn require_network_manager(&self, header: &Header<'_>) -> Result<(), AgentError> {
        let owner = self
            .owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match (header.sender(), owner.as_deref()) {
            (Some(sender), Some(owner)) if sender.as_str() == owner => Ok(()),
            _ => Err(AgentError::not_nm()),
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<(u64, String, String)>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn was_cancelled(&self, id: u64) -> bool {
        let mut c = self
            .cancelled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = c.len();
        c.retain(|x| *x != id);
        c.len() != before
    }

    async fn vault_open(&self) -> bool {
        !matches!(
            self.worker.fdo(Root::default(), Fdo::Snapshot).await,
            Reply::Locked
        )
    }

    async fn ensure_unlocked(&self) -> Result<(), AgentError> {
        if self.vault_open().await {
            return Ok(());
        }
        self.asker.send(Ask::Unlock);
        let mut waited = Duration::ZERO;
        while waited < UNLOCK_FOR {
            abus::sleep(UNLOCK_POLL).await;
            waited += UNLOCK_POLL;
            if self.vault_open().await {
                return Ok(());
            }
        }
        Err(AgentError::locked())
    }

    async fn stored(&self, root: &Root, uuid: &str, setting: &str, key: &str) -> Option<Secret> {
        let Reply::Snapshot(collections) = self.worker.fdo(root.clone(), Fdo::Snapshot).await
        else {
            return None;
        };
        let wanted = attributes(uuid, setting, key);
        let id = collections
            .into_iter()
            .flat_map(|c: Collection| c.items)
            .find(|i| i.attributes == wanted)?
            .id;
        match self.worker.fdo(root.clone(), Fdo::Secret(id)).await {
            Reply::Secret(p) => Secret::from_utf8(p.value.to_vec()),
            _ => None,
        }
    }

    async fn keep(
        &self,
        root: &Root,
        uuid: &str,
        setting: &str,
        key: &str,
        value: &Secret,
    ) -> Result<(), AgentError> {
        let item = NewItem {
            label: key.to_string(),
            attributes: attributes(uuid, setting, key),
            payload: Payload {
                value: Zeroizing::new(value.expose().as_bytes().to_vec()),
                content_type: "text/plain".into(),
            },
            replace: true,
        };
        match self
            .worker
            .fdo(
                root.clone(),
                Fdo::CreateItem {
                    collection: None,
                    item,
                },
            )
            .await
        {
            Reply::Created(_) => Ok(()),
            Reply::Locked => Err(AgentError::locked()),
            _ => Err(AgentError::InternalError(
                "the vault could not store the secret".into(),
            )),
        }
    }

    async fn forget(&self, root: &Root, uuid: &str) {
        let Reply::Snapshot(collections) = self.worker.fdo(root.clone(), Fdo::Snapshot).await
        else {
            return;
        };
        let ids: Vec<_> = collections
            .into_iter()
            .flat_map(|c| c.items)
            .filter(|i| {
                i.attributes.get("xdg:schema").map(String::as_str) == Some(SCHEMA)
                    && i.attributes.get("connection").map(String::as_str) == Some(uuid)
            })
            .map(|i| i.id)
            .collect();
        for id in ids {
            self.worker.fdo(root.clone(), Fdo::DeleteItem(id)).await;
        }
    }

    async fn secrets(
        &self,
        connection: Dict,
        path: &str,
        setting: &str,
        hints: Vec<String>,
        flags: u32,
    ) -> Result<Reply2, AgentError> {
        let plan = plan(&connection, setting, &hints)?;
        let owned = plan
            .keys
            .iter()
            .any(|k| agent_owned(&connection, &plan.setting, k));
        let root = root_for(&plan.id);
        let mut found: Vec<(String, Secret)> = Vec::new();
        if owned {
            self.ensure_unlocked().await?;
            if flags & REQUEST_NEW == 0
                && let Some(root) = &root
            {
                for k in &plan.keys {
                    if let Some(s) = self.stored(root, &plan.uuid, &plan.setting, k).await {
                        found.push((k.clone(), s));
                    }
                }
            }
        }
        if found.len() < plan.keys.len() {
            if flags & ALLOW_INTERACTION == 0 {
                return Err(AgentError::none());
            }
            found = self.ask(&plan, path, owned, root.as_ref()).await?;
        }
        Ok(shape(&plan.setting, &found))
    }

    async fn ask(
        &self,
        plan: &Plan,
        path: &str,
        can_save: bool,
        root: Option<&Root>,
    ) -> Result<Vec<(String, Secret)>, AgentError> {
        let id = REQUESTS.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = self.pending();
            if pending.len() >= MAX_PENDING {
                return Err(AgentError::none());
            }
            pending.push((id, path.to_string(), plan.setting.clone()));
        }
        let (reply, answer) = async_channel::bounded(1);
        let request = Request {
            id,
            title: plan.title.clone(),
            text: plan
                .message
                .clone()
                .unwrap_or_else(|| "Enter what this network asks for.".into()),
            fields: plan
                .keys
                .iter()
                .map(|k| Field {
                    key: k.clone(),
                    label: label_for(k),
                })
                .collect(),
            can_save: can_save && root.is_some(),
            reply,
        };
        let result = if self.asker.send(request) {
            future::or(async { answer.recv().await.ok().flatten() }, async {
                abus::sleep(ASK_FOR).await;
                None
            })
            .await
        } else {
            None
        };
        self.pending().retain(|p| p.0 != id);
        self.asker.send(Close(id));
        let by_nm = self.was_cancelled(id);
        let answer = match result {
            Some(a) if !a.values.is_empty() => a,
            _ if by_nm => return Err(AgentError::AgentCanceled("NetworkManager cancelled the request".into())),
            _ => return Err(AgentError::cancelled()),
        };
        if answer.save
            && let Some(root) = root
        {
            for (k, v) in &answer.values {
                self.keep(root, &plan.uuid, &plan.setting, k, v).await?;
            }
        }
        Ok(answer.values)
    }
}

fn shape(setting: &str, found: &[(String, Secret)]) -> Reply2 {
    if setting == "vpn" {
        let map: HashMap<String, String> = found
            .iter()
            .map(|(k, v)| (k.clone(), v.expose().to_string()))
            .collect();
        let value = Value::from(map).try_into().ok();
        return HashMap::from([(
            setting.to_string(),
            value
                .map(|v: OwnedValue| HashMap::from([("secrets".to_string(), v)]))
                .unwrap_or_default(),
        )]);
    }
    HashMap::from([(
        setting.to_string(),
        found
            .iter()
            .filter_map(|(k, v)| {
                Some((
                    k.clone(),
                    Value::from(v.expose().to_string()).try_into().ok()?,
                ))
            })
            .collect(),
    )])
}

fn offered(connection: &Dict) -> Vec<(String, String, Secret)> {
    let mut out = Vec::new();
    for (setting, values) in connection {
        let setting = clean(setting, MAX_KEY);
        if setting == "vpn" {
            let secrets = values
                .get("secrets")
                .and_then(|s| HashMap::<String, String>::try_from(s.try_clone().ok()?).ok())
                .unwrap_or_default();
            for (k, v) in secrets.into_iter().take(MAX_FIELDS) {
                if !v.is_empty() && agent_owned(connection, "vpn", &k) {
                    out.push((setting.clone(), clean(&k, MAX_KEY), Secret::new(v)));
                }
            }
            continue;
        }
        let keys: &[&str] = if setting == "wireguard" {
            &["private-key"]
        } else {
            PLAIN_KEYS
        };
        for key in keys {
            if let Some(v) = text(values, key).filter(|v| !v.is_empty())
                && agent_owned(connection, &setting, key)
            {
                out.push((setting.clone(), (*key).to_string(), Secret::new(v)));
            }
        }
    }
    out
}

#[interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Agent {
    async fn get_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Dict,
        connection_path: OwnedObjectPath,
        setting_name: String,
        hints: Vec<String>,
        flags: u32,
    ) -> Result<Reply2, AgentError> {
        self.shared.require_network_manager(&header)?;
        self.shared
            .secrets(connection, connection_path.as_str(), &setting_name, hints, flags)
            .await
    }

    async fn cancel_get_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection_path: OwnedObjectPath,
        setting_name: String,
    ) -> Result<(), AgentError> {
        self.shared.require_network_manager(&header)?;
        let ids: Vec<u64> = self
            .shared
            .pending()
            .iter()
            .filter(|p| p.1 == connection_path.as_str() && p.2 == setting_name)
            .map(|p| p.0)
            .collect();
        for id in ids {
            self.shared
                .cancelled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(id);
            self.shared.asker.send(Close(id));
        }
        Ok(())
    }

    async fn save_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Dict,
        _connection_path: OwnedObjectPath,
    ) -> Result<(), AgentError> {
        self.shared.require_network_manager(&header)?;
        let wanted = offered(&connection);
        if wanted.is_empty() {
            return Ok(());
        }
        let head = connection.get("connection").ok_or_else(AgentError::none)?;
        let uuid = clean(&text(head, "uuid").ok_or_else(AgentError::none)?, MAX_KEY);
        let root = root_for(&text(head, "id").unwrap_or_default())
            .ok_or_else(|| AgentError::InternalError("the connection has no usable name".into()))?;
        if !self.shared.vault_open().await {
            return Err(AgentError::locked());
        }
        for (setting, key, value) in &wanted {
            self.shared.keep(&root, &uuid, setting, key, value).await?;
        }
        Ok(())
    }

    async fn delete_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Dict,
        _connection_path: OwnedObjectPath,
    ) -> Result<(), AgentError> {
        self.shared.require_network_manager(&header)?;
        let head = connection.get("connection").ok_or_else(AgentError::none)?;
        if let (Some(uuid), Some(root)) = (
            text(head, "uuid").map(|u| clean(&u, MAX_KEY)),
            root_for(&text(head, "id").unwrap_or_default()),
        ) {
            if !self.shared.vault_open().await {
                return Err(AgentError::locked());
            }
            self.shared.forget(&root, &uuid).await;
        }
        Ok(())
    }
}

async fn register(conn: &Connection) -> Result<(), String> {
    let manager = abus::uncached(conn, NM, MANAGER_PATH, MANAGER)
        .await
        .map_err(|e| e.to_string())?;
    manager
        .call::<_, _, ()>(
            "RegisterWithCapabilities",
            &(IDENTIFIER, CAPABILITY_VPN_HINTS),
        )
        .await
        .map_err(|e| format!("registering the network secret agent: {e}"))
}

async fn serve(conn: Connection, shared: Arc<Shared>) -> Result<(), String> {
    let dbus = zbus::fdo::DBusProxy::new(&conn)
        .await
        .map_err(|e| e.to_string())?;
    let (mut owned, mut events) = abus::owner_events(&dbus, NM)
        .await
        .map_err(|e| e.to_string())?;
    loop {
        let unique = if owned {
            dbus.get_name_owner(NM.try_into().map_err(|e| format!("{e}"))?)
                .await
                .ok()
                .map(|o| o.to_string())
        } else {
            None
        };
        *shared
            .owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = unique;
        if owned {
            register(&conn).await?;
        }
        match futures_lite::StreamExt::next(&mut events).await {
            Some(abus::Ev::Owner(up)) => owned = up,
            Some(abus::Ev::Changed) => {}
            None => return Err("the NetworkManager owner stream ended".into()),
        }
    }
}

pub fn start(worker: Worker, asker: Waker) {
    let shared = Arc::new(Shared {
        worker,
        asker,
        pending: std::sync::Mutex::new(Vec::new()),
        cancelled: std::sync::Mutex::new(Vec::new()),
        owner: std::sync::Mutex::new(None),
    });
    let spawned = std::thread::Builder::new()
        .name("secrets-nm-agent".into())
        .spawn(move || {
            async_io::block_on(supervise_bus(
                "rot-secrets",
                "network secret agent",
                true,
                {
                    let shared = shared.clone();
                    move |b| {
                        b.serve_at(
                            AGENT_PATH,
                            Agent {
                                shared: shared.clone(),
                            },
                        )
                    }
                },
                |_| true,
                move |conn| serve(conn, shared.clone()),
            ));
        });
    if let Err(e) = spawned {
        eprintln!("rot-secrets: cannot start the network secret agent: {e}");
    }
}
