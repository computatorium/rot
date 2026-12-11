use data_encoding::{BASE64, BASE64URL_NOPAD};
use rot_kdbx::{Entry, Value};
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

pub const USERNAME: &str = "KPEX_PASSKEY_USERNAME";
pub const CREDENTIAL_ID: &str = "KPEX_PASSKEY_CREDENTIAL_ID";
pub const PRIVATE_KEY: &str = "KPEX_PASSKEY_PRIVATE_KEY_PEM";
pub const RELYING_PARTY: &str = "KPEX_PASSKEY_RELYING_PARTY";
pub const USER_HANDLE: &str = "KPEX_PASSKEY_USER_HANDLE";
pub const FLAG_BE: &str = "KPEX_PASSKEY_FLAG_BE";
pub const FLAG_BS: &str = "KPEX_PASSKEY_FLAG_BS";
pub const TAG: &str = "Passkey";
pub const ATTRIBUTES: [&str; 7] = [
    USERNAME,
    CREDENTIAL_ID,
    PRIVATE_KEY,
    RELYING_PARTY,
    USER_HANDLE,
    FLAG_BE,
    FLAG_BS,
];

const PEM_LINE: usize = 64;
const MAX_ID_BYTES: usize = 1024;

#[derive(Clone, Debug)]
pub struct Passkey {
    pub relying_party: String,
    pub username: String,
    pub credential_id: String,
    pub user_handle: String,
    pub private_key: Secret,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyView {
    pub relying_party: String,
    pub username: String,
    pub credential_id: String,
}

fn text<'a>(entry: &'a Entry, name: &str) -> &'a str {
    entry.field(name).map_or("", |v| v.as_str())
}

pub fn view(entry: &Entry) -> Option<PasskeyView> {
    let relying_party = text(entry, RELYING_PARTY);
    let credential_id = text(entry, CREDENTIAL_ID);
    if relying_party.is_empty() || credential_id.is_empty() || text(entry, PRIVATE_KEY).is_empty() {
        return None;
    }
    Some(PasskeyView {
        relying_party: relying_party.to_string(),
        username: text(entry, USERNAME).to_string(),
        credential_id: credential_id.to_string(),
    })
}

const PEM_BEGIN: &str = "-----BEGIN PRIVATE KEY-----\n";
const PEM_END: &str = "-----END PRIVATE KEY-----\n";

pub fn pem_of_der(der: &[u8]) -> Secret {
    let body = Zeroizing::new(BASE64.encode(der));
    let lines = body.len().div_ceil(PEM_LINE);
    let mut pem = String::with_capacity(PEM_BEGIN.len() + body.len() + lines + PEM_END.len());
    pem.push_str(PEM_BEGIN);
    for line in body.as_bytes().chunks(PEM_LINE) {
        for &b in line {
            pem.push(char::from(b));
        }
        pem.push('\n');
    }
    pem.push_str(PEM_END);
    Secret::new(pem)
}

pub fn normalise_id(id: &str) -> Option<String> {
    let id = id.trim().trim_end_matches('=');
    let id = id.replace('+', "-").replace('/', "_");
    let bytes = BASE64URL_NOPAD.decode(id.as_bytes()).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_ID_BYTES).then_some(id)
}

impl Passkey {
    pub fn fields(&self) -> Vec<(String, Value)> {
        vec![
            (USERNAME.to_string(), Value::Plain(self.username.clone())),
            (
                CREDENTIAL_ID.to_string(),
                Value::Protected(Secret::new(self.credential_id.clone())),
            ),
            (
                PRIVATE_KEY.to_string(),
                Value::Protected(self.private_key.clone()),
            ),
            (
                RELYING_PARTY.to_string(),
                Value::Plain(self.relying_party.clone()),
            ),
            (
                USER_HANDLE.to_string(),
                Value::Protected(Secret::new(self.user_handle.clone())),
            ),
            (FLAG_BE.to_string(), Value::Plain("1".to_string())),
            (FLAG_BS.to_string(), Value::Plain("1".to_string())),
        ]
    }

    pub fn url(&self) -> String {
        format!("https://{}", self.relying_party)
    }
}
