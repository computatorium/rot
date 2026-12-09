//! A small rot-wm IPC client: the socket named by `ROT_WM_SOCK`, one
//! newline-delimited JSON request `{"v":1,…}` per connection, one reply
//! `{"v":1,"ok":true,"data":…}` or `{"v":1,"ok":false,"error":"…"}`.

use std::ffi::OsStr;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// How long rot-wm gets to read a request and answer it.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// The protocol's message limit.
const MAX_MESSAGE: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not in a rot-wm session, or the socket did not work (nobody
    /// listening, timeout, unreadable reply).
    Unreachable(String),
    /// rot-wm answered and refused; its reason.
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

/// The compositor's socket, when this is a Rot session.
pub fn socket() -> Option<PathBuf> {
    std::env::var_os("ROT_WM_SOCK")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Send one request (`"v": 1` is added) to the session's rot-wm and
/// return the reply's `data`.
pub fn request(req: Value) -> Result<Value, Error> {
    let sock = socket().ok_or_else(|| Error::Unreachable("ROT_WM_SOCK is not set".into()))?;
    request_at(&sock, req)
}

/// [`request`] on an explicit socket.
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

/// Interpret one reply line.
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

/// Run a compositor action (`reload`, `spawn …`, as bound to keys).
pub fn action(action: &str) -> Result<Value, Error> {
    request(serde_json::json!({"request": "action", "action": action}))
}

/// Quote one word for rot-wm's action parser (single quotes; `'` as `'\''`).
pub fn quote(w: &str) -> String {
    format!("'{}'", w.replace('\'', "'\\''"))
}

/// The `spawn` action that runs `argv` exactly.
pub fn spawn_action(argv: &[impl AsRef<OsStr>]) -> String {
    let words: Vec<String> = argv
        .iter()
        .map(|a| quote(&a.as_ref().to_string_lossy()))
        .collect();
    format!("spawn {}", words.join(" "))
}

/// Ask rot-wm to start `argv` (session environment, not our child).
pub fn spawn(argv: &[impl AsRef<OsStr>]) -> Result<(), Error> {
    action(&spawn_action(argv)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_rot_wm_word_splitting() {
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(
            spawn_action(&["foot", "-e", "sh -c 'x'"]),
            "spawn 'foot' '-e' 'sh -c '\\''x'\\'''"
        );
    }

    #[test]
    fn replies() {
        assert_eq!(
            parse_reply(r#"{"v":1,"ok":true,"data":[1]}"#),
            Ok(serde_json::json!([1]))
        );
        assert_eq!(parse_reply(r#"{"v":1,"ok":true}"#), Ok(Value::Null));
        assert_eq!(
            parse_reply(r#"{"v":1,"ok":false,"error":"bad gaps"}"#),
            Err(Error::Refused("bad gaps".into()))
        );
        assert!(matches!(parse_reply("garbage"), Err(Error::Unreachable(_))));
    }
}
