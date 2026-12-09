//! The Secret Service (`org.freedesktop.secrets`: gnome-keyring, KeePassXC
//! and others): a thin async client for programs that keep a password
//! (Calendar's account credentials) and for the Secrets application.
//!
//! Built on the `secret-service` crate (zbus 5, the same zbus as the rest
//! of the workspace; RustCrypto for the Diffie-Hellman session, no
//! OpenSSL). It runs on a connection from [`crate::abus`], so the whole
//! program's D-Bus work stays on the one thread that drives that
//! connection (the futures here only make progress while
//! [`crate::abus::supervise_bus`] or [`crate::abus::drive`] runs). Values
//! are transported encrypted; they live in memory only as
//! [`rot_sys::secret::Secret`], which never prints and wipes itself.
//!
//! Prompts (unlock, new keyring) are completed with `Prompt.Prompt("")`
//! and awaited: the provider shows its own dialog, a dismissed one is
//! [`SecretsError::Dismissed`].
//!
//! Object paths cross this API as strings (`/org/freedesktop/secrets/…`).

use std::collections::{BTreeMap, HashMap};

use futures_lite::StreamExt;
use rot_sys::secret::Secret;
use secret_service::{Collection, EncryptionType, Item, SecretService};
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{Connection, MatchRule};

use crate::abus::{self, EvStream};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";

/// The attribute that names an item's kind (`org.freedesktop.Secret.Generic`,
/// `org.gnome.keyring.NetworkPassword`, …).
pub const SCHEMA_ATTRIBUTE: &str = "xdg:schema";

/// Why a Secret Service call failed.
#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    /// No provider owns `org.freedesktop.secrets` (or no bus).
    #[error(
        "no Secret Service provider is running; install gnome-keyring (or enable KeePassXC's Secret Service integration) and log in again"
    )]
    NoProvider,
    /// The provider's prompt was dismissed.
    #[error("cancelled")]
    Dismissed,
    /// The keyring is locked; unlock it first.
    #[error("the keyring is locked")]
    Locked,
    /// The object does not exist (any more).
    #[error("not found")]
    NotFound,
    /// The secret is not text.
    #[error("the secret is not valid UTF-8 text")]
    NotText,
    #[error("Secret Service: {0}")]
    Bus(String),
}

pub type Result<T> = std::result::Result<T, SecretsError>;

fn is_missing_service(name: &str) -> bool {
    matches!(
        name,
        "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.NoServer"
    )
}

fn from_bus(e: &zbus::Error) -> SecretsError {
    match e {
        zbus::Error::MethodError(name, ..) if is_missing_service(name.as_str()) => {
            SecretsError::NoProvider
        }
        zbus::Error::MethodError(name, ..)
            if name.as_str() == "org.freedesktop.DBus.Error.UnknownObject" =>
        {
            SecretsError::NotFound
        }
        zbus::Error::FDO(f) => match &**f {
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => {
                SecretsError::NoProvider
            }
            zbus::fdo::Error::UnknownObject(_) => SecretsError::NotFound,
            other => SecretsError::Bus(other.to_string()),
        },
        other => SecretsError::Bus(other.to_string()),
    }
}

impl From<secret_service::Error> for SecretsError {
    fn from(e: secret_service::Error) -> Self {
        use secret_service::Error as E;
        match e {
            E::Unavailable => SecretsError::NoProvider,
            E::Prompt => SecretsError::Dismissed,
            E::Locked => SecretsError::Locked,
            E::NoResult => SecretsError::NotFound,
            E::Zbus(e) => from_bus(&e),
            E::ZbusFdo(e) => from_bus(&zbus::Error::FDO(Box::new(e))),
            other => SecretsError::Bus(other.to_string()),
        }
    }
}

impl From<zbus::Error> for SecretsError {
    fn from(e: zbus::Error) -> Self {
        from_bus(&e)
    }
}

/// A keyring (collection).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionInfo {
    pub path: String,
    pub label: String,
    pub locked: bool,
    pub items: usize,
    /// It is the collection with the `default` alias.
    pub default: bool,
}

/// An item's metadata (never its secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    pub path: String,
    pub label: String,
    pub attributes: BTreeMap<String, String>,
    /// Unix seconds.
    pub created: u64,
    pub modified: u64,
    pub locked: bool,
}

impl ItemInfo {
    /// The `xdg:schema` attribute.
    pub fn schema(&self) -> Option<&str> {
        self.attributes.get(SCHEMA_ATTRIBUTE).map(String::as_str)
    }
}

/// Changes to an item; unset fields stay as they are.
#[derive(Default)]
pub struct ItemUpdate {
    pub label: Option<String>,
    pub attributes: Option<BTreeMap<String, String>>,
    pub secret: Option<Secret>,
}

fn object_path(p: &str) -> Result<OwnedObjectPath> {
    OwnedObjectPath::try_from(p.to_owned()).map_err(|_| SecretsError::NotFound)
}

fn attr_map<'a>(attrs: &'a [(&'a str, &'a str)]) -> HashMap<&'a str, &'a str> {
    attrs.iter().copied().collect()
}

fn text_secret(bytes: Vec<u8>) -> Result<Secret> {
    Secret::from_utf8(bytes).ok_or(SecretsError::NotText)
}

/// A session with the provider: opened with [`Client::connect`], then any
/// number of calls. Drop it to close the session.
pub struct Client {
    conn: Connection,
    ss: SecretService<'static>,
}

impl Client {
    /// Open an encrypted (Diffie-Hellman) session on `conn`, a session bus
    /// connection from [`crate::abus::connect`] (or any zbus connection).
    pub async fn connect(conn: &Connection) -> Result<Client> {
        let ss = SecretService::connect_with_existing(EncryptionType::Dh, conn.clone()).await?;
        Ok(Client {
            conn: conn.clone(),
            ss,
        })
    }

    async fn collection(&self, path: &str) -> Result<Collection<'_>> {
        Ok(self.ss.get_collection_by_path(object_path(path)?).await?)
    }

    async fn item(&self, path: &str) -> Result<Item<'_>> {
        Ok(self.ss.get_item_by_path(object_path(path)?).await?)
    }

    /// Store `secret` under `label` with `attrs` in the default keyring
    /// (unlocking it, with the provider's prompt, if needed), replacing an
    /// item with the same attributes.
    pub async fn store(&self, label: &str, attrs: &[(&str, &str)], secret: &Secret) -> Result<()> {
        let c = self.ss.get_any_collection().await?;
        c.ensure_unlocked().await?;
        c.create_item(
            label,
            attr_map(attrs),
            secret.expose().as_bytes(),
            true,
            "text/plain",
        )
        .await?;
        Ok(())
    }

    /// The items matching all of `attrs`, unlocked ones first; locked ones
    /// are unlocked (with the provider's prompt) when `unlock`.
    async fn find(&self, attrs: &[(&str, &str)], unlock: bool) -> Result<Vec<Item<'_>>> {
        let found = self.ss.search_items(attr_map(attrs)).await?;
        let mut items = found.unlocked;
        if unlock && !found.locked.is_empty() {
            let locked: Vec<&Item<'_>> = found.locked.iter().collect();
            self.ss.unlock_all(&locked).await?;
        }
        items.extend(found.locked);
        Ok(items)
    }

    /// The secret of the first item matching all of `attrs`.
    pub async fn lookup(&self, attrs: &[(&str, &str)]) -> Result<Option<Secret>> {
        match self.find(attrs, true).await?.first() {
            Some(item) => Ok(Some(text_secret(item.get_secret().await?)?)),
            None => Ok(None),
        }
    }

    /// Delete every item matching all of `attrs`; how many were deleted.
    pub async fn delete(&self, attrs: &[(&str, &str)]) -> Result<usize> {
        let items = self.find(attrs, true).await?;
        for item in &items {
            item.delete().await?;
        }
        Ok(items.len())
    }

    /// All keyrings.
    pub async fn collections(&self) -> Result<Vec<CollectionInfo>> {
        let default = self
            .ss
            .get_default_collection()
            .await
            .ok()
            .map(|c| c.collection_path.to_string());
        let mut out = Vec::new();
        for c in self.ss.get_all_collections().await? {
            let path = c.collection_path.to_string();
            out.push(CollectionInfo {
                label: c.get_label().await?,
                locked: c.is_locked().await?,
                items: c.get_all_items().await?.len(),
                default: default.as_deref() == Some(path.as_str()),
                path,
            });
        }
        Ok(out)
    }

    /// The items of a keyring (metadata only).
    pub async fn items(&self, collection: &str) -> Result<Vec<ItemInfo>> {
        let c = self.collection(collection).await?;
        let mut out = Vec::new();
        for item in c.get_all_items().await? {
            out.push(item_info(&item).await?);
        }
        Ok(out)
    }

    /// Unlock keyrings or items, completing the provider's prompt.
    pub async fn unlock(&self, paths: &[&str]) -> Result<()> {
        self.lock_or_unlock(paths, true).await
    }

    /// Lock keyrings or items.
    pub async fn lock(&self, paths: &[&str]) -> Result<()> {
        self.lock_or_unlock(paths, false).await
    }

    async fn lock_or_unlock(&self, paths: &[&str], unlock: bool) -> Result<()> {
        let paths = paths
            .iter()
            .map(|p| object_path(p))
            .collect::<Result<Vec<_>>>()?;
        let objects: Vec<ObjectPath<'_>> = paths.iter().map(|p| p.as_ref().clone()).collect();
        let reply = self
            .conn
            .call_method(
                Some(SERVICE),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                if unlock { "Unlock" } else { "Lock" },
                &(objects,),
            )
            .await?;
        let (_done, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            reply.body().deserialize()?;
        if prompt.as_str() != "/" {
            self.run_prompt(&prompt).await?;
        }
        Ok(())
    }

    /// Run a provider prompt to completion; `Dismissed` if the user
    /// cancelled it.
    async fn run_prompt(&self, prompt: &OwnedObjectPath) -> Result<()> {
        let p = abus::uncached(
            &self.conn,
            SERVICE,
            prompt.as_str(),
            "org.freedesktop.Secret.Prompt",
        )
        .await?;
        // Subscribed before Prompt() so a quick answer is not missed.
        let mut done = p.receive_signal("Completed").await?;
        p.call_method("Prompt", &("",)).await?;
        let msg = done.next().await.ok_or_else(|| {
            SecretsError::Bus("the connection closed while a prompt was open".into())
        })?;
        let (dismissed, _result): (bool, zbus::zvariant::OwnedValue) = msg.body().deserialize()?;
        if dismissed {
            Err(SecretsError::Dismissed)
        } else {
            Ok(())
        }
    }

    /// Create a keyring (the provider prompts for its password); its path.
    pub async fn create_collection(&self, label: &str) -> Result<String> {
        let c = self.ss.create_collection(label, "").await?;
        Ok(c.collection_path.to_string())
    }

    /// Delete a keyring with everything in it.
    pub async fn delete_collection(&self, path: &str) -> Result<()> {
        Ok(self.collection(path).await?.delete().await?)
    }

    /// Make a keyring the default (the `default` alias).
    pub async fn set_default(&self, path: &str) -> Result<()> {
        let p = object_path(path)?;
        self.conn
            .call_method(
                Some(SERVICE),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                "SetAlias",
                &("default", p.as_ref()),
            )
            .await?;
        Ok(())
    }

    /// Add an item to a keyring; its path.
    pub async fn create_item(
        &self,
        collection: &str,
        label: &str,
        attrs: &[(&str, &str)],
        secret: &Secret,
        replace: bool,
    ) -> Result<String> {
        let c = self.collection(collection).await?;
        c.ensure_unlocked().await?;
        let item = c
            .create_item(
                label,
                attr_map(attrs),
                secret.expose().as_bytes(),
                replace,
                "text/plain",
            )
            .await?;
        Ok(item.item_path.to_string())
    }

    /// An item's metadata.
    pub async fn item_info(&self, path: &str) -> Result<ItemInfo> {
        item_info(&self.item(path).await?).await
    }

    /// An item's secret (the item's keyring must be unlocked).
    pub async fn item_secret(&self, path: &str) -> Result<Secret> {
        let item = self.item(path).await?;
        if item.is_locked().await? {
            return Err(SecretsError::Locked);
        }
        text_secret(item.get_secret().await?)
    }

    /// Write the changed fields of an item.
    pub async fn update_item(&self, path: &str, u: &ItemUpdate) -> Result<()> {
        let item = self.item(path).await?;
        if let Some(label) = &u.label {
            item.set_label(label).await?;
        }
        if let Some(attrs) = &u.attributes {
            let pairs: Vec<(&str, &str)> = attrs
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            item.set_attributes(attr_map(&pairs)).await?;
        }
        if let Some(secret) = &u.secret {
            item.set_secret(secret.expose().as_bytes(), "text/plain")
                .await?;
        }
        Ok(())
    }

    /// Delete an item.
    pub async fn delete_item(&self, path: &str) -> Result<()> {
        Ok(self.item(path).await?.delete().await?)
    }
}

async fn item_info(item: &Item<'_>) -> Result<ItemInfo> {
    Ok(ItemInfo {
        path: item.item_path.to_string(),
        label: item.get_label().await?,
        attributes: item.get_attributes().await?.into_iter().collect(),
        created: item.get_created().await?,
        modified: item.get_modified().await?,
        locked: item.is_locked().await?,
    })
}

/// The signals that say keyrings or items changed: a keyring was
/// created, deleted or changed, an item was created, deleted or changed.
pub fn change_rules() -> Result<Vec<MatchRule<'static>>> {
    let rule = |iface: &'static str| -> zbus::Result<MatchRule<'static>> {
        Ok(MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(iface)?
            .path_namespace(SERVICE_PATH)?
            .build())
    };
    Ok(vec![rule(SERVICE_IFACE)?, rule(COLLECTION_IFACE)?])
}

/// A stream with one [`abus::Ev::Changed`] per change signal of the provider;
/// refresh the lists when it yields (a burst is several events: read the
/// state once per batch, as [`abus::watch`] does).
pub async fn change_events(conn: &Connection) -> Result<EvStream<'static>> {
    let mut stream: Option<EvStream<'static>> = None;
    for r in change_rules()? {
        let s = abus::rule_events(conn, r).await?;
        stream = Some(match stream {
            Some(prev) => Box::pin(prev.race(s)),
            None => s,
        });
    }
    stream.ok_or(SecretsError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_what_the_ui_says() {
        use secret_service::Error as E;
        assert!(matches!(
            SecretsError::from(E::Unavailable),
            SecretsError::NoProvider
        ));
        assert!(matches!(
            SecretsError::from(E::Prompt),
            SecretsError::Dismissed
        ));
        assert!(matches!(
            SecretsError::from(E::Locked),
            SecretsError::Locked
        ));
        assert!(matches!(
            SecretsError::from(E::NoResult),
            SecretsError::NotFound
        ));
        let missing = zbus::Error::MethodError(
            zbus::names::OwnedErrorName::try_from("org.freedesktop.DBus.Error.ServiceUnknown")
                .unwrap(),
            None,
            zbus::message::Message::method_call("/", "X")
                .unwrap()
                .build(&())
                .unwrap(),
        );
        assert!(matches!(
            SecretsError::from(missing),
            SecretsError::NoProvider
        ));
        assert!(matches!(
            SecretsError::from(zbus::Error::InvalidReply),
            SecretsError::Bus(_)
        ));
        let msg = SecretsError::NoProvider.to_string();
        assert!(msg.contains("gnome-keyring"), "{msg}");
    }

    #[test]
    fn secrets_must_be_text_and_never_print() {
        let s = text_secret(b"hunter2".to_vec()).unwrap();
        assert_eq!(s.expose(), "hunter2");
        assert_eq!(format!("{s:?}{s}"), "Secret(<redacted>)<redacted>");
        assert!(matches!(
            text_secret(vec![0xff, 0xfe]),
            Err(SecretsError::NotText)
        ));
    }

    #[test]
    fn paths_and_attributes() {
        assert!(object_path("/org/freedesktop/secrets/collection/login").is_ok());
        assert!(matches!(
            object_path("not a path"),
            Err(SecretsError::NotFound)
        ));
        let m = attr_map(&[("service", "rot-calendar"), ("user", "me")]);
        assert_eq!(m.len(), 2);
        assert_eq!(m["user"], "me");
        let item = ItemInfo {
            path: "/x".into(),
            label: "l".into(),
            attributes: [(
                SCHEMA_ATTRIBUTE.to_owned(),
                "org.gnome.keyring.NetworkPassword".to_owned(),
            )]
            .into(),
            created: 0,
            modified: 0,
            locked: false,
        };
        assert_eq!(item.schema(), Some("org.gnome.keyring.NetworkPassword"));
    }

    #[test]
    fn change_rules_cover_service_and_collections() {
        let rules = change_rules().unwrap();
        assert_eq!(rules.len(), 2);
        let text: Vec<String> = rules.iter().map(ToString::to_string).collect();
        assert!(text.iter().any(|r| r.contains(SERVICE_IFACE)), "{text:?}");
        assert!(
            text.iter().any(|r| r.contains(COLLECTION_IFACE)),
            "{text:?}"
        );
        assert!(
            text.iter().all(|r| r.contains("path_namespace")),
            "{text:?}"
        );
    }

    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{OwnedValue, Value};

    /// A provider that knows only what the prompt and alias paths need:
    /// sessions, `Unlock`/`Lock` (answering with a prompt for any path that
    /// contains `locked` or `dismiss`) and `SetAlias`.
    struct FakeService(Arc<Mutex<Vec<String>>>);

    fn owned_path(p: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(p).unwrap_or_default()
    }

    #[zbus::interface(name = "org.freedesktop.Secret.Service")]
    impl FakeService {
        fn open_session(
            &self,
            _algorithm: String,
            _input: Value<'_>,
        ) -> (OwnedValue, OwnedObjectPath) {
            (
                OwnedValue::from(0u8),
                owned_path("/org/freedesktop/secrets/session/s1"),
            )
        }

        fn unlock(&self, objects: Vec<ObjectPath<'_>>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
            let first = objects.first().map_or("", |p| p.as_str()).to_owned();
            if let Ok(mut l) = self.0.lock() {
                l.push(format!("unlock {first}"));
            }
            let prompt = if first.contains("dismiss") {
                "/org/freedesktop/secrets/prompt/no"
            } else if first.contains("locked") {
                "/org/freedesktop/secrets/prompt/yes"
            } else {
                "/"
            };
            (Vec::new(), owned_path(prompt))
        }

        fn lock(&self, objects: Vec<ObjectPath<'_>>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
            self.unlock(objects)
        }

        fn set_alias(&self, name: String, collection: ObjectPath<'_>) {
            if let Ok(mut l) = self.0.lock() {
                l.push(format!("alias {name} {collection}"));
            }
        }
    }

    struct FakePrompt(bool);

    #[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
    impl FakePrompt {
        async fn prompt(&self, _window: String, #[zbus(signal_emitter)] em: SignalEmitter<'_>) {
            let _ = FakePrompt::completed(&em, self.0, OwnedValue::from(0u8)).await;
        }

        #[zbus(signal)]
        async fn completed(
            em: &SignalEmitter<'_>,
            dismissed: bool,
            result: OwnedValue,
        ) -> zbus::Result<()>;
    }

    fn private_bus() -> Option<(Child, String)> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut addr = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut addr)
            .ok()?;
        Some((child, addr.trim().to_string()))
    }

    #[test]
    fn prompts_aliases_and_dismissal_against_a_fake_provider() {
        let Some((mut daemon, addr)) = private_bus() else {
            return;
        };
        let log = Arc::new(Mutex::new(Vec::new()));
        let out = async_io::block_on(async {
            let server = zbus::connection::Builder::address(addr.as_str())?
                .internal_executor(false)
                .serve_at(SERVICE_PATH, FakeService(log.clone()))?
                .serve_at("/org/freedesktop/secrets/prompt/yes", FakePrompt(false))?
                .serve_at("/org/freedesktop/secrets/prompt/no", FakePrompt(true))?
                .name(SERVICE)?
                .build()
                .await?;
            let conn = zbus::connection::Builder::address(addr.as_str())?
                .internal_executor(false)
                .build()
                .await?;
            let drive_both = async {
                futures_lite::future::or(crate::abus::drive(&server), crate::abus::drive(&conn))
                    .await
                    .map_err(anyhow::Error::msg)?;
                anyhow::bail!("executor stopped")
            };
            let all = async {
                let client = Client {
                    conn: conn.clone(),
                    ss: SecretService::connect_with_existing(EncryptionType::Plain, conn.clone())
                        .await?,
                };
                let ok = client
                    .unlock(&["/org/freedesktop/secrets/collection/locked"])
                    .await;
                let none = client
                    .unlock(&["/org/freedesktop/secrets/collection/open"])
                    .await;
                let no = client
                    .lock(&["/org/freedesktop/secrets/collection/dismiss"])
                    .await;
                client
                    .set_default("/org/freedesktop/secrets/collection/work")
                    .await?;
                let bad = client.unlock(&["nonsense"]).await;
                anyhow::Ok((ok, none, no, bad))
            };
            let timeout = async {
                async_io::Timer::after(Duration::from_secs(10)).await;
                Err(anyhow::anyhow!("timed out"))
            };
            futures_lite::future::or(futures_lite::future::or(all, timeout), drive_both).await
        })
        .unwrap();
        let (ok, none, no, bad) = out;
        assert!(ok.is_ok(), "{ok:?}");
        assert!(none.is_ok(), "{none:?}");
        assert!(matches!(no, Err(SecretsError::Dismissed)), "{no:?}");
        assert!(matches!(bad, Err(SecretsError::NotFound)), "{bad:?}");
        let log = log.lock().unwrap();
        assert!(
            log.contains(&"alias default /org/freedesktop/secrets/collection/work".to_owned()),
            "{log:?}"
        );
        let _ = daemon.kill();
        let _ = daemon.wait();
    }
}
