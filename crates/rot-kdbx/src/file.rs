use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use data_encoding::HEXLOWER;
use rot_sys::fsutil;
use rot_sys::lock::Lock;
use rot_sys::secret;
use zeroize::Zeroizing;

use crate::crypto::sha256;
use crate::error::{Error, Result};
use crate::key::CompositeKey;
use crate::limits::FILE_MAX_BYTES;
use crate::merge::{MergeReport, merge};
use crate::model::Database;

const LOCK_WAIT: Duration = Duration::from_secs(5);
const FILE_MODE: u32 = 0o600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub len: u64,
    pub mtime_ns: i128,
    pub ino: u64,
    pub digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backup {
    Off,
    Beside,
    Versions { dir: PathBuf, keep: u32 },
}

#[derive(Clone, Debug)]
pub struct VaultFile {
    pub path: PathBuf,
    pub identity: Identity,
}

#[derive(Clone, Debug)]
pub struct Upgrade {
    pub from: (u16, u16),
    pub to: (u16, u16),
    pub backup: PathBuf,
}

#[derive(Clone, Debug)]
pub struct SaveReport {
    pub merged: Option<MergeReport>,
    pub backup: Option<PathBuf>,
    pub upgrade: Option<Upgrade>,
}

fn format_of(bytes: &[u8]) -> Option<(u16, u16)> {
    let minor = bytes.get(8..10)?;
    let major = bytes.get(10..12)?;
    Some((
        u16::from_le_bytes([*major.first()?, *major.get(1)?]),
        u16::from_le_bytes([*minor.first()?, *minor.get(1)?]),
    ))
}

fn keep_original(path: &Path, previous: &[u8], from: (u16, u16)) -> Result<PathBuf> {
    let target = path.with_file_name(format!("{}.kdbx{}-backup.kdbx", stem(path), from.0));
    if fs::symlink_metadata(&target).is_err() {
        write_atomic(&target, previous)?;
    }
    Ok(target)
}

fn stat(path: &Path) -> io::Result<(u64, i128, u64)> {
    let m = fs::metadata(path)?;
    let mtime = i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec());
    Ok((m.len(), mtime, m.ino()))
}

fn read_file(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    secret::read_file(path, FILE_MAX_BYTES).map_err(|e| match e.kind() {
        io::ErrorKind::FileTooLarge => Error::TooLarge("the vault file"),
        _ => Error::Io(e),
    })
}

fn identity_of(path: &Path, bytes: &[u8]) -> Result<Identity> {
    let (len, mtime_ns, ino) = stat(path)?;
    Ok(Identity {
        len,
        mtime_ns,
        ino,
        digest: sha256(&[bytes]),
    })
}

pub fn load(path: &Path, key: &CompositeKey) -> Result<(Database, VaultFile)> {
    let bytes = read_file(path)?;
    let identity = identity_of(path, &bytes)?;
    let db = crate::open(&bytes, key)?;
    Ok((
        db,
        VaultFile {
            path: path.to_path_buf(),
            identity,
        },
    ))
}

pub fn changed(file: &VaultFile) -> Result<bool> {
    let (len, mtime_ns, ino) = stat(&file.path)?;
    let id = &file.identity;
    if len == id.len && mtime_ns == id.mtime_ns && ino == id.ino {
        return Ok(false);
    }
    Ok(sha256(&[&read_file(&file.path)?]) != id.digest)
}

fn lock_path(path: &Path) -> Result<PathBuf> {
    let dir = match fsutil::xdg_runtime_dir() {
        Some(d) => d,
        None => {
            let d = fsutil::xdg_state_home()
                .map_err(|e| Error::Io(io::Error::other(e.to_string())))?
                .join("rot")
                .join("secrets");
            fs::create_dir_all(&d)?;
            d
        }
    };
    let digest = sha256(&[path.as_os_str().as_encoded_bytes()]);
    let tag = HEXLOWER.encode(digest.get(..8).unwrap_or_default());
    Ok(dir.join(format!("rot-secrets-{tag}.lock")))
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "vault".into(), |s| s.to_string_lossy().into_owned())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    fsutil::atomic_write(path, bytes, FILE_MODE)
        .map_err(|e| Error::Io(io::Error::other(format!("{e:#}"))))
}

fn back_up(path: &Path, previous: &[u8], backup: &Backup) -> Result<Option<PathBuf>> {
    match backup {
        Backup::Off => Ok(None),
        Backup::Beside => {
            let target = path.with_file_name(format!("{}.old.kdbx", stem(path)));
            write_atomic(&target, previous)?;
            Ok(Some(target))
        }
        Backup::Versions { dir, keep } => {
            let name = format!("{}-{}", stem(path), rot_core::locale::utc_stamp());
            let target = dir.join(format!("{name}.kdbx"));
            write_atomic(&target, previous)?;
            prune(dir, &format!("{}-", stem(path)), *keep)?;
            Ok(Some(target))
        }
    }
}

fn prune(dir: &Path, prefix: &str, keep: u32) -> Result<()> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with(prefix) && n.ends_with(".kdbx")
            })
        })
        .collect();
    found.sort();
    let excess = found.len().saturating_sub(keep as usize);
    for old in found.into_iter().take(excess) {
        fs::remove_file(old)?;
    }
    Ok(())
}

pub fn conflict_copies(path: &Path) -> Vec<PathBuf> {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    let stem = stem(path);
    let suffix = name
        .strip_prefix(stem.as_str())
        .unwrap_or_default()
        .to_string();
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = read
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let Some(other) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                return false;
            };
            other != *name
                && other.ends_with(&suffix)
                && (other.starts_with(&format!("{stem}.sync-conflict-"))
                    || other.starts_with(&format!("{stem}_conflict-"))
                    || other.starts_with(&format!("{stem} (conflict "))
                    || (other.starts_with(&format!("{stem} ("))
                        && other.contains("conflicted copy")))
        })
        .collect();
    found.sort();
    found
}

pub fn save(
    db: &mut Database,
    key: &CompositeKey,
    file: &mut VaultFile,
    backup: &Backup,
) -> Result<SaveReport> {
    let _lock = Lock::acquire_timeout(&lock_path(&file.path)?, LOCK_WAIT)
        .map_err(|e| Error::Io(io::Error::other(format!("{e:#}"))))?;
    let exists = fs::metadata(&file.path).is_ok();
    let mut merged = None;
    let mut previous = None;
    if exists {
        let disk = read_file(&file.path)?;
        if changed(file)? {
            let other = match crate::open(&disk, key) {
                Err(Error::WrongKey) => return Err(Error::KeyChangedOnDisk),
                other => other?,
            };
            merged = Some(merge(db, &other, rot_core::fmt::now()));
        }
        previous = Some(disk);
    }
    let bytes = crate::write(db, key)?;
    let to = if crate::xml::write::needs_41(db) {
        (4, 1)
    } else {
        (4, 0)
    };
    let mut backed_up = None;
    let mut upgrade = None;
    if let Some(previous) = &previous {
        if let Some(from) = format_of(previous).filter(|v| v.0 < to.0) {
            upgrade = Some(Upgrade {
                from,
                to,
                backup: keep_original(&file.path, previous, from)?,
            });
        }
        if *backup != Backup::Off {
            backed_up = back_up(&file.path, previous, backup)?;
        }
    }
    write_atomic(&file.path, &bytes)?;
    file.identity = identity_of(&file.path, &bytes)?;
    db.version = to;
    Ok(SaveReport {
        merged,
        backup: backed_up,
        upgrade,
    })
}
