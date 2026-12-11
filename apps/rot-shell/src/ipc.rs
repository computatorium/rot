use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use rot_ui::Waker;
use serde_json::{Value, json};

use crate::Msg;
use crate::command::{Command, Dim, History};
use crate::sys::{Control, VolumeAction};

pub const MAX_MESSAGE: u64 = 64 * 1024;

pub fn socket_path() -> Result<PathBuf> {
    let dir = rot_sys::fsutil::xdg_runtime_dir().context("XDG_RUNTIME_DIR is not set")?;
    Ok(dir.join("rot-shell.sock"))
}

pub fn handle(line: &str, dnd: &AtomicBool) -> (Value, Option<Command>) {
    let err = |m: &str| (json!({"v":1,"ok":false,"error":m}), None);
    let ok = |c| (json!({"v":1,"ok":true,"data":null}), Some(c));
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return err("not valid JSON");
    };
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return err("unsupported or missing protocol version (expected \"v\":1)");
    }
    let word = |k: &str| v.get(k).and_then(Value::as_str);
    match word("request") {
        Some("status") => (
            json!({"v":1,"ok":true,"data":{"dnd":dnd.load(Ordering::SeqCst)}}),
            None,
        ),
        Some("dnd") => {
            let now = match word("mode") {
                Some("on") => true,
                Some("off") => false,
                Some("toggle") => !dnd.load(Ordering::SeqCst),
                _ => return err("dnd: mode must be \"on\", \"off\" or \"toggle\""),
            };
            let changed = dnd.swap(now, Ordering::SeqCst) != now;
            (
                json!({"v":1,"ok":true,"data":{"dnd":now}}),
                changed.then_some(Command::Dnd),
            )
        }
        Some("volume") => match word("action") {
            Some("up") => ok(Command::Volume(VolumeAction::Up)),
            Some("down") => ok(Command::Volume(VolumeAction::Down)),
            Some("mute") => ok(Command::Volume(VolumeAction::ToggleMute)),
            _ => err("volume: action must be \"up\", \"down\" or \"mute\""),
        },
        Some("brightness") => match (word("action"), v.get("percent").and_then(Value::as_u64)) {
            (Some("up"), _) => ok(Command::Brightness(Dim::Up)),
            (Some("down"), _) => ok(Command::Brightness(Dim::Down)),
            (Some("set"), Some(p)) if p <= 100 => ok(Command::Brightness(Dim::Set(
                u8::try_from(p).unwrap_or(100),
            ))),
            _ => err(
                "brightness: action must be \"up\", \"down\" or \"set\" with a percent of 0 to 100",
            ),
        },
        Some("media") => match word("action") {
            Some("play-pause") => ok(Command::Media(Control::PlayPause)),
            Some("next") => ok(Command::Media(Control::Next)),
            Some("previous") => ok(Command::Media(Control::Previous)),
            _ => err("media: action must be \"play-pause\", \"next\" or \"previous\""),
        },
        Some("notifications") => match word("action") {
            Some("toggle") => ok(Command::History(History::Toggle)),
            Some("clear") => ok(Command::History(History::Clear)),
            _ => err("notifications: action must be \"toggle\" or \"clear\""),
        },
        Some("session") => ok(Command::Session),
        Some("bindings") => ok(Command::Bindings),
        Some("mic") => match word("action") {
            Some("mute") => ok(Command::MicMute),
            _ => err("mic: action must be \"mute\""),
        },
        Some(other) => err(&format!("unknown request {other:?}")),
        None => err("missing \"request\""),
    }
}

pub fn serve(dnd: Arc<AtomicBool>, tx: Waker) -> Result<PathBuf> {
    let path = socket_path()?;
    rot_sys::ipc::Listener::bind(&path)
        .with_context(|| format!("binding {}", path.display()))?
        .serve("rot-shell-ipc", MAX_CLIENTS, move |stream, _| {
            serve_one(&stream, &dnd, |c| {
                tx.send(Msg::Command(c));
            });
        })
        .context("starting the request listener")?;
    Ok(path)
}

const MAX_CLIENTS: usize = 8;

fn serve_one(mut stream: &UnixStream, dnd: &AtomicBool, changed_cb: impl Fn(Command)) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    let mut r = BufReader::new(stream.take(MAX_MESSAGE + 1));
    let (reply, command) = match r.read_line(&mut line) {
        Ok(n) if n as u64 > MAX_MESSAGE => {
            (json!({"v":1,"ok":false,"error":"message too large"}), None)
        }
        Ok(_) => handle(&line, dnd),
        Err(_) => return,
    };
    if let Some(c) = command {
        changed_cb(c);
    }
    let _ = writeln!(stream, "{reply}");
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
