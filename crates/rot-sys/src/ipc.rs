#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

#[derive(Clone, Copy, Debug)]
pub struct Peer {
    pub pid: u32,
    pub uid: u32,
}

impl Peer {
    pub fn exe(&self) -> Option<std::path::PathBuf> {
        exe_of(self.pid)
    }

    pub fn parent_exe(&self) -> Option<std::path::PathBuf> {
        let path = std::path::PathBuf::from(format!("/proc/{}/stat", self.pid));
        let stat = crate::fsutil::read_capped(&path, 4096).ok()?;
        let (_, after) = stat.rsplit_once(')')?;
        let ppid: u32 = after.split_whitespace().nth(1)?.parse().ok()?;
        exe_of(ppid)
    }
}

fn exe_of(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

pub fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    peer(s).map(|p| p.uid)
}

pub fn peer(s: &UnixStream) -> io::Result<Peer> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;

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
        return Err(io::Error::last_os_error());
    }
    Ok(Peer {
        pid: u32::try_from(cred.pid).unwrap_or(0),
        uid: cred.uid,
    })
}
