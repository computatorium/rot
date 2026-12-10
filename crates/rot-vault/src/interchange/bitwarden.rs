use std::collections::HashMap;

use rot_kdbx::{Database, Value};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use super::{Record, entry_rows};
use crate::edit::EntryDraft;
use crate::error::{Result, VaultError};
use crate::paths;
use crate::view::{
    EXTRA_URL_PREFIX, FAVOURITE_TAG, NOTES, OTP, PASSWORD, STANDARD_FIELDS, TITLE, URL, USERNAME,
};

const PROTECTED_CARD: [&str; 2] = ["number", "code"];
const PROTECTED_IDENTITY: [&str; 3] = ["ssn", "passportNumber", "licenseNumber"];
const HIDDEN: u8 = 1;
const LINKED: u8 = 3;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Export {
    encrypted: bool,
    folders: Vec<Folder>,
    items: Vec<Item>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Folder {
    id: Option<String>,
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Item {
    folder_id: Option<String>,
    name: Option<String>,
    notes: Option<String>,
    favorite: bool,
    fields: Vec<Field>,
    login: Option<Login>,
    card: Option<Map<String, Json>>,
    identity: Option<Map<String, Json>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Field {
    name: Option<String>,
    value: Option<String>,
    #[serde(rename = "type")]
    kind: u8,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Login {
    username: Option<String>,
    password: Option<String>,
    totp: Option<String>,
    uris: Vec<Uri>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Uri {
    uri: Option<String>,
}

fn label(key: &str) -> String {
    let mut out = String::new();
    for c in key.chars() {
        if out.is_empty() {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn section(map: &Map<String, Json>, protected: &[&str], custom: &mut Vec<(String, Value)>) {
    for (key, value) in map {
        let Some(text) = value.as_str().filter(|t| !t.is_empty()) else {
            continue;
        };
        let value = if protected.contains(&key.as_str()) {
            Value::Protected(Secret::new(text.to_string()))
        } else {
            Value::Plain(text.to_string())
        };
        custom.push((label(key), value));
    }
}

pub(crate) fn import(bytes: &[u8]) -> Result<Vec<Record>> {
    let export: Export = serde_json::from_slice(bytes)
        .map_err(|e| VaultError::Invalid(format!("not a Bitwarden export: {e}")))?;
    if export.encrypted {
        return Err(VaultError::Invalid(
            "this Bitwarden export is encrypted; export it unencrypted".into(),
        ));
    }
    let names: HashMap<String, String> = export
        .folders
        .into_iter()
        .filter_map(|f| f.id.map(|id| (id, f.name)))
        .collect();
    let mut out = Vec::new();
    for item in export.items {
        let mut draft = EntryDraft {
            title: item.name.unwrap_or_default(),
            notes: item.notes.unwrap_or_default(),
            favourite: item.favorite,
            ..EntryDraft::default()
        };
        if let Some(login) = item.login {
            draft.username = login.username.unwrap_or_default();
            draft.password = Secret::new(login.password.unwrap_or_default());
            draft.otp = login.totp.filter(|t| !t.trim().is_empty()).map(Secret::new);
            let mut uris = login
                .uris
                .into_iter()
                .filter_map(|u| u.uri)
                .filter(|u| !u.trim().is_empty());
            draft.url = uris.next().unwrap_or_default();
            for (n, extra) in uris.enumerate() {
                draft
                    .custom
                    .push((format!("URL {}", n + 2), Value::Plain(extra)));
            }
        }
        if let Some(card) = &item.card {
            section(card, &PROTECTED_CARD, &mut draft.custom);
        }
        if let Some(identity) = &item.identity {
            section(identity, &PROTECTED_IDENTITY, &mut draft.custom);
        }
        for field in item.fields {
            let (Some(name), Some(value)) = (field.name, field.value) else {
                continue;
            };
            if name.is_empty() || value.is_empty() || field.kind == LINKED {
                continue;
            }
            let value = if field.kind == HIDDEN {
                Value::Protected(Secret::new(value))
            } else {
                Value::Plain(value)
            };
            draft.custom.push((name, value));
        }
        let folder = item
            .folder_id
            .and_then(|id| names.get(&id))
            .map(|name| {
                name.split('/')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push(Record::new(folder, draft));
    }
    Ok(out)
}

#[derive(Serialize)]
struct OutExport {
    encrypted: bool,
    folders: Vec<OutFolder>,
    items: Vec<OutItem>,
}

#[derive(Serialize)]
struct OutFolder {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutItem {
    id: String,
    folder_id: Option<String>,
    #[serde(rename = "type")]
    kind: u8,
    name: String,
    notes: Option<String>,
    favorite: bool,
    fields: Vec<OutField>,
    login: OutLogin,
}

#[derive(Serialize)]
struct OutField {
    name: String,
    value: String,
    #[serde(rename = "type")]
    kind: u8,
}

#[derive(Serialize)]
struct OutLogin {
    username: Option<String>,
    password: Option<String>,
    totp: Option<String>,
    uris: Vec<OutUri>,
}

#[derive(Serialize)]
struct OutUri {
    uri: String,
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

pub(crate) fn export(db: &Database) -> Result<Vec<u8>> {
    let mut folders: Vec<OutFolder> = Vec::new();
    let mut items = Vec::new();
    for row in entry_rows(db) {
        let entry = row.entry;
        let get = |name: &str| entry.field(name).map_or("", Value::as_str);
        let folder_id = if row.folder.is_empty() {
            None
        } else {
            let name = row.folder.join("/");
            let id = match folders.iter().find(|f| f.name == name) {
                Some(f) => f.id.clone(),
                None => {
                    let id = paths::id_hex(row.group);
                    folders.push(OutFolder {
                        id: id.clone(),
                        name,
                    });
                    id
                }
            };
            Some(id)
        };
        let mut uris: Vec<OutUri> = Vec::new();
        if !get(URL).is_empty() {
            uris.push(OutUri {
                uri: get(URL).to_string(),
            });
        }
        let mut fields = Vec::new();
        for (name, value) in &entry.fields {
            if name.starts_with(EXTRA_URL_PREFIX) {
                if !value.as_str().is_empty() {
                    uris.push(OutUri {
                        uri: value.as_str().to_string(),
                    });
                }
            } else if !STANDARD_FIELDS.contains(&name.as_str()) {
                fields.push(OutField {
                    name: name.clone(),
                    value: value.as_str().to_string(),
                    kind: if value.is_protected() { HIDDEN } else { 0 },
                });
            }
        }
        items.push(OutItem {
            id: paths::id_hex(entry.uuid),
            folder_id,
            kind: 1,
            name: get(TITLE).to_string(),
            notes: some(get(NOTES)),
            favorite: entry
                .tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case(FAVOURITE_TAG)),
            fields,
            login: OutLogin {
                username: some(get(USERNAME)),
                password: some(get(PASSWORD)),
                totp: some(get(OTP)),
                uris,
            },
        });
    }
    serde_json::to_vec_pretty(&OutExport {
        encrypted: false,
        folders,
        items,
    })
    .map_err(|e| VaultError::Invalid(e.to_string()))
}
