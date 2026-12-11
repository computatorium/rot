#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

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

    let tmp: PathBuf = dir.join(format!(
        ".rot-tmp-{}-{}",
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

pub const READ_OPT_MAX: u64 = 16 << 20;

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
    #[expect(
        clippy::disallowed_methods,
        reason = "the implementation of the bounded whole-file read"
    )]
    let read = fs::read_to_string(path);
    match read {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn read_capped(path: &Path, max: u64) -> Result<String> {
    let buf =
        read_bytes_capped(path, max).with_context(|| format!("reading {}", path.display()))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn read_bytes_capped(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    read_bytes_into(path, max, &mut buf)?;
    Ok(buf)
}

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
        text.split_once('\n')
            .map_or("", |(_, rest)| rest)
            .to_string()
    } else {
        text.into_owned()
    })
}

pub fn read_attr(path: impl AsRef<Path>) -> Option<String> {
    read_bytes_capped(path.as_ref(), 1 << 16).ok().map(|b| {
        String::from_utf8_lossy(&b)
            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .to_string()
    })
}

pub fn write_attr(path: impl AsRef<Path>, value: &str) -> io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .write_all(value.as_bytes())
}

pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME is not set"))
}

pub fn xdg_config_home() -> Result<PathBuf> {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

pub fn xdg_state_home() -> Result<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state")
}

pub fn xdg_data_home() -> Result<PathBuf> {
    xdg_dir("XDG_DATA_HOME", ".local/share")
}

pub fn xdg_cache_home() -> Result<PathBuf> {
    xdg_dir("XDG_CACHE_HOME", ".cache")
}

pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            let key = k.trim().strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            let v = v.trim().trim_matches('"');
            let path = match v.strip_prefix("$HOME") {
                Some("") => home.to_path_buf(),
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None if v.starts_with('/') => PathBuf::from(v),
                None => return None,
            };
            Some((key.to_string(), path))
        })
        .collect()
}

pub fn user_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    let cfg = xdg_config_home().unwrap_or_else(|_| home.join(".config"));
    let text = read_capped(&cfg.join("user-dirs.dirs"), 1 << 20).unwrap_or_default();
    parse_user_dirs(&text, home)
}

pub fn user_dir(key: &str) -> Option<PathBuf> {
    let home = home().ok()?;
    user_dirs(&home)
        .into_iter()
        .find(|(k, p)| k == key && *p != home)
        .map(|(_, p)| p)
}

pub fn xdg_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn xdg_config_dirs() -> Vec<PathBuf> {
    xdg_list("XDG_CONFIG_DIRS", "/etc/xdg")
}

pub fn xdg_data_dirs() -> Vec<PathBuf> {
    xdg_list("XDG_DATA_DIRS", "/usr/local/share:/usr/share")
}

pub fn xdg_current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|v| {
            v.split(':')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn xdg_config_dirs_raw() -> Option<String> {
    std::env::var("XDG_CONFIG_DIRS").ok()
}

fn xdg_list(var: &str, fallback: &str) -> Vec<PathBuf> {
    let v = std::env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    v.split(':')
        .filter(|s| s.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

fn xdg_dir(var: &str, fallback: &str) -> Result<PathBuf> {
    if let Some(v) = std::env::var_os(var) {
        let p = PathBuf::from(v);
        if p.is_absolute() {
            return Ok(p);
        }
    }
    Ok(home()?.join(fallback))
}

pub fn create_new(path: &Path, mode: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .mode(mode)
        .open(path)
}

pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (cf, ct) = (c(from)?, c(to)?);
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            cf.as_ptr(),
            libc::AT_FDCWD,
            ct.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP) => {
            if fs::symlink_metadata(from)?.is_dir() {
                if fs::symlink_metadata(to).is_ok() {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
                return fs::rename(from, to);
            }
            fs::hard_link(from, to)?;
            fs::remove_file(from)
        }
        _ => Err(e),
    }
}

pub fn open_nofollow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

pub fn open_probe(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(path)
}

pub fn open_exclusive(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EXCL)
        .open(path)
}

pub fn is_sticky_dir(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
}

pub fn dev_numbers(rdev: u64) -> (u32, u32) {
    (libc::major(rdev), libc::minor(rdev))
}

pub fn mkfifo(path: &Path, mode: u32) -> io::Result<()> {
    let c = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;

    if unsafe { libc::mkfifo(c.as_ptr(), mode) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn free_bytes(path: &Path) -> Result<u64> {
    space(path).map(|(free, _)| free)
}

fn with_cstr<T>(path: &Path, f: impl FnOnce(*const libc::c_char) -> T) -> io::Result<T> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut buf = [0u8; libc::PATH_MAX as usize];
    let dst = buf
        .get_mut(..bytes.len())
        .ok_or_else(|| io::Error::from_raw_os_error(libc::ENAMETOOLONG))?;
    dst.copy_from_slice(bytes);
    if bytes.len() >= libc::PATH_MAX as usize {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    Ok(f(buf.as_ptr().cast()))
}

pub fn try_space(path: &Path) -> io::Result<(u64, u64)> {
    with_cstr(path, |c| {
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c, &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            st.f_bavail.saturating_mul(st.f_frsize),
            st.f_blocks.saturating_mul(st.f_frsize),
        ))
    })?
}

pub fn space(path: &Path) -> Result<(u64, u64)> {
    try_space(path).with_context(|| format!("statvfs {}", path.display()))
}

#[derive(Debug, Default)]
pub struct DirNames {
    bytes: Vec<u8>,
    ranges: Vec<(usize, usize)>,
}

impl DirNames {
    pub fn new() -> DirNames {
        DirNames::default()
    }

    pub fn scan(&mut self, dir: &Path) -> io::Result<()> {
        self.bytes.clear();
        self.ranges.clear();
        with_cstr(dir, |c| {
            let d = unsafe { libc::opendir(c) };
            if d.is_null() {
                return Err(io::Error::last_os_error());
            }
            loop {
                let ent = unsafe { libc::readdir(d) };
                if ent.is_null() {
                    break;
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) }.to_bytes();
                if name == b"." || name == b".." {
                    continue;
                }
                let start = self.bytes.len();
                self.bytes.extend_from_slice(name);
                self.ranges.push((start, self.bytes.len()));
            }
            unsafe { libc::closedir(d) };
            Ok(())
        })?
    }

    pub fn sort(&mut self) {
        let bytes = &self.bytes;
        self.ranges.sort_unstable_by(|a, b| {
            bytes
                .get(a.0..a.1)
                .unwrap_or_default()
                .cmp(bytes.get(b.0..b.1).unwrap_or_default())
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        self.ranges
            .iter()
            .filter_map(|&(a, b)| self.bytes.get(a..b))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub target: PathBuf,
    pub fstype: String,
    pub source: String,
}

pub fn unescape_octal_into(s: &str, out: &mut Vec<u8>) {
    let mut rest = s.as_bytes();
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
}

pub fn unescape_octal(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    unescape_octal_into(s, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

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

pub fn mounts() -> Vec<Mount> {
    read_capped(Path::new("/proc/self/mountinfo"), 4 << 20)
        .map(|t| parse_mountinfo(&t))
        .unwrap_or_default()
}

pub fn read_bytes_into(path: &Path, max: u64, buf: &mut Vec<u8>) -> io::Result<()> {
    use std::io::Read;
    buf.clear();
    File::open(path)?.take(max).read_to_end(buf)?;
    Ok(())
}

pub fn each_mount(
    text: &mut Vec<u8>,
    target: &mut Vec<u8>,
    mut each: impl FnMut(&Path, &str, &str),
) {
    if read_bytes_into(Path::new("/proc/self/mountinfo"), 4 << 20, text).is_err() {
        return;
    }
    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };
    for line in text.lines() {
        let mut fields = line.split(' ');
        let Some(raw_target) = fields.nth(4) else {
            continue;
        };
        let mut rest = fields.skip_while(|f| *f != "-").skip(1);
        let (Some(fstype), Some(source)) = (rest.next(), rest.next()) else {
            continue;
        };
        target.clear();
        unescape_octal_into(raw_target, target);
        each(
            Path::new(std::ffi::OsStr::from_bytes(target)),
            fstype,
            source,
        );
    }
}

pub fn link_name_into(path: &Path, out: &mut Vec<u8>) -> io::Result<()> {
    let mut buf = [0u8; libc::PATH_MAX as usize];
    let n = with_cstr(path, |c| {
        let n = unsafe { libc::readlink(c, buf.as_mut_ptr().cast(), buf.len()) };
        usize::try_from(n).map_err(|_| io::Error::last_os_error())
    })??;
    let target = buf.get(..n).unwrap_or_default();
    let name = target.rsplit(|b| *b == b'/').next().unwrap_or_default();
    out.clear();
    out.extend_from_slice(name);
    Ok(())
}
