//! Standard streams of the MCP server.
//!
//! The protocol owns the original standard input and output; they move to
//! private close-on-exec descriptors. Descriptor 0 becomes /dev/null, so no
//! child can read protocol messages, and descriptor 1 is joined to standard
//! error, so stray output cannot corrupt the protocol. While a tool runs,
//! descriptors 1 and 2 point at two anonymous files: the command's report
//! and its messages (child processes included) become the tool's result.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// Most of the report kept in a result.
const REPORT_LIMIT: usize = 96 * 1024;
/// Most of the messages kept, from the end (build logs can be long).
const MESSAGES_LIMIT: usize = 32 * 1024;

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn dup_cloexec(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: fcntl(F_DUPFD_CLOEXEC) returns a new descriptor we own.
    let new = check(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) })?;
    // SAFETY: `new` is a fresh, valid descriptor owned by nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

fn dup_onto(from: RawFd, to: RawFd) -> io::Result<()> {
    // SAFETY: dup2 on descriptors that stay valid for the call.
    check(unsafe { libc::dup2(from, to) }).map(drop)
}

fn memfd(name: &std::ffi::CStr) -> io::Result<File> {
    // SAFETY: memfd_create with a valid NUL-terminated name.
    let fd = check(unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) })?;
    // SAFETY: `fd` is a fresh descriptor we own.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Take the protocol streams over and neutralize descriptors 0 and 1.
pub fn take_protocol() -> io::Result<(File, File)> {
    let input = File::from(dup_cloexec(0)?);
    let output = File::from(dup_cloexec(1)?);
    let null = File::options().read(true).write(true).open("/dev/null")?;
    dup_onto(null.as_raw_fd(), 0)?;
    dup_onto(2, 1)?;
    Ok((input, output))
}

/// What a command wrote while it ran.
pub struct Captured {
    pub report: String,
    pub messages: String,
}

/// Run `f` with descriptors 1 and 2 captured.
pub fn capture<T>(f: impl FnOnce() -> T) -> io::Result<(T, Captured)> {
    let mut out = memfd(c"rot-mcp-report")?;
    let mut err = memfd(c"rot-mcp-messages")?;
    let saved = dup_cloexec(2)?;
    io::stdout().flush()?;
    dup_onto(out.as_raw_fd(), 1)?;
    dup_onto(err.as_raw_fd(), 2)?;
    let value = f();
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    dup_onto(saved.as_raw_fd(), 2)?;
    dup_onto(saved.as_raw_fd(), 1)?;
    let report = read_all(&mut out)?;
    let messages = read_all(&mut err)?;
    Ok((
        value,
        Captured {
            report: head(&report, REPORT_LIMIT),
            messages: tail(&messages, MESSAGES_LIMIT),
        },
    ))
}

fn read_all(f: &mut File) -> io::Result<String> {
    f.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(super::super::nix::strip_ansi(&String::from_utf8_lossy(&bytes)).replace('\r', "\n"))
}

fn boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn head(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let cut = boundary(s, limit);
    format!("{}\n… ({} more bytes)", &s[..cut], s.len() - cut)
}

fn tail(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let cut = boundary(s, s.len() - limit);
    format!("… ({cut} earlier bytes)\n{}", &s[cut..])
}
