use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_ui::Waker;
use rot_vault::browser::{Credential, Login, MAX_MESSAGE, Origin};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use super::approve::Approver;
use super::{Ask, ServiceError};
use crate::worker::{Req, Worker};

const SOCKET: &str = "browser.sock";
pub const HOST: &str = "rot-secrets-browser";
const MAX_CLIENTS: usize = 16;
const IDLE: Duration = Duration::from_secs(600);
const DENIED_FOR: Duration = Duration::from_secs(600);
const MAX_SITES: usize = 512;
const BROWSERS: [&str; 14] = [
    "firefox",
    "firefox-bin",
    "firefox-esr",
    "librewolf",
    "floorp",
    "chromium",
    "chrome",
    "google-chrome",
    "brave",
    "vivaldi-bin",
    "msedge",
    "opera",
    "thorium",
    "zen-bin",
];

pub enum Call {
    Status,
    Logins(Origin),
    Fill(Origin, String),
}

pub enum Answer {
    Locked,
    Open,
    Logins(Vec<Login>),
    Credential(Option<Credential>),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Message {
    Status,
    Unlock,
    Logins { origin: String },
    Fill { origin: String, id: String },
}

#[derive(Clone, Copy)]
enum Verdict {
    Allowed,
    Denied(Instant),
}

struct Shared {
    worker: Worker,
    asker: Mutex<Waker>,
    approver: Approver,
    sites: Mutex<HashMap<String, Verdict>>,
    host: PathBuf,
}

#[derive(Clone)]
pub struct Handle {
    shared: Arc<Shared>,
}

impl Handle {
    pub fn forget_sites(&self) {
        self.shared
            .sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

fn browser_of(exe: Option<&Path>) -> Option<String> {
    let name = exe?.file_name()?.to_string_lossy().into_owned();
    BROWSERS
        .iter()
        .any(|b| name == *b || name.starts_with(&format!("{b}-")))
        .then_some(name)
}

fn read_frame(stream: &mut UnixStream) -> Option<Zeroizing<Vec<u8>>> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len).ok()?;
    let len = usize::try_from(u32::from_ne_bytes(len)).ok()?;
    if len == 0 || len > MAX_MESSAGE {
        return None;
    }
    let mut body = Zeroizing::new(vec![0u8; len]);
    stream.read_exact(&mut body).ok()?;
    Some(body)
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

fn write_frame(stream: &mut UnixStream, body: &[u8]) -> bool {
    let Ok(len) = u32::try_from(body.len()) else {
        return false;
    };
    stream.write_all(&len.to_ne_bytes()).is_ok() && stream.write_all(body).is_ok()
}

fn error(text: &str) -> Zeroizing<Vec<u8>> {
    encode(&json!({ "type": "error", "error": text }))
}

impl Shared {
    fn call(&self, call: Call) -> Answer {
        let (reply, answer) = async_channel::bounded(1);
        if !self.worker.send(Req::Browser { call, reply }) {
            return Answer::Locked;
        }
        answer.recv_blocking().unwrap_or(Answer::Locked)
    }

    fn allowed(&self, origin: &Origin, browser: &str) -> bool {
        let label = origin.label();
        let known = self
            .sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&label)
            .copied();
        match known {
            Some(Verdict::Allowed) => return true,
            Some(Verdict::Denied(at)) if at.elapsed() < DENIED_FOR => return false,
            _ => {}
        }
        let allowed = self.approver.ask(
            "Fill passwords in the browser?",
            "Allow",
            vec![
                ("Browser".to_string(), browser.to_string()),
                ("Site".to_string(), label.clone()),
            ],
        );
        let mut sites = self.sites.lock().unwrap_or_else(PoisonError::into_inner);
        if sites.len() >= MAX_SITES {
            sites.retain(|_, v| matches!(v, Verdict::Allowed));
        }
        if sites.len() < MAX_SITES {
            let verdict = if allowed {
                Verdict::Allowed
            } else {
                Verdict::Denied(Instant::now())
            };
            sites.insert(label, verdict);
        }
        allowed
    }

    fn answer(&self, message: Message, browser: &str) -> Zeroizing<Vec<u8>> {
        let origin_of = |text: &str| Origin::parse(text);
        match message {
            Message::Status => {
                let locked = matches!(self.call(Call::Status), Answer::Locked);
                encode(&json!({ "type": "status", "locked": locked }))
            }
            Message::Unlock => {
                if let Ok(w) = self.asker.lock() {
                    w.send(Ask::Unlock);
                }
                encode(&json!({ "type": "unlock" }))
            }
            Message::Logins { origin } => {
                let Some(origin) = origin_of(&origin) else {
                    return error("This page has no web address that can be filled.");
                };
                if !self.allowed(&origin, browser) {
                    return error("Filling on this site was not allowed.");
                }
                match self.call(Call::Logins(origin)) {
                    Answer::Logins(list) => encode(&json!({ "type": "logins", "logins": list })),
                    _ => encode(&json!({ "type": "locked" })),
                }
            }
            Message::Fill { origin, id } => {
                let Some(origin) = origin_of(&origin) else {
                    return error("This page has no web address that can be filled.");
                };
                if !self.allowed(&origin, browser) {
                    return error("Filling on this site was not allowed.");
                }
                match self.call(Call::Fill(origin, id)) {
                    Answer::Credential(Some(c)) => encode(&Filled {
                        kind: "fill",
                        username: &c.username,
                        password: c.password.expose(),
                        totp: c.totp.as_deref(),
                    }),
                    Answer::Credential(None) => error("That login does not belong to this site."),
                    _ => encode(&json!({ "type": "locked" })),
                }
            }
        }
    }

    fn serve(&self, mut stream: UnixStream) {
        let Ok(peer) = rot_sys::ipc::process(&stream) else {
            return;
        };
        if peer.exe != self.host {
            return;
        }
        let Some(browser) = browser_of(Some(&peer.parent_exe)) else {
            let _ = write_frame(
                &mut stream,
                &error("Secrets only answers browsers it knows."),
            );
            return;
        };
        let _ = stream.set_read_timeout(Some(IDLE));
        while let Some(frame) = read_frame(&mut stream) {
            let reply = match serde_json::from_slice::<Message>(&frame) {
                Ok(message) => self.answer(message, &browser),
                Err(_) => error("Secrets did not understand the request."),
            };
            if !write_frame(&mut stream, &reply) {
                return;
            }
        }
    }
}

pub fn socket() -> Result<PathBuf, ServiceError> {
    Ok(super::runtime_dir()?.join(SOCKET))
}

pub fn start(worker: Worker, asker: Waker, approver: Approver) -> Result<Handle, ServiceError> {
    let host = std::env::current_exe()
        .map_err(ServiceError::Programs)?
        .with_file_name(HOST);
    let path = socket()?;
    let listener =
        rot_sys::ipc::Listener::bind(&path).map_err(|e| ServiceError::Socket(path.clone(), e))?;
    let shared = Arc::new(Shared {
        worker,
        asker: Mutex::new(asker),
        approver,
        sites: Mutex::new(HashMap::new()),
        host,
    });
    let handle = Handle {
        shared: shared.clone(),
    };
    listener
        .serve("secrets-browser", MAX_CLIENTS, move |stream, _| shared.serve(stream))
        .map_err(ServiceError::Thread)?;
    Ok(handle)
}
