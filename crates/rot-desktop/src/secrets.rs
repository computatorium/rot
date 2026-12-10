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

pub const SCHEMA_ATTRIBUTE: &str = "xdg:schema";

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error(
        "no Secret Service provider is running; install gnome-keyring (or enable KeePassXC's Secret Service integration) and log in again"
    )]
    NoProvider,

    #[error("cancelled")]
    Dismissed,

    #[error("the keyring is locked")]
    Locked,

    #[error("not found")]
    NotFound,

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionInfo {
    pub path: String,
    pub label: String,
    pub locked: bool,
    pub items: usize,

    pub default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    pub path: String,
    pub label: String,
    pub attributes: BTreeMap<String, String>,

    pub created: u64,
    pub modified: u64,
    pub locked: bool,
}

impl ItemInfo {
    pub fn schema(&self) -> Option<&str> {
        self.attributes.get(SCHEMA_ATTRIBUTE).map(String::as_str)
    }
}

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

pub struct Client {
    conn: Connection,
    ss: SecretService<'static>,
}

impl Client {
    pub async fn open() -> Result<Client> {
        let conn = crate::abus::session().await?;
        Client::connect(&conn).await
    }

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

    pub async fn lookup(&self, attrs: &[(&str, &str)]) -> Result<Option<Secret>> {
        match self.find(attrs, true).await?.first() {
            Some(item) => Ok(Some(text_secret(item.get_secret().await?)?)),
            None => Ok(None),
        }
    }

    pub async fn delete(&self, attrs: &[(&str, &str)]) -> Result<usize> {
        let items = self.find(attrs, true).await?;
        for item in &items {
            item.delete().await?;
        }
        Ok(items.len())
    }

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

    pub async fn items(&self, collection: &str) -> Result<Vec<ItemInfo>> {
        let c = self.collection(collection).await?;
        let mut out = Vec::new();
        for item in c.get_all_items().await? {
            out.push(item_info(&item).await?);
        }
        Ok(out)
    }

    pub async fn unlock(&self, paths: &[&str]) -> Result<()> {
        self.lock_or_unlock(paths, true).await
    }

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

    async fn run_prompt(&self, prompt: &OwnedObjectPath) -> Result<()> {
        let p = abus::uncached(
            &self.conn,
            SERVICE,
            prompt.as_str(),
            "org.freedesktop.Secret.Prompt",
        )
        .await?;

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

    pub async fn create_collection(&self, label: &str) -> Result<String> {
        let c = self.ss.create_collection(label, "").await?;
        Ok(c.collection_path.to_string())
    }

    pub async fn delete_collection(&self, path: &str) -> Result<()> {
        Ok(self.collection(path).await?.delete().await?)
    }

    pub async fn rename_collection(&self, path: &str, label: &str) -> Result<()> {
        Ok(self.collection(path).await?.set_label(label).await?)
    }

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

    pub async fn item_info(&self, path: &str) -> Result<ItemInfo> {
        item_info(&self.item(path).await?).await
    }

    pub async fn item_secret(&self, path: &str) -> Result<Secret> {
        let item = self.item(path).await?;
        if item.is_locked().await? {
            return Err(SecretsError::Locked);
        }
        text_secret(item.get_secret().await?)
    }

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
