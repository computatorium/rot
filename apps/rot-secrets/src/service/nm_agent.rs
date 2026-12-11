use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_lite::future;
use rot_desktop::abus::{self, supervise_bus};
use rot_sys::secret::Secret;
use rot_ui::Waker;
use rot_vault::fdo::{Collection, NewItem, Payload, Root};
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};
use zeroize::Zeroizing;

use super::nm_prompt::{Close, Field, Request};
use super::{Fdo, Reply};
use crate::worker::Worker;

const NM: &str = "org.freedesktop.NetworkManager";
const MANAGER_PATH: &str = "/org/freedesktop/NetworkManager/AgentManager";
const MANAGER: &str = "org.freedesktop.NetworkManager.AgentManager";
const AGENT_PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const IDENTIFIER: &str = "org.rot.Secrets.NetworkAgent";
const NO_SECRETS: &str = "org.freedesktop.NetworkManager.SecretAgent.Error";
const SCHEMA: &str = "org.rot.NetworkManager";
const CAPABILITY_VPN_HINTS: u32 = 1;
const ALLOW_INTERACTION: u32 = 1;
const REQUEST_NEW: u32 = 2;
const ASK_FOR: Duration = Duration::from_secs(110);
const MAX_FIELDS: usize = 8;
const MAX_TEXT: usize = 96;
const MAX_KEY: usize = 64;
const MAX_PENDING: usize = 8;

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

static REQUESTS: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, thiserror::Error)]
enum AgentError {
    #[error("only NetworkManager may ask for network secrets")]
    NotNetworkManager,
    #[error("no secrets are available for this connection")]
    NoSecrets,
    #[error("the sign-in was cancelled")]
    Cancelled,
    #[error("too many sign-ins are waiting")]
    Busy,
}

impl From<AgentError> for zbus::fdo::Error {
    fn from(e: AgentError) -> Self {
        zbus::fdo::Error::Failed(format!("{NO_SECRETS}: {e}"))
    }
}

struct Shared {
    worker: Worker,
    asker: Waker,
    root: Root,
    pending: std::sync::Mutex<Vec<(u64, String, String)>>,
    owner: std::sync::Mutex<Option<String>>,
}

struct Agent {
    shared: Arc<Shared>,
}

fn clean(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

fn text(v: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    String::try_from(v.get(key)?.try_clone().ok()?).ok()
}

fn label_for(key: &str) -> String {
    match key {
        "psk" => "Wi-Fi password".into(),
        "wep-key0" | "wep-key1" | "wep-key2" | "wep-key3" => "WEP key".into(),
        "leap-password" | "password" => "Password".into(),
        "private-key-password" => "Private key password".into(),
        "Auth" | "otp" | "challenge" => "One-time code".into(),
        other => clean(other, MAX_KEY),
    }
}

struct Plan {
    setting: String,
    keys: Vec<String>,
    message: Option<String>,
    uuid: String,
    title: String,
}

fn plan(connection: &Settings, setting: &str, hints: &[String]) -> Result<Plan, AgentError> {
    let head = connection.get("connection").ok_or(AgentError::NoSecrets)?;
    let uuid = clean(&text(head, "uuid").ok_or(AgentError::NoSecrets)?, MAX_KEY);
    let id = clean(&text(head, "id").unwrap_or_default(), MAX_TEXT);
    let mut message = None;
    let mut keys: Vec<String> = Vec::new();
    for h in hints.iter().take(MAX_FIELDS * 2) {
        if let Some(m) = h.strip_prefix("x-vpn-message:") {
            message = Some(clean(m, MAX_TEXT * 4));
        } else if let Some(k) = h.strip_prefix("x-dynamic-challenge:") {
            keys.push(clean(k.split(':').next().unwrap_or("otp"), MAX_KEY));
        } else if !h.starts_with("x-") {
            keys.push(clean(h, MAX_KEY));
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
            _ => return Err(AgentError::NoSecrets),
        };
    }
    keys.truncate(MAX_FIELDS);
    keys.dedup();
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
    })
}

fn attributes(uuid: &str, setting: &str, key: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("xdg:schema".to_string(), SCHEMA.to_string()),
        ("connection".to_string(), uuid.to_string()),
        ("setting".to_string(), setting.to_string()),
        ("key".to_string(), key.to_string()),
    ])
}

impl Shared {
    async fn stored(&self, uuid: &str, setting: &str, key: &str) -> Option<Secret> {
        let Reply::Snapshot(collections) = self.worker.fdo(self.root.clone(), Fdo::Snapshot).await
        else {
            return None;
        };
        let wanted = attributes(uuid, setting, key);
        let id = collections
            .into_iter()
            .flat_map(|c: Collection| c.items)
            .find(|i| i.attributes == wanted)?
            .id;
        match self.worker.fdo(self.root.clone(), Fdo::Secret(id)).await {
            Reply::Secret(p) => Secret::from_utf8(p.value.to_vec()),
            _ => None,
        }
    }

    async fn keep(&self, plan_uuid: &str, setting: &str, key: &str, value: &Secret) -> bool {
        let item = NewItem {
            label: format!("Network secret {key}"),
            attributes: attributes(plan_uuid, setting, key),
            payload: Payload {
                value: Zeroizing::new(value.expose().as_bytes().to_vec()),
                content_type: "text/plain".into(),
            },
            replace: true,
        };
        matches!(
            self.worker
                .fdo(
                    self.root.clone(),
                    Fdo::CreateItem {
                        collection: None,
                        item
                    }
                )
                .await,
            Reply::Created(_)
        )
    }

    async fn forget(&self, uuid: &str) {
        let Reply::Snapshot(collections) = self.worker.fdo(self.root.clone(), Fdo::Snapshot).await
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
            self.worker.fdo(self.root.clone(), Fdo::DeleteItem(id)).await;
        }
    }

    async fn vault_open(&self) -> bool {
        matches!(
            self.worker.fdo(self.root.clone(), Fdo::Snapshot).await,
            Reply::Snapshot(_)
        )
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<(u64, String, String)>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn secrets(
        &self,
        connection: Settings,
        path: &str,
        setting: &str,
        hints: Vec<String>,
        flags: u32,
    ) -> Result<HashMap<String, HashMap<String, OwnedValue>>, AgentError> {
        let plan = plan(&connection, setting, &hints)?;
        let mut found: Vec<(String, Secret)> = Vec::new();
        if flags & REQUEST_NEW == 0 {
            for k in &plan.keys {
                if let Some(s) = self.stored(&plan.uuid, &plan.setting, k).await {
                    found.push((k.clone(), s));
                }
            }
        }
        if found.len() < plan.keys.len() {
            if flags & ALLOW_INTERACTION == 0 {
                return Err(AgentError::NoSecrets);
            }
            found = self.ask(&plan, path).await?;
        }
        let mut out = HashMap::new();
        let value: OwnedValue = if plan.setting == "vpn" {
            let map: HashMap<String, String> = found
                .iter()
                .map(|(k, v)| (k.clone(), v.expose().to_string()))
                .collect();
            Value::from(map).try_into().map_err(|_| AgentError::NoSecrets)?
        } else {
            return Ok(HashMap::from([(
                plan.setting.clone(),
                found
                    .iter()
                    .filter_map(|(k, v)| {
                        Some((
                            k.clone(),
                            Value::from(v.expose().to_string()).try_into().ok()?,
                        ))
                    })
                    .collect(),
            )]));
        };
        out.insert(
            plan.setting.clone(),
            HashMap::from([("secrets".to_string(), value)]),
        );
        Ok(out)
    }

    async fn ask(&self, plan: &Plan, path: &str) -> Result<Vec<(String, Secret)>, AgentError> {
        let id = REQUESTS.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = self.pending();
            if pending.len() >= MAX_PENDING {
                return Err(AgentError::Busy);
            }
            pending.push((id, path.to_string(), plan.setting.clone()));
        }
        let (reply, answer) = async_channel::bounded(1);
        let can_save = self.vault_open().await;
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
            can_save,
            reply,
        };
        let sent = self.asker.send(request);
        let result = if sent {
            future::or(
                async { answer.recv().await.ok().flatten() },
                async {
                    abus::sleep(ASK_FOR).await;
                    None
                },
            )
            .await
        } else {
            None
        };
        self.pending().retain(|p| p.0 != id);
        self.asker.send(Close(id));
        let answer = result.ok_or(AgentError::Cancelled)?;
        if answer.values.is_empty() {
            return Err(AgentError::Cancelled);
        }
        if answer.save && can_save {
            for (k, v) in &answer.values {
                self.keep(&plan.uuid, &plan.setting, k, v).await;
            }
        }
        Ok(answer.values)
    }
}

impl Shared {
    fn require_network_manager(&self, header: &Header<'_>) -> Result<(), AgentError> {
        let owner = self
            .owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match (header.sender(), owner.as_deref()) {
            (Some(sender), Some(owner)) if sender.as_str() == owner => Ok(()),
            _ => Err(AgentError::NotNetworkManager),
        }
    }
}

#[interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Agent {
    async fn get_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Settings,
        connection_path: OwnedObjectPath,
        setting_name: String,
        hints: Vec<String>,
        flags: u32,
    ) -> zbus::fdo::Result<HashMap<String, HashMap<String, OwnedValue>>> {
        self.shared.require_network_manager(&header)?;
        Ok(self
            .shared
            .secrets(connection, connection_path.as_str(), &setting_name, hints, flags)
            .await?)
    }

    async fn cancel_get_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection_path: OwnedObjectPath,
        setting_name: String,
    ) -> zbus::fdo::Result<()> {
        self.shared.require_network_manager(&header)?;
        let ids: Vec<u64> = self
            .shared
            .pending()
            .iter()
            .filter(|p| p.1 == connection_path.as_str() && p.2 == setting_name)
            .map(|p| p.0)
            .collect();
        for id in ids {
            self.shared.asker.send(Close(id));
        }
        Ok(())
    }

    async fn save_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Settings,
        _connection_path: OwnedObjectPath,
    ) -> zbus::fdo::Result<()> {
        self.shared.require_network_manager(&header)?;
        let Some(uuid) = connection
            .get("connection")
            .and_then(|h| text(h, "uuid"))
            .map(|u| clean(&u, MAX_KEY))
        else {
            return Ok(());
        };
        for (setting, values) in &connection {
            for key in ["psk", "wep-key0", "password", "private-key-password", "leap-password"] {
                if let Some(v) = text(values, key).filter(|v| !v.is_empty()) {
                    self.shared
                        .keep(&uuid, &clean(setting, MAX_KEY), key, &Secret::new(v))
                        .await;
                }
            }
        }
        Ok(())
    }

    async fn delete_secrets(
        &self,
        #[zbus(header)] header: Header<'_>,
        connection: Settings,
        _connection_path: OwnedObjectPath,
    ) -> zbus::fdo::Result<()> {
        self.shared.require_network_manager(&header)?;
        if let Some(uuid) = connection.get("connection").and_then(|h| text(h, "uuid")) {
            self.shared.forget(&clean(&uuid, MAX_KEY)).await;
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

pub fn start(worker: Worker, asker: Waker, root: Root) {
    let shared = Arc::new(Shared {
        worker,
        asker,
        root,
        pending: std::sync::Mutex::new(Vec::new()),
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
                    move |b| b.serve_at(AGENT_PATH, Agent { shared: shared.clone() })
                },
                |_| true,
                move |conn| serve(conn, shared.clone()),
            ));
        });
    if let Err(e) = spawned {
        eprintln!("rot-secrets: cannot start the network secret agent: {e}");
    }
}
