//! Output, error kinds, time formatting and process helpers shared by the
//! `rot` subcommands.

use std::ffi::CString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::common::fsutil;
use crate::common::lock::{Lock, ROT_LOCK};
use crate::common::process::{Cmd, describe_status};

use super::Ctx;

/// The operation was interrupted (Ctrl-C, SIGTERM, SIGHUP). Exit status 130.
#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Invalid arguments found after parsing. Exit status 2.
#[derive(Debug)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

pub fn usage(msg: impl Into<String>) -> anyhow::Error {
    UsageError(msg.into()).into()
}

/// A progress or result line on stderr.
pub fn note(msg: impl fmt::Display) {
    eprintln!("rot: {msg}");
}

pub fn warn(msg: impl fmt::Display) {
    eprintln!("rot: warning: {msg}");
}

/// Take the lock that serializes every Rot mutation.
pub fn take_lock() -> Result<Lock> {
    Lock::try_acquire(Path::new(ROT_LOCK))
}

/// Run a command attached to the terminal (its own output is the progress
/// display; `sudo` can prompt). The child stays in our foreground process
/// group, so Ctrl-C reaches it directly; the signal handler only records
/// the cancellation.
pub fn run_attached(ctx: &Ctx, cmd: &Cmd, what: &str) -> Result<()> {
    ctx.check_cancel()?;
    note(format_args!("running {}", cmd.display()));
    let status = cmd.run_attached(&ctx.cancel)?;
    if ctx.cancel.is_cancelled() || status.signal() == Some(libc::SIGINT) {
        ctx.cancel.cancel();
        return Err(Cancelled.into());
    }
    if !status.success() {
        bail!("{what} failed ({})", describe_status(status));
    }
    Ok(())
}

/// First 12 characters of a revision.
pub fn short_rev(rev: &str) -> &str {
    rev.get(..12).unwrap_or(rev)
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Proleptic Gregorian (year, month, day) of a day count since 1970-01-01
/// (H. Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

struct Utc {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

fn utc(secs: i64) -> Utc {
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    Utc {
        year,
        month,
        day,
        hour: (rem / 3_600) as u32,
        minute: (rem % 3_600 / 60) as u32,
        second: (rem % 60) as u32,
    }
}

/// `20261208T051230Z`: sortable, safe in file names.
pub fn utc_stamp(secs: i64) -> String {
    let t = utc(secs);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// `2026-12-08`.
pub fn utc_date(secs: i64) -> String {
    let t = utc(secs);
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

/// Rough age of a timestamp: "today", "1 day", "12 days".
pub fn age(then: i64) -> String {
    let days = (now_unix() - then).max(0) / 86_400;
    match days {
        0 => "less than a day old".to_string(),
        1 => "1 day old".to_string(),
        n => format!("{n} days old"),
    }
}

/// Whether the current user may write `path` (or create it, for a missing
/// file, in its parent directory). Uses access(2) with the real IDs, like
/// the kernel check `open` would make.
pub fn writable(path: &Path) -> bool {
    let target = if path.exists() {
        path
    } else {
        match path.parent() {
            Some(p) => p,
            None => return false,
        }
    };
    let Ok(c) = CString::new(target.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// `$XDG_STATE_HOME/rot`.
pub fn state_dir() -> Result<std::path::PathBuf> {
    Ok(fsutil::xdg_state_home()?.join("rot"))
}

/// Nix system of the running system (`x86_64-linux`, …).
pub fn current_system() -> String {
    fsutil::read_attr("/run/current-system/system")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}-linux", std::env::consts::ARCH))
}

/// Left-align `s` in a column of `width` characters.
pub fn pad(s: &str, width: usize) -> String {
    let n = s.chars().count();
    format!("{s}{}", " ".repeat(width.saturating_sub(n)))
}

pub fn human_bytes(n: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    const MIB: f64 = (1u64 << 20) as f64;
    let f = n as f64;
    if f >= GIB {
        format!("{:.1} GiB", f / GIB)
    } else {
        format!("{:.0} MiB", f / MIB)
    }
}

/// Available and total bytes of the file system holding `path`.
pub fn fs_space(path: &Path) -> std::io::Result<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes())?;
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c` is a valid C string and `st` a writable statvfs buffer.
    if unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: statvfs succeeded and filled the structure.
    let st = unsafe { st.assume_init() };
    let unit = st.f_frsize;
    Ok((st.f_bavail * unit, st.f_blocks * unit))
}

/// A private temporary file or directory of the invoking user, removed on drop.
pub struct Temp(pub PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = if self.0.is_dir() {
            fs::remove_dir_all(&self.0)
        } else {
            fs::remove_file(&self.0)
        };
    }
}

fn temp_path(name: &str, create: impl Fn(&Path) -> std::io::Result<()>) -> Result<Temp> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    for n in 0..100u32 {
        let path = base.join(format!("rot-{name}.{}-{n}", std::process::id()));
        match create(&path) {
            Ok(()) => return Ok(Temp(path)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
        }
    }
    bail!("could not create a temporary file in {}", base.display())
}

pub fn user_temp(name: &str, contents: &[u8]) -> Result<Temp> {
    let tmp = temp_path(name, |p| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(p)
            .map(drop)
    })?;
    let mut f = OpenOptions::new()
        .write(true)
        .open(&tmp.0)
        .with_context(|| format!("opening {}", tmp.0.display()))?;
    f.write_all(contents)
        .and_then(|()| f.sync_all())
        .with_context(|| format!("writing {}", tmp.0.display()))?;
    Ok(tmp)
}

pub fn user_temp_dir(name: &str) -> Result<Temp> {
    temp_path(name, |p| fs::DirBuilder::new().mode(0o700).create(p))
}
