#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::env;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const DEFAULT_SUDO: &str = "/usr/bin/sudo";

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn search(dirs: &OsStr, name: &str) -> Option<PathBuf> {
    env::split_paths(dirs)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

pub fn find(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if name.contains('/') && !p.is_absolute() {
        return None;
    }
    if p.is_absolute() {
        return is_executable(p).then(|| p.to_path_buf());
    }
    if let Some(dirs) = env::var_os("ROT_TOOLS_PATH")
        && let Some(found) = search(&dirs, name)
    {
        return Some(found);
    }
    env::var_os("PATH").and_then(|dirs| search(&dirs, name))
}

pub fn require(name: &str) -> anyhow::Result<PathBuf> {
    find(name).ok_or_else(|| {
        anyhow::anyhow!("required program `{name}` was not found in the packaged tool set or PATH")
    })
}

pub fn sudo() -> PathBuf {
    env::var_os("ROT_SUDO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SUDO))
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}
