use std::collections::HashMap;
use std::path::PathBuf;

use rot_kdbx::{Cipher, Database, Entry, Group, Kdf, Uuid, Value};

use crate::kinds::Kind;
use crate::otp;
use crate::paths;

pub const FAVOURITE_TAG: &str = "Favorite";
pub const PASSWORD: &str = "Password";
pub const TITLE: &str = "Title";
pub const USERNAME: &str = "UserName";
pub const URL: &str = "URL";
pub const NOTES: &str = "Notes";
pub const OTP: &str = "otp";
pub const EXTRA_URL_PREFIX: &str = "KP2A_URL";
pub const STANDARD_FIELDS: [&str; 6] = [TITLE, USERNAME, PASSWORD, URL, NOTES, OTP];

const DAY: i64 = 86_400;
const EXPIRING_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HealthFlags {
    pub weak: bool,
    pub reused: bool,
    pub old: bool,
    pub expired: bool,
    pub expiring: bool,
    pub pwned: bool,
    pub insecure: bool,
    pub no_2fa: bool,
}

impl HealthFlags {
    pub fn any(&self) -> bool {
        self.weak
            || self.reused
            || self.old
            || self.expired
            || self.expiring
            || self.pwned
            || self.insecure
            || self.no_2fa
    }
}

#[derive(Clone, Debug)]
pub struct EntrySummary {
    pub id: Uuid,
    pub path: String,
    pub group: Vec<String>,
    pub title: String,
    pub username: String,
    pub urls: Vec<String>,
    pub tags: Vec<String>,
    pub favourite: bool,
    pub has_totp: bool,
    pub has_passkey: bool,
    pub attachments: usize,
    pub modified: i64,
    pub accessed: i64,
    pub uses: u64,
    pub expires: Option<i64>,
    pub flags: HealthFlags,
    pub in_trash: bool,
}

#[derive(Clone, Debug)]
pub struct GroupSummary {
    pub path: Vec<String>,
    pub name: String,
    pub entries: usize,
    pub total: usize,
    pub groups: usize,
    pub is_trash: bool,
}

#[derive(Clone, Debug)]
pub struct FieldView {
    pub name: String,
    pub protected: bool,
    pub value: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AttachmentView {
    pub name: String,
    pub size: usize,
}

#[derive(Clone, Debug)]
pub struct HistoryView {
    pub index: usize,
    pub modified: i64,
    pub changed: Vec<String>,
}

pub const TAGS: &str = "Tags";
pub const ATTACHMENTS: &str = "Attachments";
pub const EXPIRY: &str = "Expiry";

#[derive(Clone, Debug)]
pub struct EntryDetail {
    pub summary: EntrySummary,
    pub kind: Kind,
    pub url: String,
    pub notes: String,
    pub has_password: bool,
    pub fields: Vec<FieldView>,
    pub passkey: Option<crate::passkey::PasskeyView>,
    pub attachment_list: Vec<AttachmentView>,
    pub created: i64,
    pub history: Vec<HistoryView>,
}

#[derive(Clone, Debug)]
pub struct VaultInfo {
    pub name: String,
    pub path: PathBuf,
    pub entries: usize,
    pub groups: usize,
    pub trash: usize,
    pub version: (u16, u16),
    pub cipher: String,
    pub kdf: String,
}

pub(crate) fn text<'a>(entry: &'a Entry, name: &str) -> &'a str {
    entry.field(name).map_or("", |v| v.as_str())
}

pub(crate) fn otp_spec(entry: &Entry) -> Option<otp::Spec> {
    let fields: Vec<(String, &str)> = entry
        .fields
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str()))
        .collect();
    otp::parse(&fields)
}

pub(crate) fn is_secret_field(name: &str) -> bool {
    name == PASSWORD || name == OTP || name == "TOTP Seed" || name.starts_with("TimeOtp-Secret")
}

pub(crate) fn trash_id(db: &Database) -> Option<Uuid> {
    db.recycle_bin_group().map(|g| g.uuid)
}

pub(crate) fn expiry_flags(entry: &Entry, now: i64, days: i64) -> HealthFlags {
    let t = &entry.times;
    HealthFlags {
        expired: t.expires && t.expiry <= now,
        expiring: t.expires && t.expiry > now && t.expiry - now <= days * DAY,
        ..HealthFlags::default()
    }
}

pub fn extra_url_name(n: usize) -> String {
    if n == 0 {
        EXTRA_URL_PREFIX.to_string()
    } else {
        format!("{EXTRA_URL_PREFIX}_{n}")
    }
}

pub(crate) fn urls(entry: &Entry) -> impl Iterator<Item = &str> {
    entry
        .fields
        .iter()
        .filter(|(name, value)| {
            (name == URL || name.starts_with(EXTRA_URL_PREFIX)) && !value.as_str().is_empty()
        })
        .map(|(_, value)| value.as_str())
}

pub(crate) fn site_flags(entry: &Entry) -> HealthFlags {
    let has_password = !text(entry, PASSWORD).is_empty();
    HealthFlags {
        insecure: has_password && urls(entry).any(crate::sites::insecure),
        no_2fa: has_password
            && otp_spec(entry).is_none()
            && urls(entry).any(crate::sites::offers_two_factor),
        ..HealthFlags::default()
    }
}

pub(crate) fn summary(
    db: &Database,
    chain: &[&Group],
    entry: &Entry,
    cached: &HashMap<Uuid, HealthFlags>,
    now: i64,
) -> EntrySummary {
    let group = paths::chain_names(chain);
    let title = text(entry, TITLE).to_string();
    let urls: Vec<String> = urls(entry).map(str::to_string).collect();
    let trash = trash_id(db);
    let mut flags = cached.get(&entry.uuid).copied().unwrap_or_default();
    let expiry = expiry_flags(entry, now, EXPIRING_DAYS);
    flags.expired |= expiry.expired;
    flags.expiring |= expiry.expiring;
    let site = site_flags(entry);
    flags.insecure = site.insecure;
    flags.no_2fa = site.no_2fa;
    EntrySummary {
        id: entry.uuid,
        path: paths::path_of(&group, &title),
        group,
        title,
        username: text(entry, USERNAME).to_string(),
        urls,
        tags: entry
            .tags
            .iter()
            .filter(|t| !t.eq_ignore_ascii_case(FAVOURITE_TAG))
            .cloned()
            .collect(),
        favourite: entry
            .tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(FAVOURITE_TAG)),
        has_totp: otp_spec(entry).is_some(),
        has_passkey: crate::passkey::view(entry).is_some(),
        attachments: entry.attachments.len(),
        modified: entry.times.modified,
        accessed: entry.times.accessed,
        uses: entry.times.usage_count,
        expires: entry.times.expires.then_some(entry.times.expiry),
        flags,
        in_trash: trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)),
    }
}

pub fn field_views(fields: &[(String, Value)]) -> Vec<FieldView> {
    fields
        .iter()
        .filter(|(name, _)| {
            !STANDARD_FIELDS.contains(&name.as_str())
                && !crate::passkey::ATTRIBUTES.contains(&name.as_str())
        })
        .map(|(name, value)| {
            let hidden = value.is_protected() || is_secret_field(name);
            FieldView {
                name: name.clone(),
                protected: hidden,
                value: (!hidden).then(|| value.as_str().to_string()),
            }
        })
        .collect()
}

pub(crate) fn detail(summary: EntrySummary, entry: &Entry) -> EntryDetail {
    let fields = field_views(&entry.fields);
    let history = history_views(entry);
    EntryDetail {
        kind: Kind::of(&entry.custom_data),
        url: text(entry, URL).to_string(),
        notes: text(entry, NOTES).to_string(),
        has_password: !text(entry, PASSWORD).is_empty(),
        fields,
        passkey: crate::passkey::view(entry),
        attachment_list: entry
            .attachments
            .iter()
            .map(|a| AttachmentView {
                name: a.name.clone(),
                size: a.binary.data.len(),
            })
            .collect(),
        created: entry.times.created,
        history,
        summary,
    }
}

fn differences(old: Option<&Entry>, new: &Entry) -> Vec<String> {
    let Some(old) = old else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for (name, value) in &new.fields {
        if old.field(name) != Some(value) {
            names.push(name.clone());
        }
    }
    for (name, _) in &old.fields {
        if new.field(name).is_none() && !names.contains(name) {
            names.push(name.clone());
        }
    }
    if old.tags != new.tags {
        names.push(TAGS.to_string());
    }
    let files = |e: &Entry| -> Vec<(String, usize)> {
        e.attachments
            .iter()
            .map(|a| (a.name.clone(), a.binary.data.len()))
            .collect()
    };
    if files(old) != files(new) {
        names.push(ATTACHMENTS.to_string());
    }
    if old.times.expires != new.times.expires
        || (new.times.expires && old.times.expiry != new.times.expiry)
    {
        names.push(EXPIRY.to_string());
    }
    names
}

fn history_views(entry: &Entry) -> Vec<HistoryView> {
    let mut order: Vec<usize> = (0..entry.history.len()).collect();
    order.sort_by_key(|i| entry.history.get(*i).map_or(0, |h| h.times.modified));
    let mut views: Vec<HistoryView> = Vec::new();
    let mut previous: Option<&Entry> = None;
    for index in order {
        let Some(h) = entry.history.get(index) else {
            continue;
        };
        views.push(HistoryView {
            index,
            modified: h.times.modified,
            changed: differences(previous, h),
        });
        previous = Some(h);
    }
    views.reverse();
    views
}

pub(crate) fn cipher_label(cipher: Cipher) -> &'static str {
    match cipher {
        Cipher::Aes256 => "AES-256",
        Cipher::ChaCha20 => "ChaCha20",
        Cipher::Twofish => "Twofish",
    }
}

pub(crate) fn kdf_label(kdf: &Kdf) -> String {
    match kdf {
        Kdf::Aes { rounds, .. } => format!("AES-KDF, {rounds} rounds"),
        Kdf::Argon2 {
            variant,
            memory,
            iterations,
            parallelism,
            ..
        } => {
            let name = match variant {
                rot_kdbx::Argon2Variant::D => "Argon2d",
                rot_kdbx::Argon2Variant::Id => "Argon2id",
            };
            format!(
                "{name}, {} MiB, {iterations} passes, {parallelism} lanes",
                memory >> 20
            )
        }
    }
}

pub(crate) fn group_summaries(db: &Database) -> Vec<GroupSummary> {
    fn count(g: &Group) -> usize {
        g.entries.len() + g.groups.iter().map(count).sum::<usize>()
    }
    fn walk(g: &Group, path: &mut Vec<String>, trash: Option<Uuid>, out: &mut Vec<GroupSummary>) {
        for child in &g.groups {
            path.push(child.name.clone());
            out.push(GroupSummary {
                path: path.clone(),
                name: child.name.clone(),
                entries: child.entries.len(),
                total: count(child),
                groups: child.groups.len(),
                is_trash: trash == Some(child.uuid),
            });
            walk(child, path, trash, out);
            path.pop();
        }
    }
    let mut out = Vec::new();
    walk(&db.root, &mut Vec::new(), trash_id(db), &mut out);
    out
}
