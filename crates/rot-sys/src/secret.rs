use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::ptr::NonNull;

use zeroize::{Zeroize, Zeroizing};

use crate::sysconf;

#[derive(Clone, Default)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: String) -> Self {
        Secret(Zeroizing::new(value))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn from_utf8(bytes: Vec<u8>) -> Option<Self> {
        match String::from_utf8(bytes) {
            Ok(s) => Some(Secret::new(s)),
            Err(e) => {
                drop(Zeroizing::new(e.into_bytes()));
                None
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len_chars(&self) -> usize {
        self.0.chars().count()
    }

    pub fn push(&mut self, c: char) {
        self.0.reserve_wiped(c.len_utf8());
        self.0.push(c);
    }

    pub fn pop(&mut self) -> Option<char> {
        self.0.pop()
    }

    pub fn clear(&mut self) {
        self.0.zeroize();
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (self.0.as_bytes(), other.0.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

pub fn wipe_bytes(b: &mut [u8]) {
    b.zeroize();
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvNotCleared {
    pub var: String,
}

impl fmt::Display for EnvNotCleared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} could not be removed from the environment (the process already runs other threads or /proc is unreadable), so child processes would inherit it",
            self.var
        )
    }
}

impl std::error::Error for EnvNotCleared {}

pub fn take_env(var: &str) -> Result<Option<Secret>, EnvNotCleared> {
    let Ok(v) = std::env::var(var) else {
        return Ok(None);
    };
    if !only_thread() {
        return Err(EnvNotCleared { var: var.into() });
    }
    #[allow(
        unsafe_code,
        reason = "remove_var races only with other threads, and this process has none (checked above)"
    )]
    unsafe {
        std::env::remove_var(var)
    };
    Ok(Some(Secret::new(v)))
}

fn only_thread() -> bool {
    crate::fsutil::read_capped(Path::new("/proc/self/status"), 1 << 16).is_ok_and(|s| {
        s.lines()
            .filter_map(|l| l.strip_prefix("Threads:"))
            .any(|n| n.trim() == "1")
    })
}

pub fn harden_process() {
    use rustix::process::{DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit};
    let _ = setrlimit(
        Resource::Core,
        Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    );
    let _ = set_dumpable_behavior(DumpableBehavior::NotDumpable);
}

pub trait Grow {
    fn reserve_wiped(&mut self, extra: usize);
}

fn grown(len: usize, capacity: usize, extra: usize) -> Option<usize> {
    let need = len.checked_add(extra)?;
    (need > capacity).then(|| need.max(capacity.saturating_mul(2)).max(64))
}

impl Grow for Zeroizing<Vec<u8>> {
    fn reserve_wiped(&mut self, extra: usize) {
        if let Some(capacity) = grown(self.len(), self.capacity(), extra) {
            let mut next = Zeroizing::new(Vec::with_capacity(capacity));
            next.extend_from_slice(self);
            std::mem::swap(self, &mut next);
        }
    }
}

impl Grow for Zeroizing<String> {
    fn reserve_wiped(&mut self, extra: usize) {
        if let Some(capacity) = grown(self.len(), self.capacity(), extra) {
            let mut next = Zeroizing::new(String::with_capacity(capacity));
            next.push_str(self);
            std::mem::swap(self, &mut next);
        }
    }
}

#[derive(Default)]
pub struct WipedBuf(Zeroizing<Vec<u8>>);

impl WipedBuf {
    pub fn new() -> WipedBuf {
        WipedBuf::default()
    }

    pub fn into_inner(self) -> Zeroizing<Vec<u8>> {
        self.0
    }
}

impl Write for WipedBuf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.reserve_wiped(buf.len());
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const READ_CHUNK: usize = 16 << 10;

fn too_large(max: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!("the input is larger than the limit of {max} bytes"),
    )
}

pub fn read_wiped(reader: impl Read, max: u64) -> io::Result<Zeroizing<Vec<u8>>> {
    read_wiped_into(reader, max, Zeroizing::new(Vec::new()))
}

fn read_wiped_into(
    reader: impl Read,
    max: u64,
    mut out: Zeroizing<Vec<u8>>,
) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut limited = reader.take(max.saturating_add(1));
    let mut chunk = Zeroizing::new([0u8; READ_CHUNK]);
    loop {
        let n = match limited.read(chunk.as_mut_slice()) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let got = chunk.get(..n).unwrap_or_default();
        out.reserve_wiped(got.len());
        out.extend_from_slice(got);
        if out.len() as u64 > max {
            return Err(too_large(max));
        }
    }
    Ok(out)
}

pub fn read_file(path: &Path, max: u64) -> io::Result<Zeroizing<Vec<u8>>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > max {
        return Err(too_large(max));
    }
    let hint = usize::try_from(size).unwrap_or(0);
    read_wiped_into(file, max, Zeroizing::new(Vec::with_capacity(hint)))
}

pub struct LockedBytes {
    ptr: NonNull<u8>,
    len: usize,
    map: usize,
}

#[allow(
    unsafe_code,
    reason = "LockedBytes owns a private anonymous mapping of map bytes; len <= map"
)]
unsafe impl Send for LockedBytes {}
#[allow(
    unsafe_code,
    reason = "LockedBytes owns a private anonymous mapping of map bytes; len <= map"
)]
unsafe impl Sync for LockedBytes {}

#[allow(
    unsafe_code,
    reason = "LockedBytes owns a private anonymous mapping of map bytes; len <= map"
)]
impl LockedBytes {
    pub fn copy_of(bytes: &[u8]) -> io::Result<LockedBytes> {
        let page = usize::try_from(sysconf::page_size()).unwrap_or(4096);
        let map = bytes
            .len()
            .max(1)
            .div_ceil(page)
            .checked_mul(page)
            .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))?;

        let raw = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                map,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if raw == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let ptr = NonNull::new(raw.cast::<u8>())
            .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))?;

        unsafe {
            libc::madvise(raw, map, libc::MADV_DONTDUMP);
            libc::madvise(raw, map, libc::MADV_WIPEONFORK);
            libc::mlock(raw, map);
        }
        let mut locked = LockedBytes {
            ptr,
            len: bytes.len(),
            map,
        };
        if let Some(dest) = locked.mapping().get_mut(..bytes.len()) {
            dest.copy_from_slice(bytes);
        }
        Ok(locked)
    }

    pub fn as_bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn mapping(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.map) }
    }
}

impl fmt::Debug for LockedBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LockedBytes({} bytes)", self.len)
    }
}

#[allow(
    unsafe_code,
    reason = "LockedBytes owns a private anonymous mapping of map bytes; len <= map"
)]
impl Drop for LockedBytes {
    fn drop(&mut self) {
        self.mapping().zeroize();
        let raw = self.ptr.as_ptr().cast::<libc::c_void>();

        unsafe {
            libc::munlock(raw, self.map);
            libc::munmap(raw, self.map);
        }
    }
}

const PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn random_password(len: usize) -> Option<Secret> {
    let limit = 256 - (256 % PASSWORD_ALPHABET.len());
    let mut out = Zeroizing::new(String::with_capacity(len));
    let mut bytes = Zeroizing::new([0u8; 64]);
    while out.len() < len {
        rustix::rand::getrandom(&mut *bytes, rustix::rand::GetRandomFlags::empty()).ok()?;
        for b in bytes.iter() {
            if out.len() < len && usize::from(*b) < limit {
                out.push(char::from(
                    *PASSWORD_ALPHABET.get(usize::from(*b) % PASSWORD_ALPHABET.len())?,
                ));
            }
        }
    }
    Some(Secret::new(std::mem::take(&mut *out)))
}
