use std::collections::HashSet;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use data_encoding::{BASE64, BASE64_NOPAD};
use rot_kdbx::keeagent::{self, Location, Settings};
use rot_kdbx::{Entry, Uuid};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::{Cmd, Finished};
use rot_sys::secret::Secret;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{self, Result, VaultError};
use crate::paths;
use crate::view::{PASSWORD, TITLE};

pub const SETTINGS_ATTACHMENT: &str = "KeeAgent.settings";

const OPENSSH_MAGIC: &[u8] = b"openssh-key-v1\0";
const KEY_FILE_CAP: u64 = 1 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Askpass<'a> {
    pub program: &'a Path,
    pub marker: &'a str,
}

#[derive(Clone, Debug)]
pub struct SshEntry {
    pub id: Uuid,
    pub path: String,
    pub title: String,
    pub settings: Settings,
    pub fingerprint: Option<String>,
    pub encrypted: bool,
}

pub fn default_settings(attachment: &str) -> Settings {
    Settings {
        allow_use: true,
        add_at_open: false,
        remove_at_close: false,
        confirm: false,
        lifetime: None,
        save_to_temp_file: false,
        location: Location::Attachment(attachment.to_string()),
    }
}

pub fn settings_of(entry: &Entry) -> Option<Settings> {
    let found = entry
        .attachments
        .iter()
        .find(|a| a.name == SETTINGS_ATTACHMENT)?;
    keeagent::parse(&found.binary.data).ok()
}

struct Header {
    encrypted: bool,
    public: Vec<u8>,
}

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = bytes.split_at_checked(n)?;
    *bytes = tail;
    Some(head)
}

fn take_u32(bytes: &mut &[u8]) -> Option<usize> {
    let raw: [u8; 4] = take(bytes, 4)?.try_into().ok()?;
    usize::try_from(u32::from_be_bytes(raw)).ok()
}

fn take_string<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = take_u32(bytes)?;
    take(bytes, n)
}

fn header(key: &[u8]) -> Option<Header> {
    let text = std::str::from_utf8(key).ok()?;
    let body: Zeroizing<String> =
        Zeroizing::new(text.lines().filter(|l| !l.starts_with("-----")).collect());
    let raw = Zeroizing::new(BASE64.decode(body.trim().as_bytes()).ok()?);
    let mut rest = raw.strip_prefix(OPENSSH_MAGIC)?;
    let cipher = take_string(&mut rest)?;
    take_string(&mut rest)?;
    take_string(&mut rest)?;
    if take_u32(&mut rest)? != 1 {
        return None;
    }
    Some(Header {
        encrypted: cipher != b"none",
        public: take_string(&mut rest)?.to_vec(),
    })
}

fn legacy_encrypted(key: &[u8]) -> bool {
    String::from_utf8_lossy(key).contains("ENCRYPTED")
}

fn fingerprint(public: &[u8]) -> String {
    format!("SHA256:{}", BASE64_NOPAD.encode(&Sha256::digest(public)))
}

fn public_line(public: &[u8], comment: &str) -> Option<String> {
    let mut rest = public;
    let kind = std::str::from_utf8(take_string(&mut rest)?).ok()?;
    Some(format!("{kind} {} {comment}", BASE64.encode(public)))
}

fn key_bytes(entry: &Entry, settings: &Settings) -> Result<Zeroizing<Vec<u8>>> {
    match &settings.location {
        Location::Attachment(name) => entry
            .attachments
            .iter()
            .find(|a| a.name == *name)
            .map(|a| Zeroizing::new(a.binary.data.to_vec()))
            .ok_or_else(|| VaultError::Invalid(format!("the entry has no attachment {name}"))),
        Location::File(path) => fsutil::read_bytes_capped(Path::new(path), KEY_FILE_CAP)
            .map(Zeroizing::new)
            .map_err(VaultError::from),
    }
}

fn title(entry: &Entry) -> &str {
    entry.field(TITLE).map_or("", |v| v.as_str())
}

pub(crate) fn describe(id: Uuid, path: String, entry: &Entry, settings: Settings) -> SshEntry {
    let key = key_bytes(entry, &settings).ok();
    let parsed = key.as_deref().and_then(|k| header(k));
    SshEntry {
        id,
        path,
        title: title(entry).to_string(),
        fingerprint: parsed.as_ref().map(|h| fingerprint(&h.public)),
        encrypted: match (&parsed, &key) {
            (Some(h), _) => h.encrypted,
            (None, Some(k)) => legacy_encrypted(k),
            (None, None) => false,
        },
        settings,
    }
}

struct Scratch {
    dir: PathBuf,
    files: Vec<(PathBuf, usize)>,
}

impl Scratch {
    fn new() -> Result<Scratch> {
        let base = fsutil::xdg_runtime_dir()
            .ok_or_else(|| VaultError::Invalid("there is no runtime directory".into()))?;
        let dir = base.join(format!("rot-secrets-{}", paths::id_hex(Uuid::random()?)));
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Scratch {
            dir,
            files: Vec::new(),
        })
    }

    fn put(&mut self, name: &str, data: &[u8]) -> Result<PathBuf> {
        let path = self.dir.join(name);
        fsutil::atomic_write(&path, data, 0o600)
            .map_err(|e| VaultError::Invalid(format!("{e:#}")))?;
        self.files.push((path.clone(), data.len()));
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for (path, len) in &self.files {
            let _ = fsutil::atomic_write(path, &vec![0; *len], 0o600);
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

fn checked(done: &Finished) -> Result<()> {
    if done.success() {
        Ok(())
    } else {
        Err(VaultError::Invalid(done.describe_failure("ssh-add")))
    }
}

fn run(cmd: &Cmd) -> Result<Finished> {
    cmd.capture(&CancelToken::new())
        .map_err(|e| VaultError::Invalid(format!("{e:#}")))
}

pub(crate) fn add(entry: &Entry, askpass: &Askpass) -> Result<()> {
    let settings = settings_of(entry)
        .ok_or_else(|| VaultError::Invalid("the entry has no KeeAgent settings".into()))?;
    if !settings.allow_use {
        return Err(VaultError::Invalid(
            "KeeAgent use is switched off for this entry".into(),
        ));
    }
    let key = key_bytes(entry, &settings)?;
    let encrypted = header(&key).map_or_else(|| legacy_encrypted(&key), |h| h.encrypted);
    let passphrase = entry
        .field(PASSWORD)
        .map(|v| v.as_str())
        .filter(|p| !p.is_empty());
    let mut cmd = error::tool("ssh-add")?;
    if settings.confirm {
        cmd = cmd.arg("-c");
    }
    if let Some(seconds) = settings.lifetime {
        cmd = cmd.arg("-t").arg(seconds.to_string());
    }
    let mut scratch = None;
    cmd = match passphrase.filter(|_| encrypted) {
        Some(passphrase) => {
            let mut dir = Scratch::new()?;
            let path = dir.put("key", &key)?;
            scratch = Some(dir);
            cmd.arg(path)
                .env("SSH_ASKPASS", askpass.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(askpass.marker, "1")
                .stdin_secret(Secret::new(format!("{passphrase}\n")))
        }
        None => {
            let text = Secret::from_utf8(key.to_vec())
                .ok_or_else(|| VaultError::Invalid("the key is not a text key file".into()))?;
            cmd.arg("-").stdin_secret(text)
        }
    };
    let result = checked(&run(&cmd)?);
    drop(scratch);
    result
}

pub(crate) fn remove(entry: &Entry) -> Result<()> {
    let settings = settings_of(entry)
        .ok_or_else(|| VaultError::Invalid("the entry has no KeeAgent settings".into()))?;
    let key = key_bytes(entry, &settings)?;
    let line = header(&key)
        .and_then(|h| public_line(&h.public, title(entry)))
        .ok_or_else(|| {
            VaultError::Invalid(
                "this key format cannot be removed from the agent one key at a time".into(),
            )
        })?;
    let mut scratch = Scratch::new()?;
    let path = scratch.put("key.pub", line.as_bytes())?;
    let cmd = error::tool("ssh-add")?.arg("-d").arg(path);
    checked(&run(&cmd)?)
}

pub fn loaded() -> Result<HashSet<String>> {
    let done = run(&error::tool("ssh-add")?.arg("-l"))?;
    if done.status.code() == Some(1) {
        return Ok(HashSet::new());
    }
    checked(&done)?;
    Ok(done
        .stdout_str()
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(str::to_string)
        .collect())
}
