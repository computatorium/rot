use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rot_ui::Waker;

const MAX_LINE: u64 = 64;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Show,
    New,
    List,
}

impl Request {
    fn word(self) -> &'static str {
        match self {
            Request::Show => "show",
            Request::New => "new",
            Request::List => "list",
        }
    }

    fn parse(s: &str) -> Option<Request> {
        match s.trim() {
            "show" => Some(Request::Show),
            "new" => Some(Request::New),
            "list" => Some(Request::List),
            _ => None,
        }
    }
}

fn socket_path() -> Result<PathBuf> {
    let dir = rot_sys::fsutil::xdg_runtime_dir().context("XDG_RUNTIME_DIR is not set")?;
    Ok(dir.join("rot-sticky.sock"))
}

pub fn forward(r: Request) -> Result<bool> {
    let path = socket_path()?;
    let Ok(mut s) = UnixStream::connect(&path) else {
        return Ok(false);
    };
    s.set_write_timeout(Some(TIMEOUT))?;
    writeln!(s, "{}", r.word()).with_context(|| format!("writing to {}", path.display()))?;
    Ok(true)
}

pub fn serve(waker: Waker) -> Result<()> {
    let path = socket_path()?;
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            bail!("another rot-sticky already listens on {}", path.display());
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener =
        UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("chmod {}", path.display()))?;
    std::thread::Builder::new()
        .name("rot-sticky-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Some(r) = read_one(&stream) {
                    waker.send(r);
                }
            }
        })
        .context("starting the request listener")?;
    Ok(())
}

fn read_one(stream: &UnixStream) -> Option<Request> {
    let uid = rot_sys::ipc::peer_uid(stream).ok()?;
    if uid != rot_sys::user::euid() {
        return None;
    }
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_LINE))
        .read_line(&mut line)
        .ok()?;
    Request::parse(&line)
}
