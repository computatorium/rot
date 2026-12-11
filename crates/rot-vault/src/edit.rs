use std::path::Path;
use std::sync::Arc;

use rot_kdbx::{
    Attachment, AutoType, Binary, CustomItem, Database, Entry, MemoryProtection, Times, Uuid, Value,
};
use rot_sys::secret::{self, Secret};
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};
use crate::kinds::Kind;
use crate::otp;
use crate::paths;
use crate::view::{
    FAVOURITE_TAG, NOTES, OTP, PASSWORD, STANDARD_FIELDS, TITLE, URL, USERNAME, trash_id,
};

pub const PRESET_KEY: &str = "rot.generator.preset";
pub const SUBDOMAINS_KEY: &str = "rot.browser.subdomains";
const ON: &str = "true";
pub const ATTACHMENT_MAX_BYTES: u64 = 256 << 20;

pub fn read_attachment(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    Ok(secret::read_file(path, ATTACHMENT_MAX_BYTES)?)
}

#[derive(Clone, Debug, Default)]
pub struct EntryDraft {
    pub kind: Kind,
    pub title: String,
    pub username: String,
    pub password: Secret,
    pub url: String,
    pub notes: String,
    pub otp: Option<Secret>,
    pub tags: Vec<String>,
    pub favourite: bool,
    pub expires: Option<i64>,
    pub custom: Vec<(String, Value)>,
    pub auto_type: AutoType,
    pub preset: Option<String>,
    pub subdomains: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultSettings {
    pub name: String,
    pub description: String,
    pub default_username: String,
    pub history_max_items: i32,
    pub history_max_size: i64,
    pub recycle_bin_enabled: bool,
    pub compression: bool,
}

pub enum Edit {
    Create {
        group: Vec<String>,
        draft: EntryDraft,
    },
    Update {
        id: Uuid,
        draft: EntryDraft,
    },
    Recycle(Vec<Uuid>),
    Restore(Uuid),
    Purge(Vec<Uuid>),
    EmptyTrash,
    Move {
        ids: Vec<Uuid>,
        to: Vec<String>,
    },
    RestoreHistory {
        id: Uuid,
        index: usize,
    },
    DeleteHistory {
        id: Uuid,
        index: usize,
    },
    Favourite {
        id: Uuid,
        on: bool,
    },
    AddAttachment {
        id: Uuid,
        name: String,
        data: Zeroizing<Vec<u8>>,
    },
    RemoveAttachment {
        id: Uuid,
        name: String,
    },
    CreateGroup(Vec<String>),
    RenameGroup {
        from: Vec<String>,
        to: Vec<String>,
    },
    DeleteGroup(Vec<String>),
    Touch(Uuid),
    Settings(VaultSettings),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Created(Uuid),
    Done,
}

pub fn draft_of(entry: &Entry) -> EntryDraft {
    let get = |name: &str| entry.field(name).map_or("", Value::as_str).to_string();
    EntryDraft {
        kind: Kind::of(&entry.custom_data),
        title: get(TITLE),
        username: get(USERNAME),
        password: Secret::new(get(PASSWORD)),
        url: get(URL),
        notes: get(NOTES),
        otp: entry
            .field(OTP)
            .map(|v| Secret::new(v.as_str().to_string())),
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
        expires: entry.times.expires.then_some(entry.times.expiry),
        custom: entry
            .fields
            .iter()
            .filter(|(k, _)| !STANDARD_FIELDS.contains(&k.as_str()))
            .cloned()
            .collect(),
        auto_type: entry.auto_type.clone(),
        preset: custom_of(entry, PRESET_KEY).map(str::to_string),
        subdomains: subdomains_of(entry),
    }
}

fn store_custom(entry: &mut Entry, key: &str, value: Option<String>, now: i64) {
    entry.custom_data.retain(|(k, _)| k != key);
    if let Some(value) = value.filter(|p| !p.is_empty()) {
        entry.custom_data.push((
            key.to_string(),
            CustomItem {
                value: value.into(),
                modified: Some(now),
            },
        ));
    }
}

fn custom_of<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    entry
        .custom_data
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, item)| item.value.as_str())
}

pub fn subdomains_of(entry: &Entry) -> bool {
    custom_of(entry, SUBDOMAINS_KEY) == Some(ON)
}

fn store_options(entry: &mut Entry, preset: Option<String>, subdomains: bool, now: i64) {
    store_custom(entry, PRESET_KEY, preset, now);
    store_custom(
        entry,
        SUBDOMAINS_KEY,
        subdomains.then(|| ON.to_string()),
        now,
    );
}

fn stored(protect: bool, text: String) -> Value {
    if protect {
        Value::Protected(Secret::new(text))
    } else {
        Value::Plain(text)
    }
}

fn normalize_otp(current: Option<&Value>, text: &str) -> Result<String> {
    let text = text.trim();
    if current.is_some_and(|c| c.as_str() == text) {
        return Ok(text.to_string());
    }
    let parsed = otp::parse(&[(OTP.to_string(), text)]).or_else(|| {
        otp::decode_base32(text)
            .filter(|b| !b.is_empty())
            .map(otp::Spec::new)
    });
    parsed
        .map(|s| otp::to_otpauth(&s))
        .ok_or_else(|| VaultError::Invalid("not a valid one-time password secret".into()))
}

fn fill(
    fields: &mut Vec<(String, Value)>,
    tags: &mut Vec<String>,
    times: &mut Times,
    draft: EntryDraft,
    mp: MemoryProtection,
) -> Result<()> {
    let set = |fields: &mut Vec<(String, Value)>, name: &str, value: Value| match fields
        .iter_mut()
        .find(|(k, _)| k == name)
    {
        Some((_, v)) => *v = value,
        None => fields.push((name.to_string(), value)),
    };
    if draft.subdomains
        && let Some(host) =
            crate::sites::host(&draft.url).filter(|h| crate::sites::public_suffix(h))
    {
        return Err(VaultError::Invalid(format!(
            "{host} is shared by unrelated sites, so filling on its subdomains is not allowed"
        )));
    }
    let otp_value = match &draft.otp {
        Some(s) if !s.is_empty() => {
            let current = fields.iter().find(|(k, _)| k == OTP).map(|(_, v)| v);
            Some(Value::Protected(Secret::new(normalize_otp(
                current,
                s.expose(),
            )?)))
        }
        _ => None,
    };
    set(fields, TITLE, stored(mp.title, draft.title));
    set(fields, USERNAME, stored(mp.username, draft.username));
    set(
        fields,
        PASSWORD,
        stored(mp.password, draft.password.expose().to_string()),
    );
    set(fields, URL, stored(mp.url, draft.url));
    set(fields, NOTES, stored(mp.notes, draft.notes));
    fields.retain(|(k, _)| STANDARD_FIELDS.contains(&k.as_str()));
    match otp_value {
        Some(v) => set(fields, OTP, v),
        None => fields.retain(|(k, _)| k != OTP),
    }
    for (name, value) in draft.custom {
        if STANDARD_FIELDS.contains(&name.as_str()) {
            return Err(VaultError::Invalid(format!(
                "{name} is a standard field and cannot be a custom field"
            )));
        }
        if name.trim().is_empty() {
            return Err(VaultError::Invalid("a custom field needs a name".into()));
        }
        fields.push((name, value));
    }
    tags.clear();
    for tag in draft.tags {
        let tag = tag.trim().to_string();
        if !tag.is_empty() && !tag.eq_ignore_ascii_case(FAVOURITE_TAG) && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if draft.favourite {
        tags.push(FAVOURITE_TAG.to_string());
    }
    match draft.expires {
        Some(at) => {
            times.expires = true;
            times.expiry = at;
        }
        None => times.expires = false,
    }
    Ok(())
}

fn entry_mut(db: &mut Database, id: Uuid) -> Result<&mut Entry> {
    db.entry_mut(id).ok_or(VaultError::NoEntry)
}

pub(crate) fn snapshot(db: &mut Database, id: Uuid) -> Result<&mut Entry> {
    let items = db.meta.history_max_items;
    let size = db.meta.history_max_size;
    let entry = entry_mut(db, id)?;
    entry.snapshot_into_history(items, size);
    Ok(entry)
}

fn group_id(db: &Database, names: &[String]) -> Result<Uuid> {
    paths::find_group(&db.root, names)
        .map(|g| g.uuid)
        .ok_or_else(|| VaultError::NoGroup(paths::group_path(names)))
}

fn delete_group(db: &mut Database, names: &[String], now: i64) -> Result<()> {
    if names.is_empty() {
        return Err(VaultError::Invalid(
            "the root folder cannot be deleted".into(),
        ));
    }
    let id = group_id(db, names)?;
    if trash_id(db).is_some_and(|bin| {
        db.group(id)
            .is_some_and(|g| g.uuid == bin || g.contains_group(bin))
    }) {
        return Err(VaultError::Invalid(
            "the recycle bin cannot be deleted".into(),
        ));
    }
    if db.recycle_group(id, now)? {
        Ok(())
    } else {
        Err(VaultError::NoGroup(paths::group_path(names)))
    }
}

fn rename_group(db: &mut Database, from: &[String], to: &[String], now: i64) -> Result<()> {
    let (Some(_), Some((name, parent))) = (from.last(), to.split_last()) else {
        return Err(VaultError::Invalid("a folder path cannot be empty".into()));
    };
    let id = group_id(db, from)?;
    if parent.starts_with(from) {
        return Err(VaultError::Invalid(
            "a folder cannot be moved into itself".into(),
        ));
    }
    let target = paths::ensure_group(&mut db.root, parent, now)?;
    let sibling = db
        .group(target)
        .is_some_and(|g| g.groups.iter().any(|c| c.name == *name && c.uuid != id));
    if sibling {
        return Err(VaultError::Invalid(format!(
            "a folder named {name} already exists there"
        )));
    }
    let mut group = paths::take_group(&mut db.root, id).ok_or(VaultError::NoEntry)?;
    group.previous_parent = None;
    group.name.clone_from(name);
    group.times.modified = now;
    group.times.location_changed = now;
    db.group_mut(target)
        .ok_or_else(|| VaultError::NoGroup(paths::group_path(parent)))?
        .groups
        .push(group);
    Ok(())
}

fn restore(db: &mut Database, id: Uuid, now: i64) -> Result<()> {
    if db.restore(id, now) {
        Ok(())
    } else {
        Err(VaultError::Invalid("the item is not in the trash".into()))
    }
}

fn restore_history(db: &mut Database, id: Uuid, index: usize, now: i64) -> Result<()> {
    let old = entry_mut(db, id)?
        .history
        .get(index)
        .cloned()
        .ok_or_else(|| VaultError::Invalid("no such history entry".into()))?;
    let entry = snapshot(db, id)?;
    entry.fields = old.fields;
    entry.tags = old.tags;
    entry.attachments = old.attachments;
    entry.override_url = old.override_url;
    entry.times.expires = old.times.expires;
    entry.times.expiry = old.times.expiry;
    entry.touch(now);
    Ok(())
}

fn apply_settings(db: &mut Database, s: VaultSettings, now: i64) {
    let meta = &mut db.meta;
    if meta.name != s.name {
        meta.name = s.name;
        meta.name_changed = now;
    }
    if meta.description != s.description {
        meta.description = s.description;
        meta.description_changed = now;
    }
    if meta.default_username != s.default_username {
        meta.default_username = s.default_username;
        meta.default_username_changed = now;
    }
    meta.history_max_items = s.history_max_items;
    meta.history_max_size = s.history_max_size;
    meta.recycle_bin_enabled = s.recycle_bin_enabled;
    meta.settings_changed = now;
    db.settings.compression = s.compression;
}

pub(crate) fn apply(db: &mut Database, edit: Edit, now: i64) -> Result<Applied> {
    match edit {
        Edit::Create { group, draft } => {
            let mp = db.meta.memory_protection;
            let mut entry = Entry::new(now)?;
            let id = entry.uuid;
            draft.kind.store(&mut entry.custom_data, now);
            entry.auto_type = draft.auto_type.clone();
            store_options(&mut entry, draft.preset.clone(), draft.subdomains, now);
            fill(
                &mut entry.fields,
                &mut entry.tags,
                &mut entry.times,
                draft,
                mp,
            )?;
            let target = paths::ensure_group(&mut db.root, &group, now)?;
            db.group_mut(target)
                .ok_or_else(|| VaultError::NoGroup(paths::group_path(&group)))?
                .entries
                .push(entry);
            return Ok(Applied::Created(id));
        }
        Edit::Update { id, draft } => {
            let mp = db.meta.memory_protection;
            let kind = draft.kind;
            let auto_type = draft.auto_type.clone();
            let preset = draft.preset.clone().filter(|p| !p.is_empty());
            let subdomains = draft.subdomains;
            let current = entry_mut(db, id)?;
            let mut fields = current.fields.clone();
            let mut tags = current.tags.clone();
            let mut times = current.times;
            fill(&mut fields, &mut tags, &mut times, draft, mp)?;
            if fields == current.fields
                && tags == current.tags
                && kind == Kind::of(&current.custom_data)
                && auto_type == current.auto_type
                && preset.as_deref() == custom_of(current, PRESET_KEY)
                && subdomains == subdomains_of(current)
                && times.expires == current.times.expires
                && (!times.expires || times.expiry == current.times.expiry)
            {
                return Ok(Applied::Done);
            }
            let entry = snapshot(db, id)?;
            entry.fields = fields;
            entry.tags = tags;
            entry.times.expires = times.expires;
            entry.times.expiry = times.expiry;
            kind.store(&mut entry.custom_data, now);
            entry.auto_type = auto_type;
            store_options(entry, preset, subdomains, now);
            entry.touch(now);
        }
        Edit::Recycle(ids) => {
            for id in ids {
                if !db.recycle(id, now)? {
                    return Err(VaultError::NoEntry);
                }
            }
        }
        Edit::Restore(id) => restore(db, id, now)?,
        Edit::Purge(ids) => {
            for id in ids {
                db.delete_entry(id, now);
            }
        }
        Edit::EmptyTrash => {
            let (entries, groups) = db.recycle_bin_group().map_or_else(Default::default, |bin| {
                (
                    bin.entries.iter().map(|e| e.uuid).collect::<Vec<_>>(),
                    bin.groups.iter().map(|g| g.uuid).collect::<Vec<_>>(),
                )
            });
            for id in entries {
                db.delete_entry(id, now);
            }
            for id in groups {
                db.delete_group(id, now);
            }
        }
        Edit::Move { ids, to } => {
            let target = paths::ensure_group(&mut db.root, &to, now)?;
            for id in ids {
                if !db.move_entry(id, target, now) {
                    return Err(VaultError::NoEntry);
                }
            }
        }
        Edit::RestoreHistory { id, index } => restore_history(db, id, index, now)?,
        Edit::DeleteHistory { id, index } => {
            let history = &mut entry_mut(db, id)?.history;
            if index >= history.len() {
                return Err(VaultError::Invalid("no such history entry".into()));
            }
            history.remove(index);
        }
        Edit::Favourite { id, on } => {
            let entry = entry_mut(db, id)?;
            entry
                .tags
                .retain(|t| !t.eq_ignore_ascii_case(FAVOURITE_TAG));
            if on {
                entry.tags.push(FAVOURITE_TAG.to_string());
            }
            entry.touch(now);
        }
        Edit::AddAttachment { id, name, data } => {
            let entry = snapshot(db, id)?;
            let binary = Arc::new(Binary {
                data,
                protect: true,
            });
            match entry.attachments.iter_mut().find(|a| a.name == name) {
                Some(a) => a.binary = binary,
                None => entry.attachments.push(Attachment { name, binary }),
            }
            entry.touch(now);
        }
        Edit::RemoveAttachment { id, name } => {
            let entry = snapshot(db, id)?;
            entry.attachments.retain(|a| a.name != name);
            entry.touch(now);
        }
        Edit::CreateGroup(names) => {
            paths::ensure_group(&mut db.root, &names, now)?;
        }
        Edit::RenameGroup { from, to } => rename_group(db, &from, &to, now)?,
        Edit::DeleteGroup(names) => delete_group(db, &names, now)?,
        Edit::Touch(id) => {
            let entry = entry_mut(db, id)?;
            entry.times.usage_count = entry.times.usage_count.saturating_add(1);
            entry.times.accessed = now;
        }
        Edit::Settings(s) => apply_settings(db, s, now),
    }
    Ok(Applied::Done)
}
