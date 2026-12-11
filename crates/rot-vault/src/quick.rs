use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use data_encoding::HEXLOWER;
use rot_kdbx::CompositeKey;
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};

const DIR: &str = "rot-secrets/quick";
const NAME: &str = "rot-secrets-quick";
const MAX_SEALED: usize = 64 << 10;
const MAX_HOURS: u32 = 24 * 7;

fn invalid(what: impl std::fmt::Display) -> VaultError {
    VaultError::Invalid(format!("Quick unlock: {what:#}"))
}

fn dir() -> Result<PathBuf> {
    let dir = fsutil::xdg_runtime_dir()
        .ok_or_else(|| invalid("XDG_RUNTIME_DIR is not set"))?
        .join(DIR);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(invalid)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(invalid)?;
    Ok(dir)
}

fn file(vault: &Path) -> Result<PathBuf> {
    let canonical = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    Ok(dir()?.join(format!(
        "{}.cred",
        HEXLOWER.encode(digest.get(..16).unwrap_or(&[]))
    )))
}

pub fn available(vault: &Path) -> bool {
    file(vault).is_ok_and(|f| f.is_file())
}

pub fn forget(vault: &Path) {
    if let Ok(f) = file(vault) {
        let _ = std::fs::remove_file(f);
    }
}

pub fn seal(vault: &Path, key: &CompositeKey, hours: u32) -> Result<()> {
    let raw = key
        .sealed()
        .ok_or_else(|| invalid("keys with a hardware key cannot be sealed"))?;
    let text = Secret::new(HEXLOWER.encode(&raw));
    let cmd = Cmd::tool("systemd-creds")
        .map_err(invalid)?
        .arg("--user")
        .arg("encrypt")
        .arg("--with-key=tpm2")
        .arg(format!("--name={NAME}"))
        .arg(format!("--not-after=+{}h", hours.clamp(1, MAX_HOURS)))
        .arg("-")
        .arg("-")
        .stdin_secret(text)
        .max_output(MAX_SEALED);
    let done = cmd
        .run_checked(&CancelToken::new(), "systemd-creds")
        .map_err(invalid)?;
    fsutil::atomic_write(&file(vault)?, &done.stdout, 0o600).map_err(invalid)
}

pub fn unseal(vault: &Path) -> Result<CompositeKey> {
    let path = file(vault)?;
    if !path.is_file() {
        return Err(invalid("there is no sealed key for this vault"));
    }
    let cmd = Cmd::tool("systemd-creds")
        .map_err(invalid)?
        .arg("--user")
        .arg("decrypt")
        .arg(format!("--name={NAME}"))
        .arg("--")
        .arg(&path)
        .arg("-")
        .max_output(MAX_SEALED);
    let done = match cmd.run_checked(&CancelToken::new(), "systemd-creds") {
        Ok(done) => done,
        Err(e) => {
            forget(vault);
            return Err(invalid(e));
        }
    };
    let text = std::str::from_utf8(&done.stdout).map_err(invalid)?;
    let raw = Zeroizing::new(HEXLOWER.decode(text.trim().as_bytes()).map_err(invalid)?);
    CompositeKey::from_sealed(&raw).map_err(invalid)
}
