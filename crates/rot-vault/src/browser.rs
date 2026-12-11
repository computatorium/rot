use rot_kdbx::Uuid;
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};

use crate::edit::subdomains_of;
use crate::session::Session;
use crate::sites;
use crate::view::{self, PASSWORD, TITLE, USERNAME, trash_id};

pub const MAX_MESSAGE: usize = 64 << 10;
const MAX_LOGINS: usize = 50;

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
