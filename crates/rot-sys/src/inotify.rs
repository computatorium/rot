//! The inotify descriptor and its event records. `rot_core::watch` builds
//! the watching policy on it.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::ffi::{CString, OsString};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

pub const CLOSE_WRITE: u32 = libc::IN_CLOSE_WRITE;
pub const MOVED_TO: u32 = libc::IN_MOVED_TO;
pub const MOVED_FROM: u32 = libc::IN_MOVED_FROM;
pub const DELETE: u32 = libc::IN_DELETE;
pub const CREATE: u32 = libc::IN_CREATE;
pub const MODIFY: u32 = libc::IN_MODIFY;
pub const ATTRIB: u32 = libc::IN_ATTRIB;
pub const DELETE_SELF: u32 = libc::IN_DELETE_SELF;
pub const MOVE_SELF: u32 = libc::IN_MOVE_SELF;
pub const UNMOUNT: u32 = libc::IN_UNMOUNT;
pub const ONLYDIR: u32 = libc::IN_ONLYDIR;
pub const ISDIR: u32 = libc::IN_ISDIR;
pub const Q_OVERFLOW: u32 = libc::IN_Q_OVERFLOW;
pub const IGNORED: u32 = libc::IN_IGNORED;

/// One decoded inotify record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raw {
    pub wd: i32,
    pub mask: u32,
    pub name: Option<OsString>,
}

/// Decode a buffer read from an inotify descriptor.
pub fn parse_events(buf: &[u8]) -> Vec<Raw> {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    let word = |at: usize| -> [u8; 4] {
        buf.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; 4])
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i + HEAD <= buf.len() {
        let wd = i32::from_ne_bytes(word(i));
        let mask = u32::from_ne_bytes(word(i + 4));
        let len = u32::from_ne_bytes(word(i + 12)) as usize;
        let end = (i + HEAD + len).min(buf.len());
        let raw = buf.get(i + HEAD..end).unwrap_or(&[]);
        let raw = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        out.push(Raw {
            wd,
            mask,
            name: (!raw.is_empty()).then(|| OsString::from_vec(raw.to_vec())),
        });
        i += HEAD + len;
    }
    out
}

/// A non-blocking, close-on-exec inotify descriptor.
pub struct Inotify {
    fd: OwnedFd,
}

impl Inotify {
    pub fn new() -> io::Result<Inotify> {
        // SAFETY: plain syscall; the result is checked.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh, valid descriptor nobody else owns.
        Ok(Inotify {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Watch `path` for the events in `mask`; returns the watch descriptor.
    pub fn add_watch(&self, path: &Path, mask: u32) -> io::Result<i32> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("path contains a NUL byte"))?;
        // SAFETY: valid descriptor and NUL-terminated path.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        if wd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(wd)
    }

    /// Read pending records into `buf`; 0 when there are none.
    pub fn read(&self, buf: &mut [u8]) -> usize {
        // SAFETY: `buf` is valid for `buf.len()` bytes.
        let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        usize::try_from(n).unwrap_or(0)
    }
}
