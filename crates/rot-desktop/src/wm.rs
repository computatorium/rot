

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
