//! IPC: newline-delimited JSON over a Unix socket.
//!
//! Socket: `$XDG_RUNTIME_DIR/rot-wm-$WAYLAND_DISPLAY.sock` (exported to
//! children as `ROT_WM_SOCK`), mode 0600, and every peer's uid must equal
//! ours (`SO_PEERCRED`). One JSON object per line, at most
//! [`MAX_MESSAGE`] bytes. Every message carries `"v": 1`.
//!
//! Requests: `{"v":1,"request":"version"}`, `outputs`, `windows`, `tags`,
//! `{"v":1,"request":"action","action":"view 2"}` and
//! `{"v":1,"request":"subscribe","events":["focus","window","tags","outputs"]}`.
//! Replies: `{"v":1,"ok":true,"data":…}` or `{"v":1,"ok":false,"error":"…"}`.
//! Events: `{"v":1,"event":"focus","data":…}`.
//!
//! The server runs on the compositor's event loop (no threads): sockets
//! are non-blocking, each client has a bounded outgoing queue, and a
//! client that stops reading is disconnected rather than ever blocking the
//! compositor.

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Protocol version.
pub const VERSION: u64 = 1;
/// Maximum size of one message (either direction), bytes, excluding `\n`.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// Outgoing bytes a client may have queued before it is dropped.
pub const MAX_QUEUED: usize = 1024 * 1024;

/// A request after the version check.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Version {},
    Outputs {},
    Windows {},
    Tags {},
    Action { action: String },
    Subscribe { events: Vec<EventKind> },
}

/// Subscribable event classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Keyboard focus moved to another window (or none).
    Focus,
    /// A window opened, closed or changed its title.
    Window,
    /// Visible tags or layouts changed.
    Tags,
    /// Outputs were added, removed or reconfigured.
    Outputs,
}

impl EventKind {
    fn bit(self) -> u8 {
        match self {
            EventKind::Focus => 1,
            EventKind::Window => 2,
            EventKind::Tags => 4,
            EventKind::Outputs => 8,
        }
    }
}

/// Why a line was not a valid request.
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

/// Parse one line into a request, checking the version first.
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

/// Incremental line framing with a size limit.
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
    /// Feed bytes; returns complete lines. A line (or the unterminated
    /// rest) longer than [`MAX_MESSAGE`] is an error and the connection
    /// should be closed.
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

/// Bounded outgoing queue.
#[derive(Default)]
pub struct OutQueue {
    q: VecDeque<Vec<u8>>,
    /// Bytes of the front message already written.
    front_done: usize,
    bytes: usize,
}

impl OutQueue {
    /// Queue a message; false if the client exceeded its budget.
    pub fn push(&mut self, msg: &str) -> bool {
        let mut m = Vec::with_capacity(msg.len() + 1);
        m.extend_from_slice(msg.as_bytes());
        m.push(b'\n');
        self.bytes += m.len();
        self.q.push_back(m);
        self.bytes <= MAX_QUEUED
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    /// Write as much as the socket takes. Err on a real I/O error.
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

/// The socket path for a Wayland display name.
pub fn socket_path(runtime_dir: &Path, wayland_display: &str) -> PathBuf {
    runtime_dir.join(format!("rot-wm-{wayland_display}.sock"))
}

/// uid of the peer of a connected Unix socket.
pub fn peer_uid(s: &UnixStream) -> std::io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes passed;
    // the fd is a live socket owned by `s` for the duration of the call.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

pub fn my_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Bind the listening socket, replacing a stale one (a socket file nobody
/// answers on) but never another live instance or a non-socket file.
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

/// One connected client.
pub struct Client {
    pub stream: UnixStream,
    pub framer: Framer,
    pub out: OutQueue,
    subscriptions: u8,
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

    /// Read what is available; returns complete lines, or Err to drop the
    /// client (EOF, I/O error, oversized or non-UTF-8 message).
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

    /// Queue and try to send. Err means the client must be dropped.
    pub fn send(&mut self, msg: &str) -> Result<(), String> {
        if !self.out.push(msg) {
            return Err(format!(
                "client is not reading (over {MAX_QUEUED} bytes queued)"
            ));
        }
        self.out.flush(&mut self.stream).map_err(|e| e.to_string())
    }
}

/// All clients, keyed by a connection number.
#[derive(Default)]
pub struct Clients {
    pub map: HashMap<u64, Client>,
    pub next: u64,
}

/// `rot-wm msg …`: send one request and print the reply (or stream
/// events for `subscribe`).
pub fn run_client(args: &[String]) -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    use std::io::BufRead;

    let path = match std::env::var_os("ROT_WM_SOCK") {
        Some(p) => PathBuf::from(p),
        None => {
            let rt = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
            let wd = std::env::var("WAYLAND_DISPLAY")
                .context("neither ROT_WM_SOCK nor WAYLAND_DISPLAY is set")?;
            socket_path(Path::new(&rt), &wd)
        }
    };
    let Some((first, rest)) = args.split_first() else {
        bail!(
            "usage: rot-wm msg <action…> | version | outputs | windows | tags | subscribe [focus window tags outputs] | '<json>'"
        );
    };
    let first = first.as_str();
    let (req, streaming) = if first.starts_with('{') {
        (args.join(" "), args.join(" ").contains("\"subscribe\""))
    } else {
        match first {
            "version" | "outputs" | "windows" | "tags" if rest.is_empty() => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_need_version_one() {
        assert_eq!(
            parse_request(r#"{"v":1,"request":"windows"}"#),
            Ok(Request::Windows {})
        );
        assert_eq!(
            parse_request(r#"{"v":1,"request":"action","action":"view 2"}"#),
            Ok(Request::Action {
                action: "view 2".into()
            })
        );
        assert_eq!(
            parse_request(r#"{"v":1,"request":"subscribe","events":["focus","tags"]}"#),
            Ok(Request::Subscribe {
                events: vec![EventKind::Focus, EventKind::Tags]
            })
        );
        assert_eq!(
            parse_request(r#"{"request":"windows"}"#),
            Err(ParseError::Version(None))
        );
        assert!(matches!(
            parse_request(r#"{"v":2,"request":"windows"}"#),
            Err(ParseError::Version(Some(_)))
        ));
        assert!(matches!(
            parse_request(r#"{"v":1,"request":"windows","extra":1}"#),
            Err(ParseError::Request(_))
        ));
        assert!(matches!(
            parse_request(r#"{"v":1,"request":"subscribe","events":["mouse"]}"#),
            Err(ParseError::Request(_))
        ));
        assert!(matches!(parse_request("[1]"), Err(ParseError::Json(_))));
        assert!(matches!(parse_request("nope"), Err(ParseError::Json(_))));
    }

    #[test]
    fn framing_splits_lines_and_enforces_the_limit() {
        let mut f = Framer::default();
        assert_eq!(f.push(b"{\"a\":1}\n{\"b\"").unwrap(), vec!["{\"a\":1}"]);
        assert_eq!(f.push(b":2}\r\n\n").unwrap(), vec!["{\"b\":2}"]);
        // Exactly the limit is fine; one more byte is not.
        let mut f = Framer::default();
        let mut big = vec![b'x'; MAX_MESSAGE];
        assert!(f.push(&big).unwrap().is_empty());
        assert_eq!(f.push(b"\n").unwrap().len(), 1);
        big.push(b'x');
        let mut f = Framer::default();
        assert_eq!(f.push(&big), Err(FrameError::TooLong));
        let mut f = Framer::default();
        assert_eq!(f.push(b"\xff\n"), Err(FrameError::NotUtf8));
    }

    #[test]
    fn out_queue_is_bounded_and_resumes_partial_writes() {
        struct Slow(Vec<u8>, usize);
        impl Write for Slow {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                if self.1 == 0 {
                    return Err(ErrorKind::WouldBlock.into());
                }
                let n = b.len().min(self.1).min(3);
                self.1 -= n;
                self.0.extend_from_slice(&b[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut q = OutQueue::default();
        assert!(q.push("hello"));
        assert!(q.push("world"));
        let mut w = Slow(Vec::new(), 4);
        q.flush(&mut w).unwrap();
        assert!(!q.is_empty());
        w.1 = 100;
        q.flush(&mut w).unwrap();
        assert!(q.is_empty());
        assert_eq!(w.0, b"hello\nworld\n");
        let mut q = OutQueue::default();
        let chunk = "x".repeat(MAX_MESSAGE);
        let mut ok = true;
        for _ in 0..(MAX_QUEUED / MAX_MESSAGE + 1) {
            ok = q.push(&chunk);
        }
        assert!(!ok, "a client that never reads is cut off");
    }

    #[test]
    fn replies_carry_the_version() {
        let v: Value = serde_json::from_str(&reply_ok(json!([1]))).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["ok"], true);
        let v: Value = serde_json::from_str(&reply_err("no")).unwrap();
        assert_eq!(v["ok"], false);
        let v: Value = serde_json::from_str(&event(EventKind::Focus, json!(null))).unwrap();
        assert_eq!(v["event"], "focus");
    }

    #[test]
    fn peer_uid_of_a_socketpair_is_ours() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&a).unwrap(), my_uid());
    }
}
