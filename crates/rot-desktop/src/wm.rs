use std::ffi::OsStr;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const TIMEOUT: Duration = Duration::from_secs(2);

pub const VERSION: u64 = 1;

pub const POPUP_NAMESPACE: &str = "rot-shell-popup";

const MAX_MESSAGE: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    pub id: String,
    pub keys: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Version {},
    Outputs {},
    Windows {},
    Tags {},
    Keyboard {},
    Capturing {},
    Bindings {},
    Grab { app: String, shortcuts: Vec<Wanted> },
    Ungrab { app: String },
    Action { action: String },
    Subscribe { events: Vec<EventKind> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Focus,
    Window,
    Tags,
    Outputs,
    Menu,
    Switcher,
    Keyboard,
    Capture,
    Shortcut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingInfo {
    pub keys: String,
    pub action: String,
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grabbed {
    pub id: String,
    pub keys: String,
    pub refusal: Option<Refusal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum Refusal {
    Invalid(String),
    Compositor(String),
    App(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Invalid(why) => f.write_str(why),
            Refusal::Compositor(what) => write!(f, "used by Rot: {what}"),
            Refusal::App(app) => write!(f, "used by {app}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activation {
    pub app: String,
    pub id: String,
    pub pressed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Event {
    pub event: EventKind,
    #[serde(default)]
    pub data: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Unreachable(String),

    Refused(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreachable(why) => write!(f, "rot-wm is not reachable: {why}"),
            Error::Refused(why) => write!(f, "rot-wm refused: {why}"),
        }
    }
}

impl std::error::Error for Error {}

pub fn socket() -> Option<PathBuf> {
    std::env::var_os("ROT_WM_SOCK")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn unset() -> Error {
    Error::Unreachable("ROT_WM_SOCK is not set".into())
}

fn wire(req: impl Serialize) -> Result<String, Error> {
    let mut v = serde_json::to_value(req).map_err(|e| Error::Unreachable(e.to_string()))?;
    if let Some(o) = v.as_object_mut() {
        o.insert("v".into(), Value::from(VERSION));
    }
    let mut line = v.to_string();
    line.push('\n');
    Ok(line)
}

fn typed<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(|e| Error::Unreachable(format!("unexpected reply ({e})")))
}

pub fn request(req: impl Serialize) -> Result<Value, Error> {
    let sock = socket().ok_or_else(unset)?;
    request_at(&sock, req)
}

pub fn request_at(sock: &Path, req: impl Serialize) -> Result<Value, Error> {
    let io = |e: std::io::Error| Error::Unreachable(format!("{}: {e}", sock.display()));
    let mut s = UnixStream::connect(sock).map_err(io)?;
    s.set_read_timeout(Some(TIMEOUT)).map_err(io)?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
    s.write_all(wire(req)?.as_bytes()).map_err(io)?;
    let mut reply = String::new();
    BufReader::new(s.take(MAX_MESSAGE))
        .read_line(&mut reply)
        .map_err(io)?;
    parse_reply(&reply)
}

pub fn parse_reply(line: &str) -> Result<Value, Error> {
    let v: Value = serde_json::from_str(line)
        .map_err(|e| Error::Unreachable(format!("unreadable reply ({e})")))?;
    if v.get("ok") == Some(&Value::Bool(true)) {
        return Ok(v.get("data").cloned().unwrap_or(Value::Null));
    }
    let why = v
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("no reason given");
    Err(Error::Refused(why.to_string()))
}

pub fn action(action: &str) -> Result<Value, Error> {
    request(&Request::Action {
        action: action.to_string(),
    })
}

pub fn bindings() -> Result<Vec<BindingInfo>, Error> {
    typed(request(&Request::Bindings {})?)
}

pub fn ungrab(app: &str) -> Result<(), Error> {
    request(&Request::Ungrab {
        app: app.to_string(),
    })
    .map(|_| ())
}

pub fn quote(w: &str) -> String {
    format!("'{}'", w.replace('\'', "'\\''"))
}

pub fn spawn_action(argv: &[impl AsRef<OsStr>]) -> String {
    let words: Vec<String> = argv
        .iter()
        .map(|a| quote(&a.as_ref().to_string_lossy()))
        .collect();
    format!("spawn {}", words.join(" "))
}

pub fn spawn(argv: &[impl AsRef<OsStr>]) -> Result<(), Error> {
    action(&spawn_action(argv)).map(|_| ())
}

pub fn subscribe(events: &[EventKind], mut on: impl FnMut(Value) -> bool) -> Result<(), Error> {
    let sock = socket().ok_or_else(unset)?;
    let io = |e: std::io::Error| Error::Unreachable(format!("{}: {e}", sock.display()));
    let mut s = UnixStream::connect(&sock).map_err(io)?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
    let req = Request::Subscribe {
        events: events.to_vec(),
    };
    s.write_all(wire(&req)?.as_bytes()).map_err(io)?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    let mut first = true;
    loop {
        line.clear();
        if r.by_ref()
            .take(MAX_MESSAGE)
            .read_line(&mut line)
            .map_err(io)?
            == 0
        {
            return Ok(());
        }
        if first {
            first = false;
            parse_reply(&line)?;
            continue;
        }
        let v: Value = serde_json::from_str(&line)
            .map_err(|e| Error::Unreachable(format!("unreadable event ({e})")))?;
        if !on(v) {
            return Ok(());
        }
    }
}

pub struct Link {
    stream: UnixStream,
    replies: std::sync::mpsc::Receiver<Result<Value, Error>>,
}

impl Link {
    pub fn open(mut on_event: impl FnMut(Event) + Send + 'static) -> Result<Link, Error> {
        let sock = socket().ok_or_else(unset)?;
        let io = |e: std::io::Error| Error::Unreachable(format!("{}: {e}", sock.display()));
        let stream = UnixStream::connect(&sock).map_err(io)?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
        let reader = stream.try_clone().map_err(io)?;
        let (tx, replies) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("rot-wm link".into())
            .spawn(move || {
                let mut r = BufReader::new(reader);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.by_ref().take(MAX_MESSAGE).read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    if let Ok(e) = serde_json::from_str::<Event>(&line) {
                        on_event(e);
                    } else if tx.send(parse_reply(&line)).is_err() {
                        return;
                    }
                }
            })
            .map_err(io)?;
        Ok(Link { stream, replies })
    }

    pub fn request(&mut self, req: &Request) -> Result<Value, Error> {
        let sent = self.stream.write_all(wire(req)?.as_bytes());
        let reply = sent
            .map_err(|e| Error::Unreachable(e.to_string()))
            .and_then(|()| {
                self.replies
                    .recv_timeout(TIMEOUT)
                    .map_err(|e| Error::Unreachable(format!("no reply ({e})")))
            });
        if reply.is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        reply?
    }

    pub fn grab(&mut self, app: &str, shortcuts: Vec<Wanted>) -> Result<Vec<Grabbed>, Error> {
        typed(self.request(&Request::Grab {
            app: app.to_string(),
            shortcuts,
        })?)
    }

    pub fn ungrab(&mut self, app: &str) -> Result<(), Error> {
        self.request(&Request::Ungrab {
            app: app.to_string(),
        })
        .map(|_| ())
    }

    pub fn bindings(&mut self) -> Result<Vec<BindingInfo>, Error> {
        typed(self.request(&Request::Bindings {})?)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Activation {
    pub fn of(e: &Event) -> Option<Activation> {
        (e.event == EventKind::Shortcut)
            .then(|| serde_json::from_value(e.data.clone()).ok())
            .flatten()
    }
}
