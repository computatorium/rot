use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rot_kdbx::file::Backup;
use rot_kdbx::yubikey::{Slot, YubiKey};
use rot_kdbx::{Argon2Variant, Cipher, CompositeKey, Kdf};
use rot_sys::fsutil;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};

const MAX_KEY_FILE: u64 = 1 << 20;
const BACKUPS_KEPT: u32 = 10;
const ARGON_MEMORY: u64 = 64 << 20;
const ARGON_LANES: usize = 4;
const ARGON_VERSION: u32 = 0x13;
const AES_ROUNDS: u64 = 100_000;

#[derive(Default)]
pub struct Credentials {
    pub password: Option<Secret>,
    pub key_file: Option<PathBuf>,
    pub yubikey: Option<Slot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KdfKind {
    Argon2id,
    Argon2d,
    AesKdf,
}

impl KdfKind {
    pub const ALL: [KdfKind; 3] = [KdfKind::Argon2id, KdfKind::Argon2d, KdfKind::AesKdf];

    pub fn of(kdf: &Kdf) -> KdfKind {
        match kdf {
            Kdf::Aes { .. } => KdfKind::AesKdf,
            Kdf::Argon2 {
                variant: Argon2Variant::D,
                ..
            } => KdfKind::Argon2d,
            Kdf::Argon2 { .. } => KdfKind::Argon2id,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            KdfKind::Argon2id => "Argon2id",
            KdfKind::Argon2d => "Argon2d",
            KdfKind::AesKdf => "AES-KDF",
        }
    }

    fn fresh(self) -> Result<Kdf> {
        let variant = match self {
            KdfKind::AesKdf => {
                let mut kdf = Kdf::Aes {
                    seed: [0; 32],
                    rounds: AES_ROUNDS,
                };
                kdf.reseed()?;
                return Ok(kdf);
            }
            KdfKind::Argon2d => Argon2Variant::D,
            KdfKind::Argon2id => Argon2Variant::Id,
        };
        let lanes = std::thread::available_parallelism().map_or(1, |n| n.get());
        let mut kdf = Kdf::Argon2 {
            variant,
            salt: Vec::new(),
            parallelism: u32::try_from(lanes.min(ARGON_LANES)).unwrap_or(1),
            memory: ARGON_MEMORY,
            iterations: 2,
            version: ARGON_VERSION,
            secret: None,
            assoc: None,
        };
        kdf.reseed()?;
        Ok(kdf)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Security {
    pub cipher: Cipher,
    pub kdf: KdfKind,
}

pub fn calibrated(current: &Kdf, kind: KdfKind, target: Duration) -> Result<Kdf> {
    let mut kdf = if KdfKind::of(current) == kind {
        let mut kept = current.clone();
        kept.reseed()?;
        kept
    } else {
        kind.fresh()?
    };
    kdf.calibrate(target);
    Ok(kdf)
}

pub fn read_key_file(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    fsutil::read_bytes_capped(path, MAX_KEY_FILE)
        .map(Zeroizing::new)
        .map_err(|e| {
            VaultError::Invalid(format!(
                "The key file {} cannot be read: {e}",
                path.display()
            ))
        })
}

pub fn compose(credentials: &Credentials, key_bytes: Option<&[u8]>) -> Result<CompositeKey> {
    let mut key = CompositeKey::new();
    if let Some(p) = &credentials.password {
        key = key.with_password(p);
    }
    if let Some(bytes) = key_bytes {
        key = key
            .with_key_file(bytes)
            .map_err(|e| VaultError::Invalid(format!("The key file cannot be used: {e}")))?;
    }
    if let Some(slot) = credentials.yubikey {
        key = key.with_challenge(Arc::new(YubiKey::new(slot)));
    }
    if key.is_empty() {
        return Err(VaultError::Invalid(
            "Enter a password or choose a key file.".into(),
        ));
    }
    Ok(key)
}

pub fn key(credentials: &Credentials) -> Result<CompositeKey> {
    let bytes = credentials
        .key_file
        .as_deref()
        .map(read_key_file)
        .transpose()?;
    compose(credentials, bytes.as_deref().map(Vec::as_slice))
}

pub fn backup(kind: &str) -> Result<Backup> {
    Ok(match kind {
        "off" => Backup::Off,
        "beside" => Backup::Beside,
        _ => {
            let dir = fsutil::xdg_state_home()
                .map_err(|e| VaultError::Invalid(format!("{e:#}")))?
                .join("rot")
                .join("secrets")
                .join("backups");
            std::fs::create_dir_all(&dir)?;
            Backup::Versions {
                dir,
                keep: BACKUPS_KEPT,
            }
        }
    })
}
