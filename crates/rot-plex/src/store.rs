use rot_desktop::secrets;
use rot_sys::secret::Secret;

use crate::error::{PlexError, Result};

const SERVICE: &str = "rot-plex";
const ACCOUNT: &str = "plex.tv";

fn attrs() -> [(&'static str, &'static str); 2] {
    [("service", SERVICE), ("account", ACCOUNT)]
}

fn secret_error(e: impl std::fmt::Display) -> PlexError {
    PlexError::Secret(e.to_string())
}

pub fn save_token(token: &Secret) -> Result<()> {
    async_io::block_on(async {
        let c = secrets::Client::open().await.map_err(secret_error)?;
        c.delete(&attrs()).await.map_err(secret_error)?;
        c.store("Plex account", &attrs(), token)
            .await
            .map_err(secret_error)
    })
}

pub fn load_token() -> Result<Option<Secret>> {
    async_io::block_on(async {
        let c = secrets::Client::open().await.map_err(secret_error)?;
        c.lookup(&attrs()).await.map_err(secret_error)
    })
}

pub fn forget_token() -> Result<()> {
    async_io::block_on(async {
        let c = secrets::Client::open().await.map_err(secret_error)?;
        c.delete(&attrs()).await.map(|_| ()).map_err(secret_error)
    })
}
