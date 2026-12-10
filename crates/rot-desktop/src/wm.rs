use std::ffi::OsStr;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

pub const TIMEOUT: Duration = Duration::from_secs(2);

const MAX_MESSAGE: u64 = 64 * 1024;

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

pub fn request(req: Value) -> Result<Value, Error> {
    let sock = socket().ok_or_else(|| Error::Unreachable("ROT_WM_SOCK is not set".into()))?;
    request_at(&sock, req)
}

pub fn request_at(sock: &Path, mut req: Value) -> Result<Value, Error> {
    if let Some(o) = req.as_object_mut() {
        o.insert("v".into(), Value::from(1));
    }
    let io = |e: std::io::Error| Error::Unreachable(format!("{}: {e}", sock.display()));
    let mut s = UnixStream::connect(sock).map_err(io)?;
    s.set_read_timeout(Some(TIMEOUT)).map_err(io)?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
    let mut line = req.to_string();
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(io)?;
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

pub fn reload_at(sock: &Path) -> Result<(), String> {
    match request_at(
        sock,
        serde_json::json!({"request": "action", "action": "reload"}),
    ) {
        Ok(_) => Ok(()),
        Err(Error::Refused(why)) => Err(format!("rot-wm kept its old configuration: {why}")),
        Err(e) => Err(e.to_string()),
    }
}

pub fn action(action: &str) -> Result<Value, Error> {
    request(serde_json::json!({"request": "action", "action": action}))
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

pub fn subscribe(events: &[&str], mut on: impl FnMut(Value) -> bool) -> Result<(), Error> {
    let sock = socket().ok_or_else(|| Error::Unreachable("ROT_WM_SOCK is not set".into()))?;
    let io = |e: std::io::Error| Error::Unreachable(format!("{}: {e}", sock.display()));
    let mut s = UnixStream::connect(&sock).map_err(io)?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
    let req = serde_json::json!({"v": 1, "request": "subscribe", "events": events});
    writeln!(s, "{req}").map_err(io)?;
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
