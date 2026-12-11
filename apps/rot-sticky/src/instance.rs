use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use rot_sys::lock::Lock;
use rot_ui::Waker;

const MAX_LINE: u64 = 64;
const TIMEOUT: Duration = Duration::from_secs(2);

rot_ui::named! {
    pub enum Request {
        Show = "show",
        New = "new",
        List = "list",
        Login = "login",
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
    writeln!(s, "{}", r.name()).with_context(|| format!("writing to {}", path.display()))?;
    Ok(Claim::Forwarded)
}

pub fn serve(_owner: &Lock, waker: Waker) -> Result<()> {
    let path = runtime_path("rot-sticky.sock")?;
    rot_sys::ipc::Listener::bind(&path)
        .with_context(|| format!("binding {}", path.display()))?
        .serve("rot-sticky-ipc", MAX_CLIENTS, move |stream, _| {
            if let Some(r) = read_one(&stream) {
                waker.send(r);
            }
        })
        .context("starting the request listener")
}

const MAX_CLIENTS: usize = 4;

fn read_one(stream: &UnixStream) -> Option<Request> {
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_LINE))
        .read_line(&mut line)
        .ok()?;
    Request::parse(line.trim())
}
