#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use zeroize::Zeroizing;

const STAT_MAX: u64 = 4096;
const FDINFO_MAX: u64 = 4096;
const MAX_ANCESTORS: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct Peer {
    pub pid: u32,
    pub uid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub exe: PathBuf,
    pub parent_exe: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caller {
    pub exe: Option<PathBuf>,
    pub ancestors: Vec<PathBuf>,
    pub scope: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Big,
    Native,
}

pub fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    peer(s).map(|p| p.uid)
}

fn sockopt<T>(s: &UnixStream, option: libc::c_int, value: &mut T) -> io::Result<()> {
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<T>())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            std::ptr::from_mut(value).cast(),
            &mut len,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn peer(s: &UnixStream) -> io::Result<Peer> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    sockopt(s, libc::SO_PEERCRED, &mut cred)?;
    Ok(Peer {
        pid: u32::try_from(cred.pid).unwrap_or(0),
        uid: cred.uid,
    })
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, what.to_string())
}

fn exe_of(pid: u32) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
}

fn parent_of(pid: u32) -> io::Result<u32> {
    let stat = crate::fsutil::read_capped(Path::new(&format!("/proc/{pid}/stat")), STAT_MAX)
        .map_err(|_| invalid("the peer process is gone"))?;
    let (_, after) = stat
        .rsplit_once(')')
        .ok_or_else(|| invalid("unreadable process status"))?;
    after
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| invalid("unreadable process status"))
}

fn pidfd_of_peer(s: &UnixStream) -> io::Result<OwnedFd> {
    let mut fd: RawFd = -1;
    sockopt(s, libc::SO_PEERPIDFD, &mut fd)?;
    if fd < 0 {
        return Err(invalid("the kernel gave no process handle for the peer"));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn pidfd_open(pid: u32) -> io::Result<OwnedFd> {
    let pid = libc::pid_t::try_from(pid).map_err(|_| invalid("bad process id"))?;
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    let fd = RawFd::try_from(fd).map_err(|_| io::Error::last_os_error())?;
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn still(fd: &OwnedFd, pid: u32) -> bool {
    let info = Path::new("/proc/self/fdinfo").join(fd.as_raw_fd().to_string());
    crate::fsutil::read_capped(&info, FDINFO_MAX).is_ok_and(|text| {
        text.lines()
            .filter_map(|l| l.strip_prefix("Pid:"))
            .any(|v| v.trim() == pid.to_string())
    })
}

fn scope_of(pid: u32) -> io::Result<String> {
    let text = crate::fsutil::read_capped(Path::new(&format!("/proc/{pid}/cgroup")), STAT_MAX)
        .map_err(|_| invalid("the peer process is gone"))?;
    Ok(text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or_default()
        .to_string())
}

pub fn peer_exe(s: &UnixStream) -> io::Result<PathBuf> {
    let pid = peer(s)?.pid;
    let own = pidfd_of_peer(s)?;
    let exe = exe_of(pid)?;
    if !still(&own, pid) {
        return Err(invalid("the peer process changed while it was checked"));
    }
    Ok(exe)
}

pub fn caller(s: &UnixStream) -> io::Result<Caller> {
    let pid = peer(s)?.pid;
    let own = pidfd_of_peer(s)?;
    let exe = exe_of(pid).ok();
    let scope = scope_of(pid)?;
    let mut ancestors = Vec::new();
    let mut at = parent_of(pid).ok();
    while let Some(p) = at.filter(|p| *p > 1 && ancestors.len() < MAX_ANCESTORS) {
        match exe_of(p) {
            Ok(e) => ancestors.push(e),
            Err(_) => break,
        }
        at = parent_of(p).ok();
    }
    if !still(&own, pid) {
        return Err(invalid("the peer process changed while it was checked"));
    }
    Ok(Caller {
        exe,
        ancestors,
        scope,
    })
}

pub fn process(s: &UnixStream) -> io::Result<Process> {
    let pid = peer(s)?.pid;
    let own = pidfd_of_peer(s)?;
    let parent = parent_of(pid)?;
    let parent_fd = pidfd_open(parent)?;
    let exe = exe_of(pid)?;
    let parent_exe = exe_of(parent)?;
    if !still(&own, pid) || !still(&parent_fd, parent) || parent_of(pid)? != parent {
        return Err(invalid("the peer process changed while it was checked"));
    }
    Ok(Process { exe, parent_exe })
}

pub fn read_frame(
    from: &mut impl Read,
    max: usize,
    order: Order,
) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let mut len = [0u8; 4];
    match from.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = match order {
        Order::Big => u32::from_be_bytes(len),
        Order::Native => u32::from_ne_bytes(len),
    };
    let len = usize::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    if len == 0 || len > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message size out of bounds",
        ));
    }
    let mut body = Zeroizing::new(vec![0u8; len]);
    from.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn write_frame(to: &mut impl Write, body: &[u8], order: Order) -> io::Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let len = match order {
        Order::Big => len.to_be_bytes(),
        Order::Native => len.to_ne_bytes(),
    };
    to.write_all(&len)?;
    to.write_all(body)?;
    to.flush()
}

pub struct Listener {
    inner: UnixListener,
}

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Listener {
    pub fn bind(path: &Path) -> io::Result<Listener> {
        if path.exists() {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("another program listens on {}", path.display()),
                ));
            }
            std::fs::remove_file(path)?;
        }
        let inner = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener { inner })
    }

    pub fn serve<F>(self, name: &str, max_clients: usize, handle: F) -> io::Result<()>
    where
        F: Fn(UnixStream, Peer) + Send + Sync + 'static,
    {
        let handle = Arc::new(handle);
        let clients = Arc::new(AtomicUsize::new(0));
        let client_name = format!("{name}-client");
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                for stream in self.inner.incoming().flatten() {
                    let Ok(peer) = peer(&stream) else { continue };
                    if peer.uid != crate::user::euid() {
                        continue;
                    }
                    if clients.fetch_add(1, Ordering::SeqCst) >= max_clients {
                        clients.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let slot = Slot(clients.clone());
                    let handle = handle.clone();
                    let spawned =
                        std::thread::Builder::new()
                            .name(client_name.clone())
                            .spawn(move || {
                                let _slot = slot;
                                handle(stream, peer);
                            });
                    drop(spawned);
                }
            })
            .map(drop)
    }
}
