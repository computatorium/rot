use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use rot_sys::lock::Lock;
use rot_ui::Waker;

const MAX_LINE: u64 = 64;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Show,
    New,
    List,
    Login,
}

impl Request {
    fn word(self) -> &'static str {
        match self {
            Request::Show => "show",
            Request::New => "new",
            Request::List => "list",
            Request::Login => "login",
        }
    }

    fn parse(s: &str) -> Option<Request> {
        match s.trim() {
            "show" => Some(Request::Show),
            "new" => Some(Request::New),
            "list" => Some(Request::List),
            "login" => Some(Request::Login),
            _ => None,
        }
    }
}

fn runtime_path(name: &str) -> Result<PathBuf> {
    let dir = rot_sys::fsutil::xdg_runtime_dir().context("XDG_RUNTIME_DIR is not set")?;
    Ok(dir.join(name))
}

pub enum Claim {
    Owner(Lock),
    Forwarded,
}

pub fn claim(r: Request) -> Result<Claim> {
    if let Ok(lock) = Lock::try_acquire(&runtime_path("rot-sticky.lock")?) {
        return Ok(Claim::Owner(lock));
    }
    let path = runtime_path("rot-sticky.sock")?;
    let mut s = UnixStream::connect(&path).with_context(|| {
        format!(
            "rot-sticky is starting; {} is not ready yet",
            path.display()
        )
    })?;
    s.set_write_timeout(Some(TIMEOUT))?;
    writeln!(s, "{}", r.word()).with_context(|| format!("writing to {}", path.display()))?;
    Ok(Claim::Forwarded)
}

pub fn serve(_owner: &Lock, waker: Waker) -> Result<()> {
    let path = runtime_path("rot-sticky.sock")?;
    if path.exists() {
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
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
