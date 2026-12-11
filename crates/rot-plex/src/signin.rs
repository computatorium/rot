use std::time::{Duration, Instant};

use rot_core::uri::percent_encode;
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::client::Client;
use crate::error::{PlexError, Result};
use crate::http::{self, Method, Request};
use crate::model::RawPin;

const PINS: &str = "https://plex.tv/api/v2/pins";
const AUTH_PAGE: &str = "https://app.plex.tv/auth";
const DEFAULT_LIFETIME: Duration = Duration::from_secs(900);
pub const LINK_PAGE: &str = "plex.tv/link";
pub const POLL_EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinKind {
    Link,
    Browser,
}

#[derive(Clone, Debug)]
struct Pin {
    id: u64,
    code: String,
    expires: Instant,
}

#[derive(Clone, Debug)]
pub struct Offer {
    link: Pin,
    browser: Pin,
    url: String,
}

impl Offer {
    pub fn code(&self) -> &str {
        &self.link.code
    }

    pub fn page(&self) -> &'static str {
        LINK_PAGE
    }

    pub fn browser_url(&self) -> &str {
        &self.url
    }
}

pub struct Offered(pub u64, pub Result<Offer>);
pub struct PollDue(pub u64);
pub struct Polled(pub u64, pub Result<Option<Secret>>);

pub enum Step {
    Ignore,
    Show(Offer),
    Poll(Offer),
    Later(u64),
    Signed(Secret),
    Failed(PlexError),
}

#[derive(Default)]
pub struct SignIn {
    generation: u64,
    offer: Option<Offer>,
}

impl SignIn {
    pub fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.offer = None;
        self.generation
    }

    pub fn cancel(&mut self) {
        self.generation += 1;
        self.offer = None;
    }

    pub fn active(&self) -> bool {
        self.offer.is_some()
    }

    pub fn offered(&mut self, m: Offered) -> Step {
        if m.0 != self.generation {
            return Step::Ignore;
        }
        match m.1 {
            Ok(offer) => {
                self.offer = Some(offer.clone());
                Step::Show(offer)
            }
            Err(e) => Step::Failed(e),
        }
    }

    pub fn due(&self, d: &PollDue) -> Step {
        match &self.offer {
            Some(offer) if d.0 == self.generation => Step::Poll(offer.clone()),
            _ => Step::Ignore,
        }
    }

    pub fn polled(&mut self, p: Polled) -> Step {
        if p.0 != self.generation || self.offer.is_none() {
            return Step::Ignore;
        }
        match p.1 {
            Ok(None) => Step::Later(self.generation),
            Ok(Some(token)) => {
                self.offer = None;
                Step::Signed(token)
            }
            Err(e) => {
                self.offer = None;
                Step::Failed(e)
            }
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

fn create(client: &Client, kind: PinKind, cancel: &CancelToken) -> Result<Pin> {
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
        expires: Instant::now() + raw.expires_in.map_or(DEFAULT_LIFETIME, Duration::from_secs),
    })
}

fn auth_url(client: &Client, pin: &Pin) -> String {
    format!(
        "{AUTH_PAGE}#?clientID={}&code={}&context%5Bdevice%5D%5Bproduct%5D={}",
        percent_encode(client.id()),
        percent_encode(&pin.code),
        percent_encode(client.product()),
    )
}

pub fn offer(client: &Client, generation: u64, cancel: &CancelToken) -> Offered {
    let made = create(client, PinKind::Link, cancel).and_then(|link| {
        let browser = create(client, PinKind::Browser, cancel)?;
        let url = auth_url(client, &browser);
        Ok(Offer { link, browser, url })
    });
    Offered(generation, made)
}

fn check(client: &Client, pin: &Pin, cancel: &CancelToken) -> Result<Option<Secret>> {
    if Instant::now() >= pin.expires {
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

pub fn poll(client: &Client, offer: &Offer, generation: u64, cancel: &CancelToken) -> Polled {
    let outcome = match check(client, &offer.link, cancel) {
        Ok(None) => check(client, &offer.browser, cancel),
        other => other,
    };
    Polled(generation, outcome)
}
