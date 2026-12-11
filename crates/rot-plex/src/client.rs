use rot_sys::fsutil;
use rot_sys::secret::Secret;

use crate::error::{PlexError, Result};

const ID_FILE: &str = "rot/plex/client-id";
const ID_CAP: u64 = 256;

#[derive(Clone, Debug)]
pub struct Client {
    id: String,
    product: &'static str,
}

fn fresh_id() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| PlexError::Disk(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Client {
    pub fn load(product: &'static str) -> Result<Client> {
        let path = fsutil::xdg_state_home()
            .map_err(|e| PlexError::Disk(format!("{e:#}")))?
            .join(ID_FILE);
        let existing = fsutil::read_capped(&path, ID_CAP)
            .ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| t.len() >= 16 && t.chars().all(|c| c.is_ascii_alphanumeric()));
        let id = match existing {
            Some(id) => id,
            None => {
                let id = fresh_id()?;
                fsutil::atomic_write(&path, id.as_bytes(), 0o600)
                    .map_err(|e| PlexError::Disk(format!("{e:#}")))?;
                id
            }
        };
        Ok(Client { id, product })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn product(&self) -> &'static str {
        self.product
    }

    pub fn identity(&self) -> Vec<(&'static str, String)> {
        vec![
            ("X-Plex-Client-Identifier", self.id.clone()),
            ("X-Plex-Product", self.product.to_owned()),
            ("X-Plex-Version", env!("CARGO_PKG_VERSION").to_owned()),
            ("X-Plex-Platform", "Linux".to_owned()),
            ("X-Plex-Device", "Rot".to_owned()),
            ("X-Plex-Device-Name", self.product.to_owned()),
            ("X-Plex-Provides", "player".to_owned()),
            ("Accept", "application/json".to_owned()),
        ]
    }

    pub fn headers(&self, token: Option<&Secret>) -> Vec<(String, Secret)> {
        let mut v: Vec<(String, Secret)> = self
            .identity()
            .into_iter()
            .map(|(k, val)| (k.to_owned(), Secret::new(val)))
            .collect();
        if let Some(t) = token {
            v.push((
                "X-Plex-Token".to_owned(),
                Secret::new(t.expose().to_owned()),
            ));
        }
        v
    }
}
