use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rot_kdbx::limits::KEY_FILE_MAX_BYTES;
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Finished};
use rot_sys::secret::{self, Secret};
use zeroize::Zeroizing;

pub const ASKPASS_ENV: &str = "ROT_SECRETS_ASKPASS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshKey {
    pub name: String,
    pub private: PathBuf,
    pub public: PathBuf,
    pub kind: String,
    pub bits: String,
    pub fingerprint: String,
    pub comment: String,
    pub has_private: bool,
    pub encrypted: bool,
    pub in_agent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshState {
    pub keys: Vec<SshKey>,
    pub agent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpgKey {
    pub fingerprint: String,
    pub key_id: String,
    pub uid: String,
    pub uids: Vec<String>,
    pub algorithm: String,
    pub created: i64,
    pub expires: Option<i64>,
    pub trust: &'static str,
    pub secret: bool,
}

pub struct SshParams {
    pub name: String,
    pub comment: String,
    pub kind: String,
    pub bits: u32,
    pub passphrase: Secret,
    pub agent_seconds: Option<u32>,
}

pub struct GpgParams {
    pub name: String,
    pub email: String,
    pub comment: String,
    pub algorithm: String,
    pub expires: String,
    pub passphrase: Secret,
}

fn run(cmd: &Cmd, what: &str) -> Result<Finished, String> {
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("{e:#}"))?;
    if f.success() {
        Ok(f)
    } else {
        Err(f.describe_failure(what))
    }
}

fn tool(name: &str) -> Result<Cmd, String> {
    Cmd::tool(name).map_err(|e| format!("{e:#}"))
}

pub fn ssh_dir() -> Result<PathBuf, String> {
    rot_sys::fsutil::home()
        .map(|h| h.join(".ssh"))
        .map_err(|e| format!("{e:#}"))
}

fn parse_fingerprint_line(line: &str) -> Option<(String, String, String, String)> {
    let mut parts = line.split_whitespace();
    let bits = parts.next()?.to_string();
    let fingerprint = parts.next()?.to_string();
    let rest: Vec<&str> = parts.collect();
    let joined = rest.join(" ");
    let (comment, kind) = match joined.rsplit_once(" (") {
        Some((c, k)) => (c.to_string(), k.trim_end_matches(')').to_string()),
        None => match joined.strip_prefix('(') {
            Some(k) => (String::new(), k.trim_end_matches(')').to_string()),
            None => (joined, String::new()),
        },
    };
    Some((bits, fingerprint, comment, kind))
}

fn agent_fingerprints() -> (bool, BTreeSet<String>) {
    let Ok(cmd) = Cmd::tool("ssh-add") else {
        return (false, BTreeSet::new());
    };
    let Ok(f) = cmd.arg("-l").capture(&CancelToken::new()) else {
        return (false, BTreeSet::new());
    };
    match f.status.code() {
        Some(0) => (
            true,
            f.stdout_str()
                .lines()
                .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
                .collect(),
        ),
        Some(1) => (true, BTreeSet::new()),
        _ => (false, BTreeSet::new()),
    }
}

fn is_encrypted(private: &Path) -> bool {
    let Ok(cmd) = Cmd::tool("ssh-keygen") else {
        return false;
    };
    cmd.args(["-y", "-P", ""])
        .arg("-f")
        .arg(private)
        .capture(&CancelToken::new())
        .map(|f| !f.success())
        .unwrap_or(false)
}

pub fn list_ssh() -> Result<SshState, String> {
    let dir = ssh_dir()?;
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SshState::default()),
        Err(e) => return Err(format!("Cannot read {}: {e}", dir.display())),
    };
    let (agent, loaded) = agent_fingerprints();
    let keygen = tool("ssh-keygen")?;
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        let public = entry.path();
        if public.extension().and_then(|e| e.to_str()) != Some("pub") {
            continue;
        }
        let private = public.with_extension("");
        let name = private
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(f) = keygen
            .clone()
            .arg("-lf")
            .arg(&public)
            .capture(&CancelToken::new())
        else {
            continue;
        };
        if !f.success() {
            continue;
        }
        let out = f.stdout_str();
        let Some((bits, fingerprint, comment, kind)) =
            out.lines().next().and_then(parse_fingerprint_line)
        else {
            continue;
        };
        let has_private = private.is_file();
        keys.push(SshKey {
            in_agent: loaded.contains(&fingerprint),
            encrypted: has_private && is_encrypted(&private),
            name,
            private,
            public,
            kind,
            bits,
            fingerprint,
            comment,
            has_private,
        });
    }
    keys.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(SshState { keys, agent })
}

fn askpass(cmd: Cmd, passphrase: &Secret, lines: usize) -> Result<Cmd, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find rot-secrets: {e}"))?;
    let mut input = Zeroizing::new(String::new());
    for _ in 0..lines {
        input.push_str(passphrase.expose());
        input.push('\n');
    }
    Ok(cmd
        .env("SSH_ASKPASS", exe)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(ASKPASS_ENV, "1")
        .stdin_secret(Secret::new(input.to_string())))
}

pub fn generate_ssh(p: SshParams) -> Result<PathBuf, String> {
    if p.name.is_empty() || p.name.contains('/') || p.name.starts_with('.') {
        return Err("Enter a plain file name for the key.".into());
    }
    let private = ssh_dir()?.join(&p.name);
    let mut public = private.clone().into_os_string();
    public.push(".pub");
    if private.exists() || Path::new(&public).exists() {
        return Err(format!("{} already exists.", private.display()));
    }
    let mut cmd = tool("ssh-keygen")?.args(["-q", "-t", p.kind.as_str()]);
    if p.kind == "rsa" || p.kind == "ecdsa" {
        cmd = cmd.arg("-b").arg(p.bits.to_string());
    }
    if !p.comment.is_empty() {
        cmd = cmd.arg("-C").arg(&p.comment);
    }
    cmd = cmd.arg("-f").arg(&private);
    if p.passphrase.is_empty() {
        cmd = cmd.arg("-N").arg("");
    } else {
        cmd = askpass(cmd, &p.passphrase, 2)?;
    }
    run(&cmd, "ssh-keygen")?;
    if let Some(secs) = p.agent_seconds {
        agent_add(&private, &p.passphrase, secs)?;
    }
    Ok(private)
}

fn ssh_import_name(file: &Path) -> Result<String, String> {
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.starts_with('.'))
        .ok_or_else(|| "The file has no usable name.".to_string())?;
    Ok(name.to_string())
}

pub fn import_ssh(file: &Path) -> Result<String, String> {
    let name = ssh_import_name(file)?;
    let bytes = secret::read_file(file, KEY_FILE_MAX_BYTES).map_err(|e| format!("{e:#}"))?;
    let text = std::str::from_utf8(&bytes).unwrap_or_default();
    let private = text.contains("PRIVATE KEY-----");
    let public = !private
        && ["ssh-", "ecdsa-", "sk-"]
            .iter()
            .any(|p| text.trim_start().starts_with(p));
    if !private && !public {
        return Err(format!("{name} is not an SSH key."));
    }
    let dir = ssh_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let target = dir.join(&name);
    if target.exists() {
        return Err(format!("{} already exists.", target.display()));
    }
    let mode = if private { 0o600 } else { 0o644 };
    rot_sys::fsutil::atomic_write(&target, &bytes, mode).map_err(|e| format!("{e:#}"))?;
    if private {
        let mut companion = file.as_os_str().to_owned();
        companion.push(".pub");
        let companion = PathBuf::from(companion);
        let mut copy = target.as_os_str().to_owned();
        copy.push(".pub");
        let copy = PathBuf::from(copy);
        if companion.is_file()
            && !copy.exists()
            && let Ok(b) = secret::read_file(&companion, KEY_FILE_MAX_BYTES)
        {
            rot_sys::fsutil::atomic_write(&copy, &b, 0o644).map_err(|e| format!("{e:#}"))?;
        }
    }
    Ok(name)
}

pub fn agent_add(private: &Path, passphrase: &Secret, seconds: u32) -> Result<(), String> {
    let mut cmd = tool("ssh-add")?;
    if seconds > 0 {
        cmd = cmd.arg("-t").arg(seconds.to_string());
    }
    cmd = askpass(cmd.arg(private), passphrase, 1)?;
    run(&cmd, "ssh-add").map(|_| ())
}

pub fn agent_remove(private: &Path) -> Result<(), String> {
    run(&tool("ssh-add")?.arg("-d").arg(private), "ssh-add").map(|_| ())
}

pub fn delete_ssh(key: &SshKey) -> Result<(), String> {
    if key.in_agent {
        agent_remove(&key.private)?;
    }
    for p in [&key.private, &key.public] {
        match std::fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Cannot delete {}: {e}", p.display())),
        }
    }
    Ok(())
}

pub fn read_public(key: &SshKey) -> Result<String, String> {
    rot_sys::fsutil::read_capped(&key.public, 64 << 10)
        .map(|t| t.trim().to_string())
        .map_err(|e| format!("{e:#}"))
}

fn gpg() -> Result<Cmd, String> {
    Ok(tool("gpg")?.env("LC_ALL", "C").arg("--batch"))
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("\\x") {
        out.push_str(rest.get(..i).unwrap_or_default());
        let hex = rest.get(i + 2..i + 4).unwrap_or_default();
        match u8::from_str_radix(hex, 16) {
            Ok(b) => {
                out.push(char::from(b));
                rest = rest.get(i + 4..).unwrap_or_default();
            }
            Err(_) => {
                out.push_str("\\x");
                rest = rest.get(i + 2..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out
}

fn algorithm_name(id: &str, bits: &str, curve: &str) -> String {
    match id {
        "1" | "2" | "3" => format!("RSA {bits}"),
        "16" | "20" => format!("ElGamal {bits}"),
        "17" => format!("DSA {bits}"),
        "18" => format!("ECDH {curve}"),
        "19" => format!("ECDSA {curve}"),
        "22" => format!("EdDSA {curve}"),
        other => format!("algorithm {other}"),
    }
}

fn trust_name(c: &str) -> &'static str {
    match c {
        "u" => "Ultimate",
        "f" => "Full",
        "m" => "Marginal",
        "n" => "Never",
        "e" => "Expired",
        "r" => "Revoked",
        "d" => "Disabled",
        _ => "Unknown",
    }
}

fn field<'a>(f: &[&'a str], i: usize) -> &'a str {
    f.get(i).copied().unwrap_or_default()
}

fn parse_gpg(listing: &str, secret: &BTreeSet<String>) -> Vec<GpgKey> {
    let mut out: Vec<GpgKey> = Vec::new();
    let mut open = false;
    for line in listing.lines() {
        let f: Vec<&str> = line.split(':').collect();
        match field(&f, 0) {
            "pub" => {
                out.push(GpgKey {
                    fingerprint: String::new(),
                    key_id: field(&f, 4).to_string(),
                    uid: String::new(),
                    uids: Vec::new(),
                    algorithm: algorithm_name(field(&f, 3), field(&f, 2), field(&f, 16)),
                    created: field(&f, 5).parse().unwrap_or(0),
                    expires: field(&f, 6).parse().ok(),
                    trust: trust_name(field(&f, 1)),
                    secret: false,
                });
                open = true;
            }
            "fpr" if open => {
                if let Some(k) = out.last_mut() {
                    k.fingerprint = field(&f, 9).to_string();
                    k.secret = secret.contains(&k.fingerprint);
                }
                open = false;
            }
            "uid" => {
                if let Some(k) = out.last_mut() {
                    let uid = unescape(field(&f, 9));
                    if k.uid.is_empty() {
                        k.uid.clone_from(&uid);
                    }
                    k.uids.push(uid);
                }
            }
            _ => {}
        }
    }
    out
}

pub fn list_gpg() -> Result<Vec<GpgKey>, String> {
    let secret_out = run(
        &gpg()?.args(["--with-colons", "--with-fingerprint", "--list-secret-keys"]),
        "gpg",
    )?;
    let mut secret = BTreeSet::new();
    let mut open = false;
    for line in secret_out.stdout_str().lines() {
        let f: Vec<&str> = line.split(':').collect();
        match field(&f, 0) {
            "sec" => open = true,
            "fpr" if open => {
                secret.insert(field(&f, 9).to_string());
                open = false;
            }
            _ => {}
        }
    }
    let out = run(
        &gpg()?.args(["--with-colons", "--with-fingerprint", "--list-keys"]),
        "gpg",
    )?;
    Ok(parse_gpg(&out.stdout_str(), &secret))
}

fn expiry(e: &str) -> String {
    let e = e.trim();
    if e.is_empty() || e == "never" {
        "0".into()
    } else {
        e.to_string()
    }
}

pub fn generate_gpg(p: GpgParams) -> Result<String, String> {
    if p.name.trim().len() < 5 {
        return Err("The name must be at least five characters.".into());
    }
    let mut uid = p.name.trim().to_string();
    if !p.comment.trim().is_empty() {
        uid.push_str(&format!(" ({})", p.comment.trim()));
    }
    if !p.email.trim().is_empty() {
        uid.push_str(&format!(" <{}>", p.email.trim()));
    }
    let (primary, sub) = match p.algorithm.as_str() {
        "ed25519" => ("ed25519", "cv25519"),
        "rsa4096" => ("rsa4096", "rsa4096"),
        "rsa3072" => ("rsa3072", "rsa3072"),
        _ => ("default", "default"),
    };
    let mut input = Zeroizing::new(String::new());
    input.push_str(p.passphrase.expose());
    input.push('\n');
    let base = || -> Result<Cmd, String> {
        Ok(gpg()?
            .args(["--pinentry-mode", "loopback", "--passphrase-fd", "0"])
            .args(["--status-fd", "1"])
            .stdin_secret(Secret::new(input.to_string())))
    };
    let expires = expiry(&p.expires);
    let made = run(
        &base()?
            .arg("--quick-generate-key")
            .arg(&uid)
            .arg(primary)
            .arg(if primary == "default" {
                "default"
            } else {
                "cert,sign"
            })
            .arg(&expires),
        "gpg",
    )?;
    let fingerprint = made
        .stdout_str()
        .lines()
        .find_map(|l| {
            l.strip_prefix("[GNUPG:] KEY_CREATED ")
                .and_then(|r| r.split_whitespace().nth(1))
                .map(str::to_string)
        })
        .ok_or_else(|| "gpg did not report the new key.".to_string())?;
    if primary != "default" {
        run(
            &base()?
                .arg("--quick-add-key")
                .arg(&fingerprint)
                .arg(sub)
                .arg("encr")
                .arg(&expires),
            "gpg",
        )?;
    }
    Ok(fingerprint)
}

pub fn import_gpg(file: &Path) -> Result<String, String> {
    let f = run(&gpg()?.arg("--import").arg(file), "gpg")?;
    let text = f.stderr_str();
    let summary: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.contains("imported")
                || l.contains("unchanged")
                || l.contains("secret keys")
                || l.contains("processed")
        })
        .collect();
    Ok(summary.join("; ").replace("gpg: ", ""))
}

pub fn export_gpg(fingerprint: &str) -> Result<Vec<u8>, String> {
    run(
        &gpg()?.args(["--armor", "--export"]).arg(fingerprint),
        "gpg",
    )
    .map(|mut f| std::mem::take(&mut *f.stdout))
}

pub fn delete_gpg(key: &GpgKey) -> Result<(), String> {
    let flag = if key.secret {
        "--delete-secret-and-public-key"
    } else {
        "--delete-keys"
    };
    run(&gpg()?.arg("--yes").arg(flag).arg(&key.fingerprint), "gpg").map(|_| ())
}
