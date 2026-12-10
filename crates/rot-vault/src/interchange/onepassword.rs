use std::path::Path;

use rot_core::locale::CivilDate;
use rot_kdbx::Value;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use serde::Deserialize;
use serde_json::{Map, Value as Json};
use zeroize::Zeroizing;

use super::{ARCHIVE_OUTPUT, Record, run, tool_error};
use crate::edit::EntryDraft;
use crate::error::{Result, VaultError};

const DATA: &str = "export.data";
const FILES: &str = "files/";
const TRASHED: &str = "trashed";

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
    state: String,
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
    document_attributes: Option<Document>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LoginField {
    value: Json,
    designation: String,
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
        ("concealed", v) => (scalar(v), true),
        ("date", Json::Number(n)) => (n.as_i64().map(date).unwrap_or_default(), false),
        ("monthYear", Json::Number(n)) => {
            let n = n.as_i64().unwrap_or(0);
            (format!("{:04}-{:02}", n / 100, n % 100), false)
        }
        (_, v) => (scalar(v), false),
    }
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

fn record(item: Item, folder: Vec<String>, archive: &Archive) -> Option<Record> {
    if item.state == TRASHED {
        return None;
    }
    let details = item.details;
    let mut draft = EntryDraft {
        title: item.overview.title,
        notes: details.notes_plain.unwrap_or_default(),
        favourite: item.fav_index > 0,
        tags: item.overview.tags,
        ..EntryDraft::default()
    };
    for field in &details.login_fields {
        let text = scalar(&field.value);
        match field.designation.as_str() {
            "username" if draft.username.is_empty() => draft.username = text,
            "password" if draft.password.is_empty() => draft.password = Secret::new(text),
            _ => {}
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
        draft
            .custom
            .push((format!("URL {}", n + 2), Value::Plain(extra)));
    }
    let mut attachments = Vec::new();
    if let Some(doc) = details.document_attributes {
        attachments.extend(archive.attachment(&doc.document_id, &doc.file_name));
    }
    for section in details.sections {
        for field in section.fields {
            let Some((kind, value)) = field.value.iter().next() else {
                continue;
            };
            if kind == "file" {
                let id_of = |key: &str| value.get(key).and_then(Json::as_str).unwrap_or_default();
                let id = if id_of("attachmentId").is_empty() {
                    id_of("documentId")
                } else {
                    id_of("attachmentId")
                };
                attachments.extend(archive.attachment(id, id_of("fileName")));
                continue;
            }
            let (text, protected) = typed(kind, value);
            if text.is_empty() {
                continue;
            }
            if kind == "totp" && draft.otp.is_none() {
                draft.otp = Some(Secret::new(text));
                continue;
            }
            let name = match (section.title.is_empty(), field.title.is_empty()) {
                (_, true) => section.title.clone(),
                (true, false) => field.title.clone(),
                (false, false) => format!("{}: {}", section.title, field.title),
            };
            let stored = if protected || kind == "totp" {
                Value::Protected(Secret::new(text))
            } else {
                Value::Plain(text)
            };
            draft.custom.push((name, stored));
        }
    }
    let mut record = Record::new(folder, draft);
    record.attachments = attachments;
    Some(record)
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
            let folder = if several && !vault.attrs.name.is_empty() {
                vec![vault.attrs.name.clone()]
            } else {
                Vec::new()
            };
            let title = item.overview.title.clone();
            match record(item, folder, &archive) {
                Some(r) => out.push(r),
                None => skipped.push(format!("{title}: in the 1Password trash")),
            }
        }
    }
    Ok((out, skipped))
}
