use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

use rustix::fs::inotify;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raw {
    pub wd: i32,
    pub mask: u32,
    pub name: Option<OsString>,
}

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

pub struct Inotify {
    fd: OwnedFd,
}

impl Inotify {
    pub fn new() -> io::Result<Inotify> {
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
        Ok(Inotify { fd })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn add_watch(&self, path: &Path, mask: u32) -> io::Result<i32> {
        Ok(inotify::add_watch(
            &self.fd,
            path,
            inotify::WatchFlags::from_bits_retain(mask),
        )?)
    }

    pub fn read(&self, buf: &mut [u8]) -> usize {
        rustix::io::read(&self.fd, buf).unwrap_or(0)
    }
}
