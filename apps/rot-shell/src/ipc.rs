use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rot_ui::Waker;
use serde_json::{Value, json};

use crate::Msg;

pub const MAX_MESSAGE: u64 = 64 * 1024;

pub fn socket_path() -> Result<PathBuf> {
    let dir = rot_sys::fsutil::xdg_runtime_dir().context("XDG_RUNTIME_DIR is not set")?;
    Ok(dir.join("rot-shell.sock"))
}

pub fn handle(line: &str, dnd: &AtomicBool) -> (Value, bool) {
    let err = |m: &str| (json!({"v":1,"ok":false,"error":m}), false);
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return err("not valid JSON");
    };
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return err("unsupported or missing protocol version (expected \"v\":1)");
    }
    match v.get("request").and_then(Value::as_str) {
        Some("status") => (
            json!({"v":1,"ok":true,"data":{"dnd":dnd.load(Ordering::SeqCst)}}),
            false,
        ),
        Some("dnd") => {
            let now = match v.get("mode").and_then(Value::as_str) {
                Some("on") => true,
                Some("off") => false,
                Some("toggle") => !dnd.load(Ordering::SeqCst),
                _ => return err("dnd: mode must be \"on\", \"off\" or \"toggle\""),
            };
            let changed = dnd.swap(now, Ordering::SeqCst) != now;
            (json!({"v":1,"ok":true,"data":{"dnd":now}}), changed)
        }
        Some(other) => err(&format!("unknown request {other:?}")),
        None => err("missing \"request\""),
    }
}

pub fn serve(dnd: Arc<AtomicBool>, tx: Waker) -> Result<PathBuf> {
    let path = socket_path()?;
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            bail!("another rot-shell already listens on {}", path.display());
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener =
        UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("chmod {}", path.display()))?;
    accept_loop(listener, dnd, Arc::new(move || tx.send(Msg::Dnd)));
    Ok(path)
}

const MAX_CLIENTS: usize = 8;

fn accept_loop(
    listener: UnixListener,
    dnd: Arc<AtomicBool>,
    changed: Arc<dyn Fn() -> bool + Send + Sync>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if !same_user(&stream) {
                continue;
            }
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                active.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (dnd, changed, active) = (dnd.clone(), changed.clone(), active.clone());
            std::thread::spawn(move || {
                serve_one(&stream, &dnd, &*changed);
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

fn serve_one(mut stream: &UnixStream, dnd: &AtomicBool, changed_cb: &dyn Fn() -> bool) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    let mut r = BufReader::new(stream.take(MAX_MESSAGE + 1));
    let (reply, changed) = match r.read_line(&mut line) {
        Ok(n) if n as u64 > MAX_MESSAGE => {
            (json!({"v":1,"ok":false,"error":"message too large"}), false)
        }
        Ok(_) => handle(&line, dnd),
        Err(_) => return,
    };
    if changed {
        changed_cb();
    }
    let _ = writeln!(stream, "{reply}");
}

fn same_user(s: &UnixStream) -> bool {
    rot_sys::ipc::peer_uid(s).is_ok_and(|uid| uid == rot_sys::user::euid())
}

pub fn client(request: &Value) -> Result<Value> {
    let path = socket_path()?;
    let mut s = UnixStream::connect(&path)
        .with_context(|| format!("rot-shell is not running (no socket at {})", path.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(s, "{request}")?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line)?;
    serde_json::from_str(&line).context("reading the reply")
}
