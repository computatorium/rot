use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use data_encoding::BASE64;
use rot_sys::ipc::{self, Caller, Listener, Order};
use rot_ui::Waker;
use rot_vault::browser::{Association, Credential, KEY_LEN, Login, MAX_MESSAGE, Origin};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use super::approve::{self, Approver};
use super::{Ask, ServiceError};
use crate::worker::{Req, Worker};

const SOCKET: &str = "browser.sock";
const MAX_CLIENTS: usize = 16;
const IDLE: Duration = Duration::from_secs(600);
const DENIED_FOR: Duration = Duration::from_secs(600);
const FRESH: i64 = 120;
const MAX_DENIED: usize = 512;
const MAX_NONCES: usize = 4096;
const MAX_NONCE: usize = 64;
pub const CALLERS: [&str; 2] = [
    "chrome-extension://nbbodbhncdcbenfadbhlefnmeomjcfej/",
    "secrets@rot.desktop",
];
const BROWSERS: [&str; 16] = [
    "/usr/lib/firefox/firefox",
    "/usr/lib/firefox-developer-edition/firefox",
    "/usr/lib/firefox-esr/firefox-esr",
    "/usr/lib/librewolf/librewolf",
    "/usr/lib/floorp/floorp",
    "/opt/zen-browser-bin/zen-bin",
    "/usr/lib/chromium/chromium",
    "/opt/google/chrome/chrome",
    "/opt/google/chrome-beta/chrome",
    "/opt/brave-bin/brave",
    "/opt/brave.com/brave/brave",
    "/opt/vivaldi/vivaldi-bin",
    "/opt/microsoft/msedge/msedge",
    "/usr/lib/opera/opera",
    "/opt/chromium.org/thorium/thorium",
    "/usr/lib/ungoogled-chromium/chromium",
];

pub enum Call {
    Status,
    Association(String),
    Associate(Association),
    Allow(String, String),
    Logins(Origin),
    Fill(Origin, String),
}

pub enum Answer {
    Locked,
    Open,
    Association(Option<Association>),
    Done,
    Failed(String),
    Logins(Vec<Login>),
    Credential(Option<Credential>),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Hello {
    Hello { caller: String },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Outer {
    Status,
    Unlock,
    Associate {
        id: String,
        key: Zeroizing<String>,
    },
    Request {
        id: String,
        nonce: String,
        payload: String,
        mac: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Inner {
    Logins { origin: String, at: i64 },
    Fill { origin: String, id: String, at: i64 },
}

impl Inner {
    fn at(&self) -> i64 {
        match self {
            Inner::Logins { at, .. } | Inner::Fill { at, .. } => *at,
        }
    }
}

struct Shared {
    worker: Worker,
    asker: Mutex<Waker>,
    approver: Approver,
    denied: Mutex<HashMap<(String, String), Instant>>,
    nonces: Mutex<HashMap<String, i64>>,
}

#[derive(Debug, thiserror::Error)]
enum Refused {
    #[error("Secrets could not identify the caller.")]
    Unknown,
    #[error("Secrets only answers browsers installed from the system packages.")]
    Browser,
    #[error("The browser helper did not introduce itself.")]
    Hello,
    #[error("Secrets only answers the Rot Secrets extension.")]
    Extension,
}

#[derive(Clone)]
pub struct Handle {
    shared: Arc<Shared>,
}

impl Handle {
    pub fn forget(&self) {
        self.shared
            .denied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

struct Client {
    browser: PathBuf,
    extension: String,
    caller: Caller,
    connection: u64,
    program: String,
}

impl Client {
    fn details(&self) -> Vec<(String, String)> {
        let mut out = vec![("Browser".to_string(), self.browser.display().to_string())];
        out.extend(
            approve::describe(&self.caller)
                .into_iter()
                .filter(|(name, _)| name != "Program"),
        );
        out.push(("Extension".to_string(), self.extension.clone()));
        out
    }

    fn matches(&self, association: &Association) -> bool {
        association.browser == self.browser.display().to_string()
            && association.caller == self.extension
    }

    fn ask(&self, title: &str, allow: &str, details: Vec<(String, String)>) -> approve::Ask {
        let subject = details
            .iter()
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        approve::Ask {
            title: title.to_string(),
            allow: allow.to_string(),
            details,
            connection: self.connection,
            program: self.program.clone(),
            subject: format!("browser\n{title}\n{subject}"),
        }
    }
}

#[derive(Serialize)]
struct Filled<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    username: &'a str,
    password: &'a str,
    totp: Option<&'a str>,
}

fn encode(value: &impl Serialize) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(serde_json::to_vec(value).unwrap_or_default())
}

fn error(text: &str) -> Zeroizing<Vec<u8>> {
    encode(&json!({ "type": "error", "error": text }))
}

fn kind(name: &str) -> Zeroizing<Vec<u8>> {
    encode(&json!({ "type": name }))
}

fn known_browser(exe: &Path) -> bool {
    BROWSERS.iter().any(|b| exe == Path::new(b))
}

impl Shared {
    fn call(&self, call: Call) -> Answer {
        let (reply, answer) = async_channel::bounded(1);
        if !self.worker.send(Req::Browser { call, reply }) {
            return Answer::Locked;
        }
        answer.recv_blocking().unwrap_or(Answer::Locked)
    }

    fn fresh(&self, nonce: &str, at: i64) -> bool {
        let now = rot_core::fmt::now();
        if nonce.is_empty() || nonce.len() > MAX_NONCE || (now - at).abs() > FRESH {
            return false;
        }
        let mut seen = self.nonces.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|_, when| (now - *when).abs() <= FRESH);
        if seen.len() >= MAX_NONCES || seen.contains_key(nonce) {
            return false;
        }
        seen.insert(nonce.to_string(), now);
        true
    }

    fn associate(&self, client: &Client, id: &str, key: &str) -> Zeroizing<Vec<u8>> {
        let Ok(raw) = BASE64.decode(key.as_bytes()).map(Zeroizing::new) else {
            return error("The browser sent an unreadable key.");
        };
        if raw.len() != KEY_LEN {
            return error("The browser sent a key of the wrong size.");
        }
        let existing = match self.call(Call::Association(id.to_string())) {
            Answer::Association(found) => found,
            Answer::Locked => return kind("locked"),
            _ => return error("Secrets could not read its browser connections."),
        };
        if let Some(found) = existing {
            return if found.same_key(&raw) {
                kind("associated")
            } else {
                error("This connection id belongs to another key; reinstall the extension.")
            };
        }
        let Some(association) = Association::new(
            id,
            &raw,
            &client.browser.display().to_string(),
            &client.extension,
            rot_core::fmt::now(),
        ) else {
            return error("The browser sent an unreadable connection id.");
        };
        let mut details = client.details();
        details.push(("Key".to_string(), association.fingerprint()));
        details.push((
            "Check".to_string(),
            "The extension's menu shows the same key. Connect only if they match.".to_string(),
        ));
        let allowed =
            self.approver
                .ask(client.ask("Connect a browser to Secrets?", "Connect", details));
        if !allowed {
            return error("Connecting this browser was not allowed.");
        }
        match self.call(Call::Associate(association)) {
            Answer::Done => kind("associated"),
            Answer::Failed(e) => error(&e),
            _ => kind("locked"),
        }
    }

    fn site_allowed(&self, client: &Client, association: &Association, origin: &Origin) -> bool {
        let site = origin.label();
        if association.allows(&site) {
            return true;
        }
        let key = (association.id.clone(), site.clone());
        let recently = self
            .denied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .is_some_and(|at| at.elapsed() < DENIED_FOR);
        if recently {
            return false;
        }
        let mut details = client.details();
        details.push(("Site".to_string(), site.clone()));
        details.push(("Key".to_string(), association.fingerprint()));
        let allowed =
            self.approver
                .ask(client.ask("Fill passwords in the browser?", "Allow", details));
        if allowed {
            return matches!(
                self.call(Call::Allow(association.id.clone(), site)),
                Answer::Done
            );
        }
        let mut denied = self.denied.lock().unwrap_or_else(PoisonError::into_inner);
        if denied.len() >= MAX_DENIED {
            denied.clear();
        }
        denied.insert(key, Instant::now());
        false
    }

    fn request(
        &self,
        client: &Client,
        id: &str,
        nonce: &str,
        payload: &str,
        mac: &str,
    ) -> Zeroizing<Vec<u8>> {
        let association = match self.call(Call::Association(id.to_string())) {
            Answer::Association(Some(a)) => a,
            Answer::Association(None) => return kind("unassociated"),
            Answer::Locked => return kind("locked"),
            _ => return error("Secrets could not read its browser connections."),
        };
        let signed = format!("{nonce}.{payload}");
        let verified = BASE64
            .decode(mac.as_bytes())
            .is_ok_and(|m| association.verify(signed.as_bytes(), &m));
        if !verified {
            return kind("unassociated");
        }
        if !client.matches(&association) {
            return error("This connection belongs to another browser or extension.");
        }
        let Ok(inner) = serde_json::from_str::<Inner>(payload) else {
            return error("Secrets did not understand the request.");
        };
        if !self.fresh(nonce, inner.at()) {
            return error("The request was stale or repeated; check the computer's clock.");
        }
        let (origin, fill) = match &inner {
            Inner::Logins { origin, .. } => (origin, None),
            Inner::Fill { origin, id, .. } => (origin, Some(id.clone())),
        };
        let Some(origin) = Origin::parse(origin) else {
            return error("This page has no web address that can be filled.");
        };
        if !self.site_allowed(client, &association, &origin) {
            return error("Filling on this site was not allowed.");
        }
        match fill {
            None => match self.call(Call::Logins(origin)) {
                Answer::Logins(list) => encode(&json!({ "type": "logins", "logins": list })),
                _ => kind("locked"),
            },
            Some(id) => match self.call(Call::Fill(origin, id)) {
                Answer::Credential(Some(c)) => encode(&Filled {
                    kind: "fill",
                    username: &c.username,
                    password: c.password.expose(),
                    totp: c.totp.as_deref(),
                }),
                Answer::Credential(None) => error("That login does not belong to this site."),
                _ => kind("locked"),
            },
        }
    }

    fn answer(&self, client: &Client, message: Outer) -> Zeroizing<Vec<u8>> {
        match message {
            Outer::Status => {
                let locked = matches!(self.call(Call::Status), Answer::Locked);
                encode(&json!({ "type": "status", "locked": locked }))
            }
            Outer::Unlock => {
                self.asker
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .send(Ask::Unlock);
                kind("unlock")
            }
            Outer::Associate { id, key } => self.associate(client, &id, &key),
            Outer::Request {
                id,
                nonce,
                payload,
                mac,
            } => self.request(client, &id, &nonce, &payload, &mac),
        }
    }

    fn client(stream: &mut UnixStream) -> Result<Client, Refused> {
        let caller = ipc::caller(stream).map_err(|_| Refused::Unknown)?;
        let browser = caller
            .ancestors
            .first()
            .filter(|b| known_browser(b))
            .cloned()
            .ok_or(Refused::Browser)?;
        let hello = ipc::read_frame(stream, MAX_MESSAGE, Order::Native)
            .ok()
            .flatten()
            .and_then(|f| serde_json::from_slice::<Hello>(&f).ok())
            .ok_or(Refused::Hello)?;
        let Hello::Hello { caller: extension } = hello;
        if !CALLERS.contains(&extension.as_str()) {
            return Err(Refused::Extension);
        }
        Ok(Client {
            browser,
            extension,
            connection: approve::connection(),
            program: approve::program_key(&caller),
            caller,
        })
    }

    fn serve(&self, mut stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(IDLE));
        let client = match Shared::client(&mut stream) {
            Ok(client) => client,
            Err(why) => {
                let _ = ipc::write_frame(&mut stream, &error(&why.to_string()), Order::Native);
                return;
            }
        };
        while let Ok(Some(frame)) = ipc::read_frame(&mut stream, MAX_MESSAGE, Order::Native) {
            let reply = match serde_json::from_slice::<Outer>(&frame) {
                Ok(message) => self.answer(&client, message),
                Err(_) => error("Secrets did not understand the request."),
            };
            if ipc::write_frame(&mut stream, &reply, Order::Native).is_err() {
                return;
            }
        }
    }
}

pub fn socket() -> Result<PathBuf, ServiceError> {
    Ok(super::runtime_dir()?.join(SOCKET))
}

pub fn start(worker: Worker, asker: Waker, approver: Approver) -> Result<Handle, ServiceError> {
    let path = socket()?;
    let listener = Listener::bind(&path).map_err(|e| ServiceError::Socket(path.clone(), e))?;
    let shared = Arc::new(Shared {
        worker,
        asker: Mutex::new(asker),
        approver,
        denied: Mutex::new(HashMap::new()),
        nonces: Mutex::new(HashMap::new()),
    });
    let handle = Handle {
        shared: shared.clone(),
    };
    listener
        .serve("secrets-browser", MAX_CLIENTS, move |stream, _| {
            shared.serve(stream);
        })
        .map_err(ServiceError::Thread)?;
    Ok(handle)
}
