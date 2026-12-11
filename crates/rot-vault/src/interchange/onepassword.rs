use std::path::Path;

use data_encoding::BASE64URL_NOPAD;
use rot_core::locale::CivilDate;
use rot_kdbx::{Value, keeagent};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use zeroize::Zeroizing;

use super::{ARCHIVE_OUTPUT, Record, run, tool_error};
use crate::agent::{SETTINGS_ATTACHMENT, default_settings};
use crate::edit::EntryDraft;
use crate::error::{Result, VaultError};
use crate::kinds::Kind;
use crate::passkey::{self, Passkey};
use crate::view::extra_url_name;

const DATA: &str = "export.data";
const FILES: &str = "files/";
const TRASHED: &str = "trashed";
const ARCHIVED: &str = "archived";
const ARCHIVE_FOLDER: &str = "Archive";
const MAX_ITEMS: usize = 200_000;
const MAX_FIELDS: usize = 2_000;
const MAX_HISTORY: usize = 200;
const MAX_FILES: usize = 100_000;
const MAX_ATTACHMENTS: usize = 256;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Data {
    accounts: Vec<Account>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Account {
    vaults: Vec<Vault>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Vault {
    attrs: VaultAttrs,
    items: Vec<Item>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct VaultAttrs {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Item {
    fav_index: i64,
    created_at: i64,
    updated_at: i64,
    state: String,
    category_uuid: String,
    details: Details,
    overview: Overview,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Details {
    login_fields: Vec<LoginField>,
    notes_plain: Option<String>,
    password: Option<String>,
    sections: Vec<Section>,
    password_history: Vec<OldPassword>,
    document_attributes: Option<Document>,
    passkey: Option<Map<String, Json>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OldPassword {
    value: String,
    time: i64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LoginField {
    value: Json,
    name: String,
    designation: String,
    #[serde(rename = "fieldType")]
    field_type: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Document {
    file_name: String,
    document_id: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Section {
    title: String,
    fields: Vec<SectionField>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SectionField {
    title: String,
    id: String,
    value: Map<String, Json>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Overview {
    title: String,
    url: String,
    urls: Vec<Link>,
    tags: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Link {
    url: String,
}

fn kind_of(category: &str) -> Kind {
    match category {
        "002" => Kind::Card,
        "003" | "006" => Kind::Note,
        "004" => Kind::Identity,
        "109" => Kind::WiFi,
        "114" => Kind::SshKey,
        "001" | "005" => Kind::Login,
        _ => Kind::Note,
    }
}

fn kind_field(kind: Kind, id: &str) -> Option<&'static str> {
    let id = id.to_ascii_lowercase();
    let name = match (kind, id.as_str()) {
        (Kind::Card, "cardholder") => "Cardholder",
        (Kind::Card, "ccnum") => "Number",
        (Kind::Card, "expiry") => "Expiry",
        (Kind::Card, "cvv") => "Verification code",
        (Kind::Card, "pin") => "PIN",
        (Kind::Identity, "firstname") => "First name",
        (Kind::Identity, "lastname") => "Last name",
        (Kind::Identity, "birthdate") => "Date of birth",
        (Kind::Identity, "email") => "Email",
        (Kind::Identity, "defphone" | "cellphone" | "homephone") => "Phone",
        (Kind::WiFi, "network_name") => "SSID",
        (Kind::WiFi, "wireless_security") => "Security",
        _ => return None,
    };
    Some(name)
}

fn scalar(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Number(n) => n.to_string(),
        Json::Bool(b) => b.to_string(),
        Json::Object(map) => map
            .iter()
            .filter_map(|(k, v)| {
                let text = scalar(v);
                (!text.is_empty()).then(|| format!("{k}: {text}"))
            })
            .collect::<Vec<_>>()
            .join(", "),
        Json::Array(_) | Json::Null => String::new(),
    }
}

fn date(secs: i64) -> String {
    let d = CivilDate::of_unix(secs, 0);
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

fn typed(kind: &str, value: &Json) -> (String, bool) {
    match (kind, value) {
        ("concealed" | "creditCardNumber", v) => (scalar(v), true),
        ("date", Json::Number(n)) => (n.as_i64().map(date).unwrap_or_default(), false),
        ("monthYear", Json::Number(n)) => {
            let n = n.as_i64().unwrap_or(0);
            (format!("{:04}-{:02}", n / 100, n % 100), false)
        }
        ("email", Json::Object(map)) => (
            map.get("email_address").map(scalar).unwrap_or_default(),
            false,
        ),
        (_, v) => (scalar(v), false),
    }
}

fn get<'a>(map: &'a Map<String, Json>, key: &str) -> &'a str {
    map.get(key).and_then(Json::as_str).unwrap_or_default()
}

fn clean_tag(tag: &str) -> String {
    tag.replace([',', ';'], " ").trim().to_string()
}

struct Archive<'a> {
    path: &'a Path,
    cancel: &'a CancelToken,
    names: Vec<String>,
}

impl Archive<'_> {
    fn attachment(&self, id: &str, name: &str) -> Option<(String, Zeroizing<Vec<u8>>)> {
        if id.is_empty() {
            return None;
        }
        let stored = self.names.iter().find(|n| {
            n.strip_prefix(FILES)
                .is_some_and(|rest| rest.starts_with(id))
        })?;
        let cmd = Cmd::tool("bsdtar")
            .ok()?
            .arg("-xOf")
            .arg(self.path)
            .arg("--")
            .arg(stored)
            .max_output(ARCHIVE_OUTPUT);
        let data = run(&cmd, self.cancel, "bsdtar").ok()?;
        let name = if name.is_empty() {
            stored.rsplit('/').next().unwrap_or(stored).to_string()
        } else {
            name.to_string()
        };
        Some((name, data))
    }
}

struct Builder<'a> {
    draft: EntryDraft,
    attachments: Vec<(String, Zeroizing<Vec<u8>>)>,
    notes: Vec<String>,
    archive: &'a Archive<'a>,
}

impl Builder<'_> {
    fn custom(&mut self, name: String, text: String, protected: bool) {
        let value = if protected {
            Value::Protected(Secret::new(text))
        } else {
            Value::Plain(text)
        };
        match self
            .draft
            .custom
            .iter_mut()
            .find(|(k, v)| *k == name && v.as_str().is_empty())
        {
            Some(slot) => slot.1 = value,
            None => self.draft.custom.push((name, value)),
        }
    }

    fn attach(&mut self, found: Option<(String, Zeroizing<Vec<u8>>)>) {
        if self.attachments.len() < MAX_ATTACHMENTS
            && let Some(found) = found
        {
            self.attachments.push(found);
        }
    }

    fn address(&mut self, map: &Map<String, Json>) {
        let kind = self.draft.kind;
        if kind != Kind::Identity {
            self.custom(
                "Address".to_string(),
                scalar(&Json::Object(map.clone())),
                false,
            );
            return;
        }
        for (key, name) in [
            ("street", "Address"),
            ("city", "City"),
            ("state", "Region"),
            ("zip", "Postcode"),
            ("country", "Country"),
        ] {
            let text = get(map, key);
            if !text.is_empty() {
                self.custom(name.to_string(), text.to_string(), false);
            }
        }
    }

    fn ssh_key(&mut self, map: &Map<String, Json>, title: &str) {
        let private = get(map, "privateKey");
        if private.is_empty() {
            return;
        }
        let public = map
            .get("metadata")
            .and_then(Json::as_object)
            .map(|m| get(m, "publicKey"))
            .unwrap_or_default();
        if !public.is_empty() {
            self.custom("Public key".to_string(), public.to_string(), false);
        }
        let file: String = title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let file = if file.is_empty() {
            "id_key".to_string()
        } else {
            file
        };
        let mut key = private.to_string();
        if !key.ends_with('\n') {
            key.push('\n');
        }
        self.attachments
            .push((file.clone(), Zeroizing::new(key.into_bytes())));
        self.attachments.push((
            SETTINGS_ATTACHMENT.to_string(),
            keeagent::write(&default_settings(&file)),
        ));
    }

    fn field(&mut self, section: &str, field: &SectionField, title: &str) {
        let Some((kind, value)) = field.value.iter().next() else {
            return;
        };
        match (kind.as_str(), value) {
            ("file", Json::Object(map)) => {
                let id = [get(map, "attachmentId"), get(map, "documentId")]
                    .into_iter()
                    .find(|i| !i.is_empty())
                    .unwrap_or_default();
                let found = self.archive.attachment(id, get(map, "fileName"));
                self.attach(found);
                return;
            }
            ("address", Json::Object(map)) => return self.address(map),
            ("sshKey", Json::Object(map)) => return self.ssh_key(map, title),
            _ => {}
        }
        let (text, protected) = typed(kind, value);
        if text.is_empty() {
            return;
        }
        if kind == "totp" {
            if self.draft.otp.is_none() {
                self.draft.otp = Some(Secret::new(text));
            } else {
                self.custom(label(section, &field.title), text, true);
            }
            return;
        }
        let kind_name = kind_field(self.draft.kind, &field.id);
        match (kind_name, field.id.as_str()) {
            (Some(name), _) => {
                let protected =
                    protected || self.draft.kind.field(name).is_some_and(|f| f.protected);
                self.custom(name.to_string(), text, protected);
            }
            (None, "wireless_password" | "password") if self.draft.password.is_empty() => {
                self.draft.password = Secret::new(text);
            }
            (None, "username") if self.draft.username.is_empty() => self.draft.username = text,
            _ => self.custom(label(section, &field.title), text, protected),
        }
    }

    fn passkey(&mut self, map: &Map<String, Json>) {
        let relying_party = get(map, "rpId");
        let credential = passkey::normalise_id(get(map, "credentialId"));
        let private = get(map, "privateKey");
        let (Some(credential_id), false, false) =
            (credential, relying_party.is_empty(), private.is_empty())
        else {
            if !relying_party.is_empty() {
                self.notes.push(format!(
                    "1Password did not export the private key of the passkey for {relying_party}"
                ));
            }
            return;
        };
        let pem = if private.contains("-----BEGIN") {
            Secret::new(private.to_string())
        } else {
            match BASE64URL_NOPAD.decode(private.trim_end_matches('=').as_bytes()) {
                Ok(der) => passkey::pem_of_der(&Zeroizing::new(der)),
                Err(_) => {
                    self.notes
                        .push("the passkey's private key is not in a known format".into());
                    return;
                }
            }
        };
        let key = Passkey {
            relying_party: relying_party.to_string(),
            username: if get(map, "userName").is_empty() {
                self.draft.username.clone()
            } else {
                get(map, "userName").to_string()
            },
            credential_id,
            user_handle: get(map, "userHandle").to_string(),
            private_key: pem,
        };
        if self.draft.url.is_empty() {
            self.draft.url = key.url();
        }
        if !self.draft.tags.iter().any(|t| t == passkey::TAG) {
            self.draft.tags.push(passkey::TAG.to_string());
        }
        self.draft.custom.extend(key.fields());
    }
}

fn label(section: &str, title: &str) -> String {
    match (section.is_empty(), title.is_empty()) {
        (_, true) => section.to_string(),
        (true, false) => title.to_string(),
        (false, false) => format!("{section}: {title}"),
    }
}

fn record(item: Item, mut folder: Vec<String>, archive: &Archive) -> (Record, Vec<String>) {
    let details = item.details;
    let kind = kind_of(&item.category_uuid);
    let title = item.overview.title.clone();
    let mut draft = kind.template();
    draft.title = item.overview.title;
    draft.notes = details.notes_plain.unwrap_or_default();
    draft.favourite = item.fav_index > 0;
    draft.tags = item
        .overview
        .tags
        .iter()
        .map(|t| clean_tag(t))
        .filter(|t| !t.is_empty())
        .collect();
    for field in &details.login_fields {
        let text = scalar(&field.value);
        if text.is_empty() {
            continue;
        }
        match field.designation.as_str() {
            "username" if draft.username.is_empty() => draft.username = text,
            "password" if draft.password.is_empty() => draft.password = Secret::new(text),
            _ => {
                let name = if field.name.is_empty() {
                    "Login field".to_string()
                } else {
                    field.name.clone()
                };
                let value = if field.field_type == "P" {
                    Value::Protected(Secret::new(text))
                } else {
                    Value::Plain(text)
                };
                draft.custom.push((name, value));
            }
        }
    }
    if draft.password.is_empty() {
        draft.password = Secret::new(details.password.unwrap_or_default());
    }
    let mut urls: Vec<String> = Vec::new();
    urls.push(item.overview.url);
    urls.extend(item.overview.urls.into_iter().map(|l| l.url));
    urls.retain(|u| !u.trim().is_empty());
    urls.dedup();
    let mut urls = urls.into_iter();
    draft.url = urls.next().unwrap_or_default();
    for (n, extra) in urls.enumerate() {
        draft.custom.push((extra_url_name(n), Value::Plain(extra)));
    }
    let mut builder = Builder {
        draft,
        attachments: Vec::new(),
        notes: Vec::new(),
        archive,
    };
    if let Some(doc) = details.document_attributes {
        let found = archive.attachment(&doc.document_id, &doc.file_name);
        builder.attach(found);
    }
    let mut budget = MAX_FIELDS;
    for section in &details.sections {
        for field in &section.fields {
            if budget == 0 {
                builder.notes.push("some fields were left out".into());
                break;
            }
            budget -= 1;
            builder.field(&section.title, field, &title);
        }
    }
    if let Some(map) = &details.passkey {
        builder.passkey(map);
    }
    builder.draft.custom.retain(|(_, v)| !v.as_str().is_empty());
    let mut draft = builder.draft;
    kind.protect(&mut draft);
    if item.state == ARCHIVED {
        folder.push(ARCHIVE_FOLDER.to_string());
    }
    let mut record = Record::new(folder, draft);
    record.attachments = builder.attachments;
    record.created = (item.created_at > 0).then_some(item.created_at);
    record.modified = (item.updated_at > 0).then_some(item.updated_at);
    record.password_history = details
        .password_history
        .into_iter()
        .filter(|p| !p.value.is_empty())
        .take(MAX_HISTORY)
        .map(|p| (p.time, Secret::new(p.value)))
        .collect();
    let notes = builder
        .notes
        .into_iter()
        .map(|n| format!("{title}: {n}"))
        .collect();
    (record, notes)
}

pub(crate) fn import(path: &Path, cancel: &CancelToken) -> Result<(Vec<Record>, Vec<String>)> {
    let data = run(
        &Cmd::tool("bsdtar")
            .map_err(tool_error)?
            .arg("-xOf")
            .arg(path)
            .arg("--")
            .arg(DATA)
            .max_output(ARCHIVE_OUTPUT),
        cancel,
        "bsdtar",
    )?;
    let listing = run(
        &Cmd::tool("bsdtar")
            .map_err(tool_error)?
            .arg("-tf")
            .arg(path)
            .max_output(ARCHIVE_OUTPUT),
        cancel,
        "bsdtar",
    )?;
    let names = String::from_utf8_lossy(&listing)
        .lines()
        .filter(|l| l.starts_with(FILES) && !l.ends_with('/'))
        .take(MAX_FILES)
        .map(str::to_string)
        .collect();
    let archive = Archive {
        path,
        cancel,
        names,
    };
    let parsed: Data = serde_json::from_slice(&data)
        .map_err(|e| VaultError::Invalid(format!("not a 1Password export: {e}")))?;
    let vaults: Vec<Vault> = parsed.accounts.into_iter().flat_map(|a| a.vaults).collect();
    let several = vaults.len() > 1;
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for vault in vaults {
        for item in vault.items {
            if cancel.is_cancelled() {
                return Err(VaultError::Invalid("the import was cancelled".into()));
            }
            if out.len() >= MAX_ITEMS {
                skipped.push(format!("only the first {MAX_ITEMS} items were imported"));
                return Ok((out, skipped));
            }
            if item.state == TRASHED {
                skipped.push(format!("{}: in the 1Password trash", item.overview.title));
                continue;
            }
            let folder = if several && !vault.attrs.name.is_empty() {
                vec![vault.attrs.name.clone()]
            } else {
                Vec::new()
            };
            let (record, notes) = record(item, folder, &archive);
            out.push(record);
            skipped.extend(notes);
        }
    }
    Ok((out, skipped))
}
