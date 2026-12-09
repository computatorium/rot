//! Secrets (passwords, passphrases) that must never reach logs, process
//! arguments or files. They are only ever written to a child's stdin.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::fmt;

/// A secret string. `Debug`/`Display` never print the value; memory is
/// overwritten on drop.
#[derive(Clone, Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Secret(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// A secret from bytes that must be UTF-8 text; the bytes are
    /// overwritten whether or not they were accepted.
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

/// The secret in environment variable `var`, which is removed from the
/// environment so no child inherits it. `None` when unset or not UTF-8.
/// Call before any thread starts.
pub fn take_env(var: &str) -> Option<Secret> {
    let v = std::env::var(var).ok()?;
    // SAFETY: the caller runs before threads exist, so no other thread reads
    // the environment concurrently.
    unsafe { std::env::remove_var(var) };
    Some(Secret::new(v))
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        // Length-independent comparison is not needed here (local input),
        // but avoid early exit on the first differing byte anyway.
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

/// Overwrite bytes with zeros in a way the optimizer keeps (buffers that
/// held a secret before they are freed).
pub fn wipe_bytes(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: `x` is a valid, aligned, exclusive reference to a byte.
        unsafe { std::ptr::write_volatile(x, 0) };
    }
}

fn wipe(s: &mut String) {
    // SAFETY: zero bytes keep the buffer valid UTF-8.
    wipe_bytes(unsafe { s.as_bytes_mut() });
    s.clear();
}
