mod bitwarden;
mod csv;
mod keepass;
mod onepassword;
mod pass;

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use rot_kdbx::{Database, Entry, Group, Uuid, Value};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::Cmd;
use rot_sys::secret::{self, Secret};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::edit::{Edit, EntryDraft};
use crate::error::{Result, VaultError};
use crate::otp;
use crate::session::Session;
use crate::view::{OTP, PASSWORD, STANDARD_FIELDS, trash_id};

pub use csv::{Column, Mapping};

const LIMIT: u64 = 256 << 20;
pub(crate) const SECRET_OUTPUT: usize = 1 << 20;
pub(crate) const ARCHIVE_OUTPUT: usize = LIMIT as usize;
const SNIFF: u64 = 64 << 10;
const EXPORT_MODE: u32 = 0o600;
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const UNTITLED: &str = "Untitled";
const OTP_FALLBACK: &str = "TOTP";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Format {
    KeePassXml,
    KeePassCsv,
    BitwardenJson,
    BitwardenCsv,
    OnePux,
    OnePasswordCsv,
    ChromeCsv,
    FirefoxCsv,
    SafariCsv,
    Pass,
    GenericCsv(Mapping),
}

impl Format {
    pub const NAMES: [&'static str; 10] = [
        "keepass-xml",
        "keepass-csv",
        "bitwarden-json",
        "bitwarden-csv",
        "1pux",
        "1password-csv",
        "chrome-csv",
        "firefox-csv",
        "safari-csv",
        "pass",
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Format::KeePassXml => "keepass-xml",
            Format::KeePassCsv => "keepass-csv",
            Format::BitwardenJson => "bitwarden-json",
            Format::BitwardenCsv => "bitwarden-csv",
            Format::OnePux => "1pux",
            Format::OnePasswordCsv => "1password-csv",
            Format::ChromeCsv => "chrome-csv",
            Format::FirefoxCsv => "firefox-csv",
            Format::SafariCsv => "safari-csv",
            Format::Pass => "pass",
            Format::GenericCsv(_) => "csv",
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "keepass-xml" => Format::KeePassXml,
            "keepass-csv" => Format::KeePassCsv,
            "bitwarden-json" => Format::BitwardenJson,
            "bitwarden-csv" => Format::BitwardenCsv,
            "1pux" => Format::OnePux,
            "1password-csv" => Format::OnePasswordCsv,
            "chrome-csv" => Format::ChromeCsv,
            "firefox-csv" => Format::FirefoxCsv,
            "safari-csv" => Format::SafariCsv,
            "pass" => Format::Pass,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    pub folder: Vec<String>,
    pub draft: EntryDraft,
    pub attachments: Vec<(String, Zeroizing<Vec<u8>>)>,
    pub created: Option<i64>,
    pub modified: Option<i64>,
    pub password_history: Vec<(i64, Secret)>,
}

#[derive(Clone, Debug, Default)]
pub struct Imported {
    pub records: Vec<Record>,
    pub skipped: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub added: usize,
    pub duplicates: usize,
    pub attachments: usize,
    pub failed: Vec<String>,
}

impl Record {
    pub(crate) fn new(folder: Vec<String>, mut draft: EntryDraft) -> Record {
        let mut custom: Vec<(String, Value)> = Vec::new();
        if let Some(raw) = draft.otp.take().filter(|s| !s.is_empty()) {
            match normalize_otp(raw.expose()) {
                Some(uri) => draft.otp = Some(Secret::new(uri)),
                None => custom.push((OTP_FALLBACK.to_string(), Value::Protected(raw))),
            }
        }
        custom.extend(std::mem::take(&mut draft.custom));
        for (name, value) in custom {
            if name.trim().is_empty() || value.as_str().is_empty() {
                continue;
            }
            let mut unique = name.trim().to_string();
            if STANDARD_FIELDS.contains(&unique.as_str()) {
                unique = format!("{unique} (imported)");
            }
            let base = unique.clone();
            let mut n = 2;
            while draft.custom.iter().any(|(k, _)| *k == unique) {
                unique = format!("{base} ({n})");
                n += 1;
            }
            draft.custom.push((unique, value));
        }
        if draft.title.trim().is_empty() {
            draft.title = [
                crate::sites::host(&draft.url).unwrap_or_default(),
                draft.username.clone(),
            ]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_else(|| UNTITLED.to_string());
        }
        Record {
            folder,
            draft,
            attachments: Vec::new(),
            created: None,
            modified: None,
            password_history: Vec::new(),
        }
    }
}

fn normalize_otp(text: &str) -> Option<String> {
    let text = text.trim();
    otp::parse(&[(OTP.to_string(), text)])
        .or_else(|| {
            otp::decode_base32(text)
                .filter(|b| !b.is_empty())
                .map(otp::Spec::new)
        })
        .map(|spec| otp::to_otpauth(&spec))
}

pub(crate) fn tool_error(e: impl std::fmt::Display) -> VaultError {
    VaultError::Invalid(format!("{e:#}"))
}

pub(crate) fn run(cmd: &Cmd, cancel: &CancelToken, what: &str) -> Result<Zeroizing<Vec<u8>>> {
    cmd.run_checked(cancel, what)
        .map(|done| done.stdout)
        .map_err(tool_error)
}

pub(crate) fn text_of(bytes: &[u8]) -> Result<Zeroizing<String>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| VaultError::Invalid("the file is not UTF-8 text".into()))?;
    Ok(Zeroizing::new(
        text.strip_prefix('\u{feff}').unwrap_or(text).to_string(),
    ))
}

pub(crate) struct EntryRow<'a> {
    pub folder: Vec<String>,
    pub group: Uuid,
    pub entry: &'a Entry,
}

pub(crate) fn entry_rows(db: &Database) -> Vec<EntryRow<'_>> {
    let trash = trash_id(db);
    let mut rows = Vec::new();
    db.walk_entries(&mut |chain: &[&Group], entry| {
        if trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)) {
            return;
        }
        let Some(group) = chain.last() else {
            return;
        };
        rows.push(EntryRow {
            folder: crate::paths::chain_names(chain),
            group: group.uuid,
            entry,
        });
    });
    rows
}

fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    Ok(secret::read_file(path, LIMIT)?)
}

fn sniff(path: &Path) -> std::io::Result<Zeroizing<Vec<u8>>> {
    secret::read_wiped(File::open(path)?.take(SNIFF), SNIFF)
}

pub fn detect(path: &Path) -> Option<Format> {
    if path.is_dir() {
        return pass::looks_like_store(path).then_some(Format::Pass);
    }
    let head = sniff(path).ok()?;
    if head.starts_with(ZIP_MAGIC) {
        return Some(Format::OnePux);
    }
    let text = Zeroizing::new(String::from_utf8_lossy(&head).into_owned());
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with('<') {
        return text.contains("<KeePassFile").then_some(Format::KeePassXml);
    }
    if text.starts_with('{') {
        return ["\"items\"", "\"folders\"", "\"encrypted\""]
            .iter()
            .any(|k| text.contains(k))
            .then_some(Format::BitwardenJson);
    }
    let header: Vec<String> = csv::records(text)
        .into_iter()
        .next()?
        .iter()
        .map(|h| h.trim().to_lowercase())
        .collect();
    let has = |name: &str| header.iter().any(|h| h == name);
    if has("login_uri") {
        Some(Format::BitwardenCsv)
    } else if has("httprealm") {
        Some(Format::FirefoxCsv)
    } else if has("group") && has("title") && has("password") {
        Some(Format::KeePassCsv)
    } else if has("favorite") || has("archived") {
        Some(Format::OnePasswordCsv)
    } else if has("otpauth") && has("title") {
        Some(Format::SafariCsv)
    } else if has("name") && has("url") && has("password") {
        Some(Format::ChromeCsv)
    } else {
        None
    }
}

pub fn preview(path: &Path, rows: usize) -> Result<Vec<Vec<String>>> {
    let head = sniff(path)?;
    let complete = head.len() < usize::try_from(SNIFF).unwrap_or(usize::MAX);
    let text = Zeroizing::new(String::from_utf8_lossy(&head).into_owned());
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut found = csv::records(text);
    if !complete {
        found.pop();
    }
    found.truncate(rows);
    Ok(found)
}

pub fn import(fmt: &Format, path: &Path, cancel: &CancelToken) -> Result<Imported> {
    import_with_progress(fmt, path, cancel, &mut |_, _| {})
}

pub fn import_with_progress(
    fmt: &Format,
    path: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Imported> {
    let (records, skipped) = match fmt {
        Format::OnePux => onepassword::import(path, cancel)?,
        Format::Pass => pass::import(path, cancel, progress)?,
        other => {
            let bytes = read(path)?;
            let records = match other {
                Format::KeePassXml => keepass::import(&bytes)?,
                Format::KeePassCsv => csv::headed(&bytes, true)?,
                Format::BitwardenJson => bitwarden::import(&bytes)?,
                Format::GenericCsv(mapping) => csv::mapped(&bytes, mapping)?,
                _ => csv::headed(&bytes, false)?,
            };
            (records, Vec::new())
        }
    };
    Ok(Imported { records, skipped })
}

fn fingerprint(title: &str, username: &str, password: &str, url: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [title, username, password, url] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.finalize().into()
}

pub fn apply(session: &mut Session, imported: Imported, into: Vec<String>) -> ImportReport {
    let mut report = ImportReport {
        failed: imported.skipped,
        ..ImportReport::default()
    };
    let mut seen: HashSet<[u8; 32]> = HashSet::new();
    let (entries, _) = session.summaries();
    for existing in entries.iter().filter(|e| !e.in_trash) {
        let password = session.reveal(existing.id, PASSWORD);
        seen.insert(fingerprint(
            &existing.title,
            &existing.username,
            password.as_ref().map_or("", Secret::expose),
            existing.urls.first().map_or("", String::as_str),
        ));
    }
    let at = rot_core::fmt::now();
    for record in imported.records {
        let key = fingerprint(
            &record.draft.title,
            &record.draft.username,
            record.draft.password.expose(),
            &record.draft.url,
        );
        if !seen.insert(key) {
            report.duplicates += 1;
            continue;
        }
        let title = record.draft.title.clone();
        let (made, changed) = (record.created, record.modified);
        let history = record.password_history;
        let group: Vec<String> = into.iter().cloned().chain(record.folder).collect();
        let created = session.apply(
            Edit::Create {
                group,
                draft: record.draft,
            },
            at,
        );
        let id = match created {
            Ok(crate::edit::Applied::Created(id)) => id,
            Ok(crate::edit::Applied::Done) => continue,
            Err(e) => {
                report.failed.push(format!("{title}: {e}"));
                continue;
            }
        };
        report.added += 1;
        for (name, data) in record.attachments {
            let added = session.apply(
                Edit::AddAttachment {
                    id,
                    name: name.clone(),
                    data,
                },
                at,
            );
            match added {
                Ok(_) => report.attachments += 1,
                Err(e) => report
                    .failed
                    .push(format!("{title}: attachment {name}: {e}")),
            }
        }
        restore_times(session, id, made, changed, history);
    }
    report
}

fn restore_times(
    session: &mut Session,
    id: Uuid,
    created: Option<i64>,
    modified: Option<i64>,
    mut history: Vec<(i64, Secret)>,
) {
    if created.is_none() && modified.is_none() && history.is_empty() {
        return;
    }
    let Some(entry) = session.database_mut().entry_mut(id) else {
        return;
    };
    history.sort_by_key(|(at, _)| *at);
    let mut past = Vec::with_capacity(history.len());
    for (at, password) in history {
        let mut old = entry.clone();
        old.history.clear();
        old.set_field(PASSWORD, Value::Protected(password));
        old.times.modified = at;
        past.push(old);
    }
    entry.history = past;
    if let Some(at) = created {
        entry.times.created = at;
    }
    if let Some(at) = modified.or(created) {
        entry.times.modified = at;
    }
}

pub fn export(session: &Session, fmt: &Format, path: &Path) -> Result<()> {
    let db = session.database();
    let bytes: Zeroizing<Vec<u8>> = match fmt {
        Format::KeePassXml => keepass::export_xml(db)?,
        Format::KeePassCsv => keepass::export_csv(db),
        Format::BitwardenJson => Zeroizing::new(bitwarden::export(db)?),
        other => {
            return Err(VaultError::Invalid(format!(
                "{} cannot be written; export keepass-xml, keepass-csv or bitwarden-json",
                other.name()
            )));
        }
    };
    fsutil::atomic_write(path, &bytes, EXPORT_MODE).map_err(tool_error)
}
