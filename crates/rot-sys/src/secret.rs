#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::fmt;
use std::ops::Deref;

#[derive(Clone, Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Secret(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn from_utf8(bytes: Vec<u8>) -> Option<Self> {
        match String::from_utf8(bytes) {
            Ok(s) => Some(Secret(s)),
            Err(e) => {
                let mut b = e.into_bytes();
                wipe_bytes(&mut b);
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
        self.0.push(c);
    }

    pub fn pop(&mut self) -> Option<char> {
        self.0.pop()
    }

    pub fn clear(&mut self) {
        wipe(&mut self.0);
    }
}

pub fn take_env(var: &str) -> Option<Secret> {
    let v = std::env::var(var).ok()?;

    unsafe { std::env::remove_var(var) };
    Some(Secret::new(v))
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

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

pub fn wipe_bytes(b: &mut [u8]) {
    for x in b.iter_mut() {
        unsafe { std::ptr::write_volatile(x, 0) };
    }
}

fn wipe(s: &mut String) {
    wipe_bytes(unsafe { s.as_bytes_mut() });
    s.clear();
}

pub fn harden_process() {
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

pub struct Pinned<T: AsRef<[u8]>>(T);

impl<T: AsRef<[u8]>> Pinned<T> {
    pub fn new(inner: T) -> Self {
        let bytes = inner.as_ref();
        if !bytes.is_empty() {
            unsafe { libc::mlock(bytes.as_ptr().cast(), bytes.len()) };
        }
        Pinned(inner)
    }
}

impl<T: AsRef<[u8]>> Deref for Pinned<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: AsRef<[u8]>> Drop for Pinned<T> {
    fn drop(&mut self) {
        let bytes = self.0.as_ref();
        if !bytes.is_empty() {
            unsafe { libc::munlock(bytes.as_ptr().cast(), bytes.len()) };
        }
    }
}
