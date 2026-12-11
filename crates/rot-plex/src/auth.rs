use rot_core::uri::percent_encode;
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::client::Client;
use crate::error::{PlexError, Result};
use crate::http::{self, Method, Request};
use crate::model::RawPin;

const PINS: &str = "https://plex.tv/api/v2/pins";
const AUTH_PAGE: &str = "https://app.plex.tv/auth";
pub const LINK_PAGE: &str = "plex.tv/link";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    Link,
    Browser,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub id: u64,
    pub code: String,
    pub kind: PinKind,
    pub lifetime_secs: u64,
    pub expires: std::time::Instant,
}

pub fn create_pin(client: &Client, kind: PinKind, cancel: &CancelToken) -> Result<Pin> {
    let url = match kind {
        PinKind::Link => PINS.to_owned(),
        PinKind::Browser => format!("{PINS}?strong=true"),
    };
    let headers = client.headers(None);
    let raw: RawPin = http::json(
        &Request::new(Method::Post, &url, &headers, cancel),
        "creating a sign-in code",
    )?;
    Ok(Pin {
        id: raw.id,
        code: raw.code,
        kind,
        lifetime_secs: raw.expires_in.unwrap_or(900),
        expires: std::time::Instant::now()
            + std::time::Duration::from_secs(raw.expires_in.unwrap_or(900)),
    })
}

pub fn auth_url(client: &Client, pin: &Pin) -> String {
    format!(
        "{AUTH_PAGE}#?clientID={}&code={}&context%5Bdevice%5D%5Bproduct%5D={}",
        percent_encode(client.id()),
        percent_encode(&pin.code),
        percent_encode(client.product()),
    )
}

pub fn poll_pin(client: &Client, pin: &Pin, cancel: &CancelToken) -> Result<Option<Secret>> {
    if std::time::Instant::now() >= pin.expires {
        return Err(PlexError::PinExpired);
    }
    let url = format!("{PINS}/{}?code={}", pin.id, percent_encode(&pin.code));
    let headers = client.headers(None);
    let raw: RawPin = match http::json(
        &Request::new(Method::Get, &url, &headers, cancel),
        "checking the sign-in code",
    ) {
        Err(PlexError::NotFound) => return Err(PlexError::PinExpired),
        other => other?,
    };
    Ok(raw.auth_token.filter(|t| !t.is_empty()).map(Secret::new))
}
