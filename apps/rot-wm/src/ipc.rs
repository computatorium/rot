use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const VERSION: u64 = 1;

pub const MAX_MESSAGE: usize = 64 * 1024;

pub const MAX_QUEUED: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Version {},
    Outputs {},
    Windows {},
    Tags {},
    Keyboard {},
    Capturing {},
    Bindings {},
    Grab {
        app: String,
        shortcuts: Vec<crate::grabs::Wanted>,
    },
    Ungrab {
        app: String,
    },
    Action {
        action: String,
    },
    Subscribe {
        events: Vec<EventKind>,
    },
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

impl EventKind {
    fn bit(self) -> u16 {
        match self {
            EventKind::Focus => 1,
            EventKind::Window => 2,
            EventKind::Tags => 4,
            EventKind::Outputs => 8,
            EventKind::Menu => 16,
            EventKind::Switcher => 32,
            EventKind::Keyboard => 64,
            EventKind::Capture => 128,
            EventKind::Shortcut => 256,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum ParseError {
    Json(String),
    Version(Option<Value>),
    Request(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Json(e) => write!(f, "invalid JSON: {e}"),
            ParseError::Version(None) => write!(f, "missing \"v\" (protocol version {VERSION})"),
            ParseError::Version(Some(v)) => {
                write!(f, "unsupported protocol version {v} (this is {VERSION})")
            }
            ParseError::Request(e) => write!(f, "invalid request: {e}"),
        }
    }
}

pub fn parse_request(line: &str) -> Result<Request, ParseError> {
    let mut v: Value = serde_json::from_str(line).map_err(|e| ParseError::Json(e.to_string()))?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| ParseError::Json("expected an object".into()))?;
    match obj.remove("v") {
        Some(Value::Number(n)) if n.as_u64() == Some(VERSION) => {}
        other => return Err(ParseError::Version(other)),
    }
    Request::deserialize(v).map_err(|e| ParseError::Request(e.to_string()))
}

pub fn reply_ok(data: Value) -> String {
    json!({"v": VERSION, "ok": true, "data": data}).to_string()
}

pub fn reply_err(msg: &str) -> String {
    json!({"v": VERSION, "ok": false, "error": msg}).to_string()
}

pub fn event(kind: EventKind, data: Value) -> String {
    json!({"v": VERSION, "event": kind, "data": data}).to_string()
}

#[derive(Default)]
pub struct Framer {
    buf: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum FrameError {
    TooLong,
    NotUtf8,
}

impl Framer {
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<String>, FrameError> {
        self.buf.extend_from_slice(data);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            if pos > MAX_MESSAGE {
                return Err(FrameError::TooLong);
            }
            let rest = self.buf.split_off(pos + 1);
            let mut line = std::mem::replace(&mut self.buf, rest);
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let s = String::from_utf8(line).map_err(|_| FrameError::NotUtf8)?;
            if !s.trim().is_empty() {
                lines.push(s);
            }
        }
        if self.buf.len() > MAX_MESSAGE {
            return Err(FrameError::TooLong);
        }
        Ok(lines)
    }
}

#[derive(Default)]
pub struct OutQueue {
    q: VecDeque<Vec<u8>>,

    front_done: usize,
    bytes: usize,
}

impl OutQueue {
    pub fn push(&mut self, msg: &str) -> bool {
        let mut m = Vec::with_capacity(msg.len() + 1);
        m.extend_from_slice(msg.as_bytes());
        m.push(b'\n');
        self.bytes += m.len();
        self.q.push_back(m);
        self.bytes <= MAX_QUEUED
    }

    pub fn flush(&mut self, w: &mut impl Write) -> std::io::Result<()> {
        while let Some(front) = self.q.front() {
            match w.write(front.get(self.front_done..).unwrap_or_default()) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.front_done += n;
                    if self.front_done == front.len() {
                        self.bytes -= front.len();
                        self.q.pop_front();
                        self.front_done = 0;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

pub fn socket_path(runtime_dir: &Path, wayland_display: &str) -> PathBuf {
    runtime_dir.join(format!("rot-wm-{wayland_display}.sock"))
}

pub fn bind(path: &Path) -> std::io::Result<UnixListener> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err(std::io::Error::new(
                ErrorKind::AlreadyExists,
                format!("{} exists and is not a socket", path.display()),
            ));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(
                ErrorKind::AddrInUse,
                format!("{} is in use by a running instance", path.display()),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

pub struct Client {
    pub stream: UnixStream,
    pub framer: Framer,
    pub out: OutQueue,
    subscriptions: u16,
    pub token: Option<calloop::RegistrationToken>,
}

impl Client {
    pub fn new(stream: UnixStream) -> Client {
        Client {
            stream,
            framer: Framer::default(),
            out: OutQueue::default(),
            subscriptions: 0,
            token: None,
        }
    }

    pub fn subscribe(&mut self, kinds: &[EventKind]) {
        for k in kinds {
            self.subscriptions |= k.bit();
        }
    }

    pub fn subscribed(&self, k: EventKind) -> bool {
        self.subscriptions & k.bit() != 0
    }

    pub fn read_lines(&mut self) -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    return if lines.is_empty() {
                        Err("closed".into())
                    } else {
                        Ok(lines)
                    };
                }
                Ok(n) => match self.framer.push(buf.get(..n).unwrap_or_default()) {
                    Ok(l) => lines.extend(l),
                    Err(FrameError::TooLong) => {
                        return Err(format!("message exceeds {MAX_MESSAGE} bytes"));
                    }
                    Err(FrameError::NotUtf8) => return Err("message is not UTF-8".into()),
                },
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(lines),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    pub fn send(&mut self, msg: &str) -> Result<(), String> {
        if !self.out.push(msg) {
            return Err(format!(
                "client is not reading (over {MAX_QUEUED} bytes queued)"
            ));
        }
        self.out.flush(&mut self.stream).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct Clients {
    pub map: HashMap<u64, Client>,
    pub next: u64,
}

pub fn run_client(args: &[String]) -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    use std::io::BufRead;

    let path = match std::env::var_os("ROT_WM_SOCK") {
        Some(p) => PathBuf::from(p),
        None => {
            let rt = rot_sys::fsutil::xdg_runtime_dir().context("XDG_RUNTIME_DIR is not set")?;
            let wd = std::env::var("WAYLAND_DISPLAY")
                .context("neither ROT_WM_SOCK nor WAYLAND_DISPLAY is set")?;
            socket_path(&rt, &wd)
        }
    };
    let Some((first, rest)) = args.split_first() else {
        bail!(
            "usage: rot-wm msg <action…> | version | outputs | windows | tags | keyboard | capturing | subscribe [focus window tags outputs menu switcher keyboard capture] | '<json>'"
        );
    };
    let first = first.as_str();
    let (req, streaming) = if first.starts_with('{') {
        (args.join(" "), args.join(" ").contains("\"subscribe\""))
    } else {
        match first {
            "version" | "outputs" | "windows" | "tags" | "keyboard" | "capturing"
                if rest.is_empty() =>
            {
                (json!({"v": VERSION, "request": first}).to_string(), false)
            }
            "subscribe" => {
                let events: Vec<&str> = if !rest.is_empty() {
                    rest.iter().map(String::as_str).collect()
                } else {
                    vec!["focus", "window", "tags", "outputs"]
                };
                (
                    json!({"v": VERSION, "request": "subscribe", "events": events}).to_string(),
                    true,
                )
            }
            _ => (
                json!({"v": VERSION, "request": "action", "action": args.join(" ")}).to_string(),
                false,
            ),
        }
    };
    if req.len() > MAX_MESSAGE {
        bail!("request exceeds {MAX_MESSAGE} bytes");
    }
    let mut s = UnixStream::connect(&path)
        .with_context(|| format!("connecting to {} (is rot-wm running?)", path.display()))?;
    s.write_all(req.as_bytes())?;
    s.write_all(b"\n")?;
    let mut r = std::io::BufReader::new(s);
    let mut line = String::new();
    let mut failed = false;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            break;
        }
        let v: Value = serde_json::from_str(line.trim()).context("malformed reply")?;
        if v.get("ok") == Some(&Value::Bool(false)) {
            failed = true;
            eprintln!(
                "rot-wm: {}",
                v.get("error").and_then(Value::as_str).unwrap_or("error")
            );
        } else {
            let out = v.get("data").cloned().unwrap_or(v.clone());
            let out = if v.get("event").is_some() { v } else { out };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        if !streaming || failed {
            break;
        }
    }
    if failed {
        std::process::exit(1);
    }
    Ok(())
}
