use std::collections::HashSet;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pkcs1::DecodeRsaPrivateKey;
use pkcs8::DecodePrivateKey;
use rot_kdbx::keeagent::{self, Location, Settings};
use rot_kdbx::limits::KEY_FILE_MAX_BYTES;
use rot_kdbx::{Entry, Uuid};
use rot_sys::ipc::{self, Order};
use rot_sys::secret::{self, LockedBytes};
use signature::{Signer, Verifier};
use ssh_key::encoding::{Decode, Decoder, Encode};
use ssh_key::private::{KeypairData, RsaKeypair};
use ssh_key::public::KeyData;
use ssh_key::{HashAlg, PrivateKey, PublicKey, Signature};
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};
use crate::view::{PASSWORD, TITLE};

pub const SETTINGS_ATTACHMENT: &str = "KeeAgent.settings";
pub const MAX_MESSAGE: usize = 256 << 10;
pub const MAX_KEYS: usize = 256;
const MAX_LIFETIME: u32 = 7 * 24 * 3600;

const FAILURE: u8 = 5;
const SUCCESS: u8 = 6;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const ADD_IDENTITY: u8 = 17;
const REMOVE_IDENTITY: u8 = 18;
const REMOVE_ALL_IDENTITIES: u8 = 19;
const ADD_ID_CONSTRAINED: u8 = 25;
const CONSTRAIN_LIFETIME: u8 = 1;
const CONSTRAIN_CONFIRM: u8 = 2;
const EXTENSION: u8 = 27;
const SESSION_BIND: &str = "session-bind@openssh.com";
const USERAUTH_REQUEST: u8 = 50;
const SSHSIG: &[u8] = b"SSHSIG";
const PUBLICKEY: &str = "publickey";
const HOSTBOUND: &str = "publickey-hostbound-v00@openssh.com";
const MAX_HOST_NAMES: usize = 8;
const KNOWN_HOSTS_MAX: u64 = 4 << 20;
const LEGACY_MARK: &str = "Proc-Type: 4,ENCRYPTED";
const LEGACY: &str = "the key uses the old OpenSSL PEM encryption, which Secrets does not read. Convert it once with ssh-keygen -p -f FILE, entering the same passphrase, and attach the converted file";
const RSA_SHA2_256: u32 = 2;
const RSA_SHA2_512: u32 = 4;

#[derive(Clone, Debug)]
pub struct SshEntry {
    pub id: Uuid,
    pub path: String,
    pub title: String,
    pub settings: Settings,
    pub fingerprint: Option<String>,
    pub public: Option<Vec<u8>>,
    pub encrypted: bool,
}

pub fn default_settings(attachment: &str) -> Settings {
    Settings {
        allow_use: true,
        add_at_open: false,
        remove_at_close: true,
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

fn invalid(what: impl std::fmt::Display) -> VaultError {
    VaultError::Invalid(what.to_string())
}

fn title(entry: &Entry) -> &str {
    entry.field(TITLE).map_or("", |v| v.as_str())
}

fn key_text(entry: &Entry, settings: &Settings) -> Result<Zeroizing<Vec<u8>>> {
    match &settings.location {
        Location::Attachment(name) => entry
            .attachments
            .iter()
            .find(|a| a.name == *name)
            .map(|a| Zeroizing::new(a.binary.data.to_vec()))
            .ok_or_else(|| invalid(format!("the entry has no attachment {name}"))),
        Location::File(path) => {
            secret::read_file(Path::new(path), KEY_FILE_MAX_BYTES).map_err(VaultError::from)
        }
    }
}

enum Parsed {
    OpenSsh(Box<PrivateKey>),
    Rsa(Box<rsa::PrivateKey>),
    Sealed,
}

fn parse(text: &str, passphrase: Option<&str>) -> Result<Parsed> {
    let trimmed = text.trim_start();
    if trimmed.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----") {
        return PrivateKey::from_openssh(text)
            .map(|k| Parsed::OpenSsh(Box::new(k)))
            .map_err(|e| invalid(format!("the SSH key cannot be read: {e}")));
    }
    if text.contains(LEGACY_MARK) {
        return Err(invalid(LEGACY));
    }
    if trimmed.starts_with("-----BEGIN RSA PRIVATE KEY-----") {
        return rsa::PrivateKey::from_pkcs1_pem(text)
            .map(|k| Parsed::Rsa(Box::new(k)))
            .map_err(|e| invalid(format!("the RSA key cannot be read: {e}")));
    }
    if trimmed.starts_with("-----BEGIN PRIVATE KEY-----") {
        return rsa::PrivateKey::from_pkcs8_pem(text)
            .map(|k| Parsed::Rsa(Box::new(k)))
            .map_err(|_| {
                invalid("only RSA keys are read from PKCS#8 files; convert others with ssh-keygen")
            });
    }
    if trimmed.starts_with("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        let Some(pass) = passphrase else {
            return Ok(Parsed::Sealed);
        };
        return rsa::PrivateKey::from_pkcs8_encrypted_pem(text, pass.as_bytes())
            .map(|k| Parsed::Rsa(Box::new(k)))
            .map_err(|_| invalid("the key cannot be decrypted with the item's password"));
    }
    Err(invalid(
        "this is not an SSH private key in OpenSSH, PKCS#1 or PKCS#8 format",
    ))
}

fn private_key(parsed: Parsed, passphrase: Option<&str>, comment: &str) -> Result<PrivateKey> {
    match parsed {
        Parsed::OpenSsh(key) if key.is_encrypted() => {
            let pass = passphrase
                .ok_or_else(|| invalid("the key is encrypted and the item has no password"))?;
            key.as_ref()
                .decrypt(pass)
                .map_err(|_| invalid("the key cannot be decrypted with the item's password"))
        }
        Parsed::OpenSsh(key) => Ok(*key),
        Parsed::Rsa(key) => {
            let pair = RsaKeypair::try_from(key.as_ref()).map_err(invalid)?;
            PrivateKey::new(KeypairData::Rsa(pair), comment).map_err(invalid)
        }
        Parsed::Sealed => Err(invalid("the key is encrypted and the item has no password")),
    }
}

pub fn fingerprint_of_blob(blob: &[u8]) -> Option<String> {
    let mut reader = Decoder::from_bytes(blob).ok()?;
    let key = ssh_key::public::KeyData::decode(&mut reader).ok()?;
    Some(key.fingerprint(HashAlg::Sha256).to_string())
}

fn fingerprint_of(public: &PublicKey) -> String {
    public.fingerprint(HashAlg::Sha256).to_string()
}

fn public_of(parsed: &Parsed) -> Option<PublicKey> {
    match parsed {
        Parsed::OpenSsh(key) => Some(key.public_key().clone()),
        Parsed::Rsa(key) => {
            let pair = RsaKeypair::try_from(key.as_ref()).ok()?;
            PrivateKey::new(KeypairData::Rsa(pair), "")
                .ok()
                .map(|k| k.public_key().clone())
        }
        Parsed::Sealed => None,
    }
}

pub(crate) fn describe(id: Uuid, path: String, entry: &Entry, settings: Settings) -> SshEntry {
    let text = key_text(entry, &settings).ok();
    let parsed = text
        .as_deref()
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|t| parse(t, None).ok());
    let public = parsed.as_ref().and_then(public_of);
    SshEntry {
        id,
        path,
        title: title(entry).to_string(),
        fingerprint: public.as_ref().map(fingerprint_of),
        public: public.and_then(|p| p.key_data().encode_vec().ok()),
        encrypted: match &parsed {
            Some(Parsed::OpenSsh(k)) => k.is_encrypted(),
            Some(Parsed::Sealed) => true,
            _ => false,
        },
        settings,
    }
}

pub struct Key {
    public: Vec<u8>,
    comment: String,
    private: LockedBytes,
    confirm: bool,
    lifetime: Option<u32>,
    source: Option<Uuid>,
}

impl Key {
    fn seal(key: &PrivateKey, constraints: Constraints, source: Option<Uuid>) -> Result<Key> {
        let public = key.public_key().key_data().encode_vec().map_err(invalid)?;
        let bytes = key.to_bytes().map_err(invalid)?;
        Ok(Key {
            public,
            comment: key.comment().as_str_lossy().to_string(),
            private: LockedBytes::copy_of(&bytes)?,
            confirm: constraints.confirm,
            lifetime: constraints.lifetime,
            source,
        })
    }

    pub fn from_entry(id: Uuid, entry: &Entry) -> Result<Key> {
        Key::read_entry(id, entry).map_err(|e| {
            let name = match title(entry) {
                "" => "An SSH key item",
                t => t,
            };
            invalid(format!("{name}: {e}"))
        })
    }

    fn read_entry(id: Uuid, entry: &Entry) -> Result<Key> {
        let settings =
            settings_of(entry).ok_or_else(|| invalid("the entry has no KeeAgent settings"))?;
        if !settings.allow_use {
            return Err(invalid("KeeAgent use is switched off for this entry"));
        }
        let text = key_text(entry, &settings)?;
        let text = std::str::from_utf8(&text).map_err(|_| invalid("the key is not text"))?;
        let passphrase = entry
            .field(PASSWORD)
            .map(|v| v.as_str())
            .filter(|p| !p.is_empty());
        let parsed = parse(text, passphrase)?;
        let mut key = private_key(parsed, passphrase, title(entry))?;
        if key.comment().is_empty() {
            key.set_comment(title(entry));
        }
        Key::seal(
            &key,
            Constraints {
                confirm: settings.confirm,
                lifetime: settings.lifetime,
            },
            Some(id),
        )
    }

    pub fn public(&self) -> &[u8] {
        &self.public
    }

    pub fn comment(&self) -> &str {
        &self.comment
    }

    pub fn confirm(&self) -> bool {
        self.confirm
    }

    pub fn fingerprint(&self) -> String {
        fingerprint_of_blob(&self.public).unwrap_or_default()
    }

    fn unsealed(&self) -> Result<PrivateKey> {
        PrivateKey::from_bytes(self.private.as_bytes()).map_err(invalid)
    }

    pub fn sign(&self, data: &[u8], flags: u32) -> Result<Vec<u8>> {
        let key = self.unsealed()?;
        let signature: Signature = match key.key_data().rsa() {
            Some(pair) => {
                let hash = if flags & RSA_SHA2_512 != 0 {
                    Some(HashAlg::Sha512)
                } else if flags & RSA_SHA2_256 != 0 {
                    Some(HashAlg::Sha256)
                } else {
                    return Err(invalid("SHA-1 RSA signatures are not offered"));
                };
                (pair, hash).try_sign(data).map_err(invalid)?
            }
            None => key.key_data().try_sign(data).map_err(invalid)?,
        };
        signature.encode_vec().map_err(invalid)
    }
}

#[derive(Clone, Copy, Default)]
struct Constraints {
    confirm: bool,
    lifetime: Option<u32>,
}

struct Held {
    key: Arc<Key>,
    expires: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct Identity {
    pub public: Vec<u8>,
    pub comment: String,
}

#[derive(Clone, Default)]
pub struct Agent {
    keys: Arc<Mutex<Vec<Held>>>,
}

impl Agent {
    fn held(&self) -> MutexGuard<'_, Vec<Held>> {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        keys.retain(|h| h.expires.is_none_or(|t| t > now));
        keys
    }

    pub fn add(&self, key: Key) -> Result<()> {
        let expires = key
            .lifetime
            .map(|s| Instant::now() + Duration::from_secs(u64::from(s.min(MAX_LIFETIME))));
        let mut keys = self.held();
        keys.retain(|h| h.key.public != key.public);
        if keys.len() >= MAX_KEYS {
            return Err(invalid("the agent holds too many keys"));
        }
        keys.push(Held {
            key: Arc::new(key),
            expires,
        });
        Ok(())
    }

    pub fn remove(&self, public: &[u8]) -> bool {
        let mut keys = self.held();
        let before = keys.len();
        keys.retain(|h| h.key.public != public);
        keys.len() != before
    }

    pub fn remove_entry(&self, id: Uuid) {
        self.held().retain(|h| h.key.source != Some(id));
    }

    pub fn vault_closed(&self) {
        self.held().retain(|h| h.key.source.is_none());
    }

    pub fn clear(&self) {
        self.held().clear();
    }

    pub fn find(&self, public: &[u8]) -> Option<Arc<Key>> {
        self.held()
            .iter()
            .find(|h| h.key.public == public)
            .map(|h| h.key.clone())
    }

    pub fn identities(&self) -> Vec<Identity> {
        self.held()
            .iter()
            .map(|h| Identity {
                public: h.key.public.clone(),
                comment: h.key.comment.clone(),
            })
            .collect()
    }

    pub fn fingerprints(&self) -> HashSet<String> {
        self.held().iter().map(|h| h.key.fingerprint()).collect()
    }
}

pub enum Request {
    Identities,
    Sign {
        public: Vec<u8>,
        data: Vec<u8>,
        flags: u32,
    },
    Add(Key),
    Remove(Vec<u8>),
    RemoveAll,
    Bind(Binding),
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub host_key: Vec<u8>,
    pub session_id: Vec<u8>,
    pub forwarding: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload {
    Login {
        session_id: Vec<u8>,
        user: String,
        key: Vec<u8>,
        host_key: Option<Vec<u8>>,
    },
    Signature {
        namespace: String,
    },
    Data,
}

fn login(data: &[u8]) -> Option<Payload> {
    let mut reader = Decoder::from_bytes(data).ok()?;
    let session_id = Vec::<u8>::decode(&mut reader).ok()?;
    if u8::decode(&mut reader).ok()? != USERAUTH_REQUEST {
        return None;
    }
    let user = String::decode(&mut reader).ok()?;
    let _service = String::decode(&mut reader).ok()?;
    let method = String::decode(&mut reader).ok()?;
    if u8::decode(&mut reader).ok()? == 0 {
        return None;
    }
    let _algorithm = String::decode(&mut reader).ok()?;
    let key = Vec::<u8>::decode(&mut reader).ok()?;
    let host_key = match method.as_str() {
        PUBLICKEY => None,
        HOSTBOUND => Some(Vec::<u8>::decode(&mut reader).ok()?),
        _ => return None,
    };
    reader.is_finished().then_some(Payload::Login {
        session_id,
        user,
        key,
        host_key,
    })
}

pub fn payload(data: &[u8]) -> Payload {
    if let Some(rest) = data.strip_prefix(SSHSIG) {
        let namespace = Decoder::from_bytes(rest)
            .ok()
            .and_then(|mut d| String::decode(&mut d).ok())
            .unwrap_or_default();
        return Payload::Signature { namespace };
    }
    login(data).unwrap_or(Payload::Data)
}

impl Binding {
    pub fn fingerprint(&self) -> String {
        fingerprint_of_blob(&self.host_key).unwrap_or_default()
    }

    pub fn host_names(&self) -> Vec<String> {
        let Some(home) = std::env::var_os("HOME") else {
            return Vec::new();
        };
        let path = Path::new(&home).join(".ssh/known_hosts");
        let Ok(text) = rot_sys::fsutil::read_capped(&path, KNOWN_HOSTS_MAX) else {
            return Vec::new();
        };
        let Some(wanted) = Decoder::from_bytes(&self.host_key)
            .ok()
            .and_then(|mut d| KeyData::decode(&mut d).ok())
        else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in ssh_key::known_hosts::KnownHosts::new(&text).flatten() {
            if entry.public_key().key_data() != &wanted {
                continue;
            }
            if let ssh_key::known_hosts::HostPatterns::Patterns(list) = entry.host_patterns() {
                names.extend(list.iter().filter(|p| !p.starts_with('!')).cloned());
            }
            if names.len() >= MAX_HOST_NAMES {
                break;
            }
        }
        names.truncate(MAX_HOST_NAMES);
        names
    }
}

fn bind(reader: &mut Decoder<&[u8]>) -> Result<Binding> {
    let host_key = Vec::<u8>::decode(reader).map_err(decode_error)?;
    let session_id = Vec::<u8>::decode(reader).map_err(decode_error)?;
    let signature = Vec::<u8>::decode(reader).map_err(decode_error)?;
    let forwarding = u8::decode(reader).map_err(decode_error)? != 0;
    let key = KeyData::decode(&mut Decoder::from_bytes(&host_key).map_err(decode_error)?)
        .map_err(decode_error)?;
    let signature = Signature::decode(&mut Decoder::from_bytes(&signature).map_err(decode_error)?)
        .map_err(decode_error)?;
    key.verify(&session_id, &signature)
        .map_err(|_| invalid("the host key did not sign this session"))?;
    Ok(Binding {
        host_key,
        session_id,
        forwarding,
    })
}

fn decode_error(e: impl std::fmt::Display) -> VaultError {
    invalid(format!("malformed agent message: {e}"))
}

fn constraints(reader: &mut Decoder<&[u8]>) -> Result<Constraints> {
    let mut found = Constraints::default();
    while !reader.is_finished() {
        match u8::decode(reader).map_err(decode_error)? {
            CONSTRAIN_LIFETIME => {
                found.lifetime = Some(u32::decode(reader).map_err(decode_error)?);
            }
            CONSTRAIN_CONFIRM => found.confirm = true,
            other => return Err(invalid(format!("unsupported key constraint {other}"))),
        }
    }
    Ok(found)
}

fn added(reader: &mut Decoder<&[u8]>, constrained: bool) -> Result<Key> {
    let data = KeypairData::decode(reader).map_err(decode_error)?;
    let comment = String::decode(reader).map_err(decode_error)?;
    let limits = if constrained {
        constraints(reader)?
    } else {
        Constraints::default()
    };
    let key = PrivateKey::new(data, comment).map_err(invalid)?;
    Key::seal(&key, limits, None)
}

pub fn parse_request(message: &[u8]) -> Result<Request> {
    let (&kind, body) = message
        .split_first()
        .ok_or_else(|| invalid("empty agent message"))?;
    let mut reader = Decoder::from_bytes(body).map_err(decode_error)?;
    let request = match kind {
        REQUEST_IDENTITIES => Request::Identities,
        SIGN_REQUEST => Request::Sign {
            public: Vec::<u8>::decode(&mut reader).map_err(decode_error)?,
            data: Vec::<u8>::decode(&mut reader).map_err(decode_error)?,
            flags: u32::decode(&mut reader).map_err(decode_error)?,
        },
        ADD_IDENTITY => Request::Add(added(&mut reader, false)?),
        ADD_ID_CONSTRAINED => Request::Add(added(&mut reader, true)?),
        REMOVE_IDENTITY => Request::Remove(Vec::<u8>::decode(&mut reader).map_err(decode_error)?),
        REMOVE_ALL_IDENTITIES => Request::RemoveAll,
        EXTENSION => match String::decode(&mut reader).map_err(decode_error)?.as_str() {
            SESSION_BIND => Request::Bind(bind(&mut reader)?),
            _ => Request::Unsupported,
        },
        _ => return Ok(Request::Unsupported),
    };
    Ok(request)
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 1);
    out.push(kind);
    out.extend_from_slice(body);
    out
}

pub fn success() -> Vec<u8> {
    frame(SUCCESS, &[])
}

pub fn failure() -> Vec<u8> {
    frame(FAILURE, &[])
}

pub fn identities_answer(list: &[Identity]) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let count = u32::try_from(list.len()).map_err(invalid)?;
    count.encode(&mut body).map_err(invalid)?;
    for id in list {
        id.public.as_slice().encode(&mut body).map_err(invalid)?;
        id.comment.as_str().encode(&mut body).map_err(invalid)?;
    }
    Ok(frame(IDENTITIES_ANSWER, &body))
}

pub fn sign_response(signature: &[u8]) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    signature.encode(&mut body).map_err(invalid)?;
    Ok(frame(SIGN_RESPONSE, &body))
}

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect() -> Result<Client> {
        let path = std::env::var_os("SSH_AUTH_SOCK")
            .ok_or_else(|| invalid("no SSH agent is running (SSH_AUTH_SOCK is not set)"))?;
        let stream = UnixStream::connect(&path)
            .map_err(|e| invalid(format!("cannot reach the SSH agent: {e}")))?;
        Ok(Client { stream })
    }

    fn call(&mut self, request: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        ipc::write_frame(&mut self.stream, request, Order::Big)?;
        ipc::read_frame(&mut self.stream, MAX_MESSAGE, Order::Big)?
            .ok_or_else(|| invalid("the SSH agent hung up"))
    }

    fn expect_success(&mut self, request: &[u8]) -> Result<()> {
        match self.call(request)?.first() {
            Some(&SUCCESS) => Ok(()),
            _ => Err(invalid("the SSH agent refused the request")),
        }
    }

    pub fn add(&mut self, key: &Key) -> Result<()> {
        let private = key.unsealed()?;
        let mut body = Zeroizing::new(Vec::new());
        private.key_data().encode(&mut *body).map_err(invalid)?;
        key.comment.as_str().encode(&mut *body).map_err(invalid)?;
        let constrained = key.confirm || key.lifetime.is_some();
        if let Some(seconds) = key.lifetime {
            body.push(CONSTRAIN_LIFETIME);
            seconds.encode(&mut *body).map_err(invalid)?;
        }
        if key.confirm {
            body.push(CONSTRAIN_CONFIRM);
        }
        let kind = if constrained {
            ADD_ID_CONSTRAINED
        } else {
            ADD_IDENTITY
        };
        let request = Zeroizing::new(frame(kind, &body));
        self.expect_success(&request)
    }

    pub fn remove(&mut self, public: &[u8]) -> Result<()> {
        let mut body = Vec::new();
        public.encode(&mut body).map_err(invalid)?;
        self.expect_success(&frame(REMOVE_IDENTITY, &body))
    }

    pub fn fingerprints(&mut self) -> Result<HashSet<String>> {
        let answer = self.call(&frame(REQUEST_IDENTITIES, &[]))?;
        let (&kind, body) = answer
            .split_first()
            .ok_or_else(|| invalid("empty agent answer"))?;
        if kind != IDENTITIES_ANSWER {
            return Err(invalid("the SSH agent did not list its keys"));
        }
        let mut reader = Decoder::from_bytes(body).map_err(decode_error)?;
        let count = u32::decode(&mut reader).map_err(decode_error)?;
        let mut found = HashSet::new();
        for _ in 0..count.min(u32::try_from(MAX_KEYS).unwrap_or(u32::MAX)) {
            let public = Vec::<u8>::decode(&mut reader).map_err(decode_error)?;
            String::decode(&mut reader).map_err(decode_error)?;
            if let Some(f) = fingerprint_of_blob(&public) {
                found.insert(f);
            }
        }
        Ok(found)
    }
}
