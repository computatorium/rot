use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use rot_core::usage;
use rot_sys::secret::Secret;
use rot_sys::term::NoEcho;
use rot_vault::unlock::{self, Credentials};
use rot_vault::{Backup, CompositeKey, Session};
use zeroize::Zeroizing;

use super::Ctx;

const MAX_SECRET: usize = 16 * 1024;

pub fn read_line(reader: &mut impl Read) -> Result<Secret> {
    let mut buf: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(MAX_SECRET));
    let mut byte = [0u8; 1];
    while reader.read(&mut byte)? == 1 {
        let [b] = byte;
        if b == b'\n' {
            break;
        }
        if buf.len() >= MAX_SECRET {
            bail!("the secret is too long");
        }
        buf.push(b);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Secret::from_utf8(std::mem::take(&mut *buf)).ok_or_else(|| anyhow!("the secret is not text"))
}

fn open_tty() -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()
}

fn prompt_on(tty: &File, label: &str) -> Result<Secret> {
    let guard = NoEcho::new(tty)?;
    let mut out = tty;
    write!(out, "{label}")?;
    out.flush()?;
    let secret = read_line(&mut &*tty);
    drop(guard);
    writeln!(out)?;
    secret
}

fn from_fd(fd: u32) -> Result<Secret> {
    let mut file =
        File::open(format!("/proc/self/fd/{fd}")).with_context(|| format!("reading fd {fd}"))?;
    read_line(&mut file)
}

pub fn ask(label: &str) -> Result<Secret> {
    match open_tty() {
        Some(tty) => prompt_on(&tty, label),
        None => usage!("there is no terminal to ask on; pass --password-fd"),
    }
}

pub fn ask_once(label: &str) -> Result<Secret> {
    match open_tty() {
        Some(tty) => prompt_on(&tty, label),
        None => read_line(&mut File::open("/dev/stdin").context("reading standard input")?),
    }
}

pub fn ask_new(label: &str) -> Result<Secret> {
    match open_tty() {
        Some(tty) => {
            let first = prompt_on(&tty, label)?;
            let again = prompt_on(&tty, "Repeat it: ")?;
            if first != again {
                bail!("the two entries differ");
            }
            Ok(first)
        }
        None => read_line(&mut File::open("/dev/stdin").context("reading standard input")?),
    }
}

pub fn compose(password: Option<&Secret>, key_file: Option<&Path>) -> Result<CompositeKey> {
    if password.is_none() && key_file.is_none() {
        usage!("a vault needs a password or a key file");
    }
    Ok(unlock::key(&Credentials {
        password: password.cloned(),
        key_file: key_file.map(Path::to_path_buf),
        yubikey: None,
    })?)
}

impl Ctx {
    pub fn vault_path(&self) -> Result<PathBuf> {
        if let Some(p) = &self.global.vault {
            return Ok(p.clone());
        }
        match self.config.vault.path.as_str() {
            "" => usage!("no vault chosen: pass --vault or set vault.path in the configuration"),
            p => Ok(PathBuf::from(p)),
        }
    }

    pub fn key_file(&self) -> Option<PathBuf> {
        self.global.key_file.clone().or_else(|| {
            Some(self.config.vault.key_file.as_str())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        })
    }

    pub fn backup(&self) -> Result<Backup> {
        Ok(unlock::backup(&self.config.vault.backup)?)
    }

    pub fn current_password(&self) -> Result<Option<Secret>> {
        if self.global.no_password {
            return Ok(None);
        }
        match self.global.password_fd {
            Some(fd) => from_fd(fd).map(Some),
            None => ask("Vault password: ").map(Some),
        }
    }

    pub fn current_key(&self) -> Result<CompositeKey> {
        compose(
            self.current_password()?.as_ref(),
            self.key_file().as_deref(),
        )
    }

    pub fn session(&self) -> Result<Session> {
        let path = self.vault_path()?;
        let key = self.current_key()?;
        Ok(Session::open(&path, key, self.backup()?)?)
    }

    pub fn new_password(&self) -> Result<Option<Secret>> {
        if self.global.no_password {
            return Ok(None);
        }
        match self.global.password_fd {
            Some(fd) => from_fd(fd).map(Some),
            None => ask_new("New vault password: ").map(Some),
        }
    }
}
