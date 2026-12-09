//! Small filesystem helpers.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Write a file atomically: a fresh temporary file in the same directory
/// (created exclusively, never following symlinks), fsync, rename, fsync
/// the directory. Creates parent directories.
///
/// If `path` is a symlink (e.g. managed by a dotfile tool) the link is kept
/// and its target is replaced. An existing file keeps its permissions;
/// `mode` applies to new files.
pub fn atomic_write(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let path = match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let target = fs::read_link(path)?;
            let base = path.parent().unwrap_or(Path::new("/"));
            base.join(target)
        }
        _ => path.to_path_buf(),
    };
    let mode = fs::metadata(&path).map_or(mode, |m| m.permissions().mode() & 0o7777);
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp: PathBuf = dir.join(format!(
        ".{name}.tmp-{}-{}-{nanos:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(contents)?;
        // The umask may have narrowed the creation mode.
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Largest file [`read_opt`] reads: configuration and state files are
/// small; anything bigger is a mistake, not something to load into memory.
pub const READ_OPT_MAX: u64 = 16 << 20;

/// Read a (configuration or state) file to a string, returning `None` if it
/// does not exist. Files over [`READ_OPT_MAX`] are an error.
pub fn read_opt(path: &Path) -> Result<Option<String>> {
    match fs::metadata(path) {
        Ok(m) if m.len() > READ_OPT_MAX => anyhow::bail!(
            "{} is {} bytes; configuration files over {} bytes are refused",
            path.display(),
            m.len(),
            READ_OPT_MAX
        ),
        _ => {}
    }
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Read at most `max` bytes from the start of a file (lossy UTF-8), for
/// files that are normally small but must never exhaust memory when they
/// are not (state files, configuration someone else wrote).
pub fn read_capped(path: &Path, max: u64) -> Result<String> {
    use std::io::Read;
    let f = File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut buf = Vec::new();
    f.take(max)
        .read_to_end(&mut buf)
        .with_context(|| format!("reading {}", path.display()))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The last `max` bytes of a file (lossy UTF-8), starting at the first
/// complete line, for logs that grow without bound (`pacman.log`).
pub fn read_tail(path: &Path, max: u64) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    Ok(if start > 0 {
        // Drop the partial first line.
        text.split_once('\n')
            .map_or("", |(_, rest)| rest)
            .to_string()
    } else {
        text.into_owned()
    })
}

/// Read a sysfs/procfs attribute, trimmed; `None` when absent or unreadable.
pub fn read_attr(path: impl AsRef<Path>) -> Option<String> {
    fs::read(path.as_ref()).ok().map(|b| {
        String::from_utf8_lossy(&b)
            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .to_string()
    })
}

/// `$XDG_CONFIG_HOME` or `~/.config`.
pub fn xdg_config_home() -> Result<PathBuf> {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME` or `~/.local/state`.
pub fn xdg_state_home() -> Result<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state")
}

fn xdg_dir(var: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(v) = std::env::var_os(var) {
        let p = PathBuf::from(v);
        if p.is_absolute() {
            return Ok(p);
        }
    }
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME is not set"))?;
    Ok(PathBuf::from(home).join(fallback))
}

/// Bytes available to unprivileged users on the filesystem holding `path`.
pub fn free_bytes(path: &Path) -> Result<u64> {
    space(path).map(|(free, _)| free)
}

/// (available to unprivileged users, total size) in bytes of the
/// filesystem holding `path`.
pub fn space(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .with_context(|| format!("{} contains a NUL byte", path.display()))?;
    // SAFETY: zeroed statvfs is a valid out-parameter; `c` is NUL-terminated.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the duration of the call.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("statvfs {}", path.display()));
    }
    // Both fields are u64 on Rot's 64-bit targets (x86_64, aarch64).
    Ok((
        st.f_bavail.saturating_mul(st.f_frsize),
        st.f_blocks.saturating_mul(st.f_frsize),
    ))
}

/// One line of `/proc/self/mountinfo`: mount point and filesystem type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub target: PathBuf,
    pub fstype: String,
    pub source: String,
}

/// Unescape `\040`-style octal escapes used by the kernel in mount paths.
pub fn unescape_octal(s: &str) -> String {
    let mut rest = s.as_bytes();
    let mut out = Vec::with_capacity(rest.len());
    while let Some((&c, tail)) = rest.split_first() {
        if c == b'\\'
            && let [a, b, d, ..] = *tail
            && [a, b, d].iter().all(|x| (b'0'..=b'7').contains(x))
        {
            out.push((a - b'0') * 64 + (b - b'0') * 8 + (d - b'0'));
            rest = tail.get(3..).unwrap_or_default();
        } else {
            out.push(c);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse `/proc/self/mountinfo` text.
pub fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            let sep = f.iter().position(|x| *x == "-")?;
            Some(Mount {
                target: PathBuf::from(unescape_octal(f.get(4)?)),
                fstype: (*f.get(sep + 1)?).to_string(),
                source: unescape_octal(f.get(sep + 2)?),
            })
        })
        .collect()
}

/// The current mount table (empty if it cannot be read).
pub fn mounts() -> Vec<Mount> {
    read_capped(Path::new("/proc/self/mountinfo"), 4 << 20)
        .map(|t| parse_mountinfo(&t))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_keeps_links_and_modes() {
        let d = std::env::temp_dir().join(format!("rot-sys-aw-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let real = d.join("real.toml");
        let link = d.join("link.toml");
        atomic_write(&real, b"a", 0o600).unwrap();
        std::os::unix::fs::symlink("real.toml", &link).unwrap();
        atomic_write(&link, b"b", 0o644).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&real).unwrap(), b"b");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::read_dir(&d).unwrap().count(),
            2,
            "no temporary files left"
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn bounded_reads() {
        let d = std::env::temp_dir().join(format!("rot-sys-tail-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let f = d.join("log");
        fs::write(&f, "first line\nsecond\nthird\n").unwrap();
        assert_eq!(read_tail(&f, 1000).unwrap(), "first line\nsecond\nthird\n");
        assert_eq!(read_tail(&f, 10).unwrap(), "third\n");
        assert_eq!(read_capped(&f, 5).unwrap(), "first");
        assert!(read_tail(&d.join("missing"), 10).is_err());
        let m = parse_mountinfo(
            "22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/vda3 rw\n\
             30 22 254:2 / /efi rw - vfat /dev/vda2 rw,fmask=0077\n\
             31 22 0:5 / /mnt/a\\040b rw - ext4 /dev/x rw\n\
             garbage\n",
        );
        assert_eq!(m.len(), 3);
        assert_eq!(m[1].target, Path::new("/efi"));
        assert_eq!(m[1].fstype, "vfat");
        assert_eq!(m[2].target, Path::new("/mnt/a b"));
        assert_eq!(unescape_octal("a\\0"), "a\\0");
        fs::remove_dir_all(&d).unwrap();
    }
}
