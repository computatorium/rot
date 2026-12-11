use data_encoding::{BASE64, HEXLOWER};
use hmac::{KeyInit, Mac};
use rot_kdbx::{CustomItem, Uuid};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::edit::subdomains_of;
use crate::error::{Result, VaultError};
use crate::session::Session;
use crate::sites;
use crate::view::{self, PASSWORD, TITLE, USERNAME, trash_id};

pub const MAX_MESSAGE: usize = 64 << 10;
const MAX_LOGINS: usize = 50;
const PREFIX: &str = "rot.secrets.browser.";
const MAX_ASSOCIATIONS: usize = 32;
const MAX_SITES: usize = 1024;
const MAX_ID: usize = 64;
pub const KEY_LEN: usize = 32;

#[derive(Serialize, Deserialize)]
struct Stored {
    key: Zeroizing<String>,
    browser: String,
    caller: String,
    created: i64,
    sites: Vec<String>,
}

pub struct Association {
    pub id: String,
    key: Zeroizing<Vec<u8>>,
    pub browser: String,
    pub caller: String,
    pub created: i64,
    pub sites: Vec<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn fingerprint_of(key: &[u8]) -> String {
    let digest = Sha256::digest(key);
    let hex = HEXLOWER.encode(digest.get(..10).unwrap_or_default());
    hex.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Association {
    pub fn new(id: &str, key: &[u8], browser: &str, caller: &str, created: i64) -> Option<Self> {
        (valid_id(id) && key.len() == KEY_LEN).then(|| Association {
            id: id.to_ascii_lowercase(),
            key: Zeroizing::new(key.to_vec()),
            browser: browser.to_string(),
            caller: caller.to_string(),
            created,
            sites: Vec::new(),
        })
    }

    pub fn fingerprint(&self) -> String {
        fingerprint_of(&self.key)
    }

    pub fn same_key(&self, key: &[u8]) -> bool {
        Sha256::digest(key) == Sha256::digest(self.key.as_slice())
    }

    pub fn verify(&self, message: &[u8], mac: &[u8]) -> bool {
        hmac::Hmac::<Sha256>::new_from_slice(&self.key)
            .map(|m| m.chain_update(message))
            .is_ok_and(|m| m.verify_slice(mac).is_ok())
    }

    pub fn allows(&self, site: &str) -> bool {
        self.sites.iter().any(|s| s == site)
    }

    fn stored(&self) -> Stored {
        Stored {
            key: Zeroizing::new(BASE64.encode(&self.key)),
            browser: self.browser.clone(),
            caller: self.caller.clone(),
            created: self.created,
            sites: self.sites.clone(),
        }
    }

    fn of(id: &str, stored: Stored) -> Option<Self> {
        let key = Zeroizing::new(BASE64.decode(stored.key.as_bytes()).ok()?);
        let mut found =
            Association::new(id, &key, &stored.browser, &stored.caller, stored.created)?;
        found.sites = stored.sites;
        Some(found)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl Origin {
    pub fn parse(origin: &str) -> Option<Origin> {
        let scheme = sites::scheme(origin)?;
        let default = sites::default_port(&scheme)?;
        let authority = sites::authority(origin)?;
        Some(Origin {
            port: authority.port.unwrap_or(default),
            host: authority.host,
            scheme,
        })
    }

    pub fn label(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if sites::default_port(&self.scheme) == Some(self.port) {
            format!("{}://{host}", self.scheme)
        } else {
            format!("{}://{host}:{}", self.scheme, self.port)
        }
    }

    fn accepts(&self, stored: &str, subdomains: bool) -> bool {
        let Some(authority) = sites::authority(stored) else {
            return false;
        };
        let stored_scheme = sites::scheme(stored).unwrap_or_else(|| "https".to_string());
        let port_matches = match authority.port {
            Some(port) => port == self.port,
            None => sites::default_port(&self.scheme) == Some(self.port),
        };
        port_matches
            && sites::same_host(&authority, &self.host, subdomains)
            && (self.scheme == "https" || stored_scheme == "http")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub title: String,
    pub username: String,
}

pub struct Credential {
    pub username: String,
    pub password: Secret,
    pub totp: Option<String>,
}

impl Session {
    pub fn browser_association(&self, id: &str) -> Option<Association> {
        if !valid_id(id) {
            return None;
        }
        let name = format!("{PREFIX}{}", id.to_ascii_lowercase());
        let (_, item) = self
            .database()
            .meta
            .custom_data
            .iter()
            .find(|(k, _)| *k == name)?;
        let stored: Stored = serde_json::from_str(&item.value).ok()?;
        Association::of(id, stored)
    }

    pub fn browser_associations(&self) -> Vec<Association> {
        self.database()
            .meta
            .custom_data
            .iter()
            .filter_map(|(k, _)| k.strip_prefix(PREFIX))
            .filter_map(|id| self.browser_association(id))
            .collect()
    }

    fn browser_store(&mut self, association: &Association) -> Result<()> {
        let name = format!("{PREFIX}{}", association.id);
        let value = Zeroizing::new(
            serde_json::to_string(&association.stored())
                .map_err(|e| VaultError::Invalid(e.to_string()))?,
        );
        let at = rot_core::fmt::now();
        let meta = self.meta_mut();
        let known = meta
            .custom_data
            .iter()
            .filter(|(k, _)| k.starts_with(PREFIX));
        if known.count() >= MAX_ASSOCIATIONS && !meta.custom_data.iter().any(|(k, _)| *k == name) {
            return Err(VaultError::Invalid(
                "too many browsers are connected; remove one first".into(),
            ));
        }
        meta.custom_data.retain(|(k, _)| *k != name);
        meta.custom_data.push((
            name,
            CustomItem {
                value: value.to_string(),
                modified: Some(at),
            },
        ));
        meta.settings_changed = at;
        Ok(())
    }

    pub fn browser_associate(&mut self, association: &Association) -> Result<()> {
        self.browser_store(association)
    }

    pub fn browser_allow(&mut self, id: &str, site: &str) -> Result<()> {
        let mut association = self
            .browser_association(id)
            .ok_or_else(|| VaultError::Invalid("this browser is not connected".into()))?;
        if association.allows(site) {
            return Ok(());
        }
        if association.sites.len() >= MAX_SITES {
            association.sites.remove(0);
        }
        association.sites.push(site.to_string());
        self.browser_store(&association)
    }

    pub fn browser_disconnect(&mut self, id: &str) -> bool {
        let name = format!("{PREFIX}{}", id.to_ascii_lowercase());
        if !self
            .database()
            .meta
            .custom_data
            .iter()
            .any(|(k, _)| *k == name)
        {
            return false;
        }
        let at = rot_core::fmt::now();
        let meta = self.meta_mut();
        meta.custom_data.retain(|(k, _)| *k != name);
        meta.settings_changed = at;
        true
    }

    fn browser_matches(&self, origin: &Origin) -> Vec<(Uuid, Login)> {
        let db = self.database();
        let trash = trash_id(db);
        let mut found = Vec::new();
        db.walk_entries(&mut |chain, entry| {
            if found.len() >= MAX_LOGINS
                || trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t))
                || view::text(entry, PASSWORD).is_empty()
                || !view::urls(entry).any(|u| origin.accepts(u, subdomains_of(entry)))
            {
                return;
            }
            found.push((
                entry.uuid,
                Login {
                    id: crate::paths::id_hex(entry.uuid),
                    title: view::text(entry, TITLE).to_string(),
                    username: view::text(entry, USERNAME).to_string(),
                },
            ));
        });
        found
    }

    pub fn browser_logins(&self, origin: &Origin) -> Vec<Login> {
        self.browser_matches(origin)
            .into_iter()
            .map(|(_, login)| login)
            .collect()
    }

    pub fn browser_credential(&self, origin: &Origin, id: &str) -> Option<Credential> {
        let (uuid, _) = self
            .browser_matches(origin)
            .into_iter()
            .find(|(_, login)| login.id == id)?;
        Some(Credential {
            username: self
                .reveal(uuid, USERNAME)
                .map(|s| s.expose().to_string())?,
            password: self.reveal(uuid, PASSWORD)?,
            totp: self.totp(uuid, rot_core::fmt::now()).map(|c| c.code),
        })
    }
}
