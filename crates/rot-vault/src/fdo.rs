use std::collections::BTreeMap;

use data_encoding::BASE64;
use rot_kdbx::{Database, Entry, Group, Uuid, Value};
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::edit;
use crate::error::{Result, VaultError};
use crate::paths;
use crate::session::Session;
use crate::view::{NOTES, OTP, PASSWORD, TITLE, trash_id};

pub const DATA: &str = "FDO_SECRETS_DATA";
pub const CONTENT_TYPE: &str = "FDO_SECRETS_CONTENT_TYPE";
pub const TEXT: &str = "text/plain";
pub const DEFAULT_FOLDER: &str = "Keyring";
const UNNAMED: &str = "Login";
const APP_KEY_SCHEMA: &str = "org.freedesktop.impl.portal.Secret";
const APP_KEY_BYTES: usize = 64;
const APP_KEY_TYPE: &str = "application/octet-stream";
pub const MAX_ATTRIBUTES: usize = 64;
pub const MAX_TEXT_BYTES: usize = 4096;

const HIDDEN: [&str; 6] = [TITLE, PASSWORD, NOTES, OTP, DATA, CONTENT_TYPE];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root(Vec<String>);

impl Root {
    pub fn parse(folder: &str) -> Option<Root> {
        let parts = paths::split(folder);
        (!parts.is_empty()).then_some(Root(parts))
    }

    pub fn label(&self) -> &str {
        self.0.last().map_or(DEFAULT_FOLDER, String::as_str)
    }

    fn parts(&self) -> &[String] {
        &self.0
    }
}

impl Default for Root {
    fn default() -> Root {
        Root(vec![DEFAULT_FOLDER.to_string()])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: Uuid,
    pub label: String,
    pub attributes: BTreeMap<String, String>,
    pub created: i64,
    pub modified: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub id: Option<Uuid>,
    pub label: String,
    pub default: bool,
    pub created: i64,
    pub modified: i64,
    pub items: Vec<Item>,
}

pub struct Payload {
    pub value: Zeroizing<Vec<u8>>,
    pub content_type: String,
}

pub struct NewItem {
    pub label: String,
    pub attributes: BTreeMap<String, String>,
    pub payload: Payload,
    pub replace: bool,
}

fn too_long(what: &str) -> VaultError {
    VaultError::Invalid(format!("the {what} is too long"))
}

pub fn check_text(text: &str, what: &str) -> Result<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(too_long(what));
    }
    Ok(())
}

pub fn check_attributes(attributes: &BTreeMap<String, String>) -> Result<()> {
    if attributes.len() > MAX_ATTRIBUTES {
        return Err(VaultError::Invalid(
            "an item has too many attributes".into(),
        ));
    }
    for (k, v) in attributes {
        check_text(k, "attribute name")?;
        check_text(v, "attribute value")?;
        if k.trim().is_empty() {
            return Err(VaultError::Invalid("an attribute needs a name".into()));
        }
    }
    Ok(())
}

fn attributes_of(entry: &Entry) -> BTreeMap<String, String> {
    entry
        .fields
        .iter()
        .filter(|(k, v)| {
            !HIDDEN.contains(&k.as_str()) && !v.is_protected() && !v.as_str().is_empty()
        })
        .map(|(k, v)| (k.clone(), v.as_str().to_string()))
        .collect()
}

fn item_of(entry: &Entry) -> Item {
    Item {
        id: entry.uuid,
        label: entry.field(TITLE).map_or("", Value::as_str).to_string(),
        attributes: attributes_of(entry),
        created: entry.times.created,
        modified: entry.times.modified,
    }
}

fn collection_of(group: &Group, label: String, default: bool) -> Collection {
    Collection {
        id: Some(group.uuid),
        label,
        default,
        created: group.times.created,
        modified: group.times.modified,
        items: group.entries.iter().map(item_of).collect(),
    }
}

fn exposed_groups(db: &Database, root: &Root) -> Option<(Uuid, Vec<Uuid>)> {
    let top = paths::find_group(&db.root, root.parts())?;
    let trash = trash_id(db);
    let children = top
        .groups
        .iter()
        .filter(|g| Some(g.uuid) != trash)
        .map(|g| g.uuid)
        .collect();
    Some((top.uuid, children))
}

fn collection_group(db: &Database, root: &Root, id: Uuid) -> Result<Uuid> {
    let (top, children) = exposed_groups(db, root).ok_or(VaultError::NoEntry)?;
    if id == top || children.contains(&id) {
        Ok(id)
    } else {
        Err(VaultError::NoEntry)
    }
}

fn exposed_entry(db: &Database, root: &Root, id: Uuid) -> Result<Uuid> {
    let (chain, _) = db.find_entry(id).ok_or(VaultError::NoEntry)?;
    let parent = chain.last().ok_or(VaultError::NoEntry)?;
    collection_group(db, root, parent.uuid)
}

fn store(entry: &mut Entry, payload: Payload) -> Result<()> {
    if payload.value.len() > crate::transport::MAX_SECRET_BYTES {
        return Err(too_long("secret"));
    }
    check_text(&payload.content_type, "content type")?;
    entry.remove_field(DATA);
    entry.remove_field(CONTENT_TYPE);
    let text = payload
        .content_type
        .starts_with(TEXT)
        .then(|| std::str::from_utf8(&payload.value).ok())
        .flatten();
    match text {
        Some(text) => {
            entry.set_field(PASSWORD, Value::Protected(Secret::new(text.to_string())));
            if payload.content_type != TEXT {
                entry.set_field(CONTENT_TYPE, Value::Plain(payload.content_type));
            }
        }
        None => {
            entry.set_field(PASSWORD, Value::Protected(Secret::default()));
            entry.set_field(
                DATA,
                Value::Protected(Secret::new(BASE64.encode(&payload.value))),
            );
            entry.set_field(CONTENT_TYPE, Value::Plain(payload.content_type));
        }
    }
    Ok(())
}

fn set_attributes(entry: &mut Entry, attributes: BTreeMap<String, String>) {
    entry
        .fields
        .retain(|(k, v)| HIDDEN.contains(&k.as_str()) || v.is_protected());
    for (k, v) in attributes {
        if HIDDEN.contains(&k.as_str()) {
            continue;
        }
        entry.set_field(k, Value::Plain(v));
    }
}

fn unique_name(parent: &Group, wanted: &str) -> String {
    let base = if wanted.trim().is_empty() {
        UNNAMED.to_string()
    } else {
        wanted.trim().to_string()
    };
    let mut name = base.clone();
    let mut n = 2;
    while parent.groups.iter().any(|g| g.name == name) {
        name = format!("{base} {n}");
        n += 1;
    }
    name
}

impl Session {
    pub fn fdo_collections(&self, root: &Root) -> Vec<Collection> {
        let db = self.database();
        let Some(top) = paths::find_group(&db.root, root.parts()) else {
            return vec![Collection {
                id: None,
                label: root.label().to_string(),
                default: true,
                created: 0,
                modified: 0,
                items: Vec::new(),
            }];
        };
        let trash = trash_id(db);
        let mut out = vec![collection_of(top, root.label().to_string(), true)];
        out.extend(
            top.groups
                .iter()
                .filter(|g| Some(g.uuid) != trash)
                .map(|g| collection_of(g, g.name.clone(), false)),
        );
        out
    }

    pub fn fdo_secret(&self, root: &Root, id: Uuid) -> Result<Payload> {
        let db = self.database();
        exposed_entry(db, root, id)?;
        let (_, entry) = db.find_entry(id).ok_or(VaultError::NoEntry)?;
        let content_type = entry
            .field(CONTENT_TYPE)
            .map_or(TEXT, Value::as_str)
            .to_string();
        let value = match entry.field(DATA) {
            Some(data) if !content_type.starts_with(TEXT) => Zeroizing::new(
                BASE64
                    .decode(data.as_str().trim().as_bytes())
                    .map_err(|_| VaultError::Invalid("the stored secret is not base64".into()))?,
            ),
            _ => Zeroizing::new(
                entry
                    .field(PASSWORD)
                    .map_or("", Value::as_str)
                    .as_bytes()
                    .to_vec(),
            ),
        };
        Ok(Payload {
            value,
            content_type,
        })
    }

    pub fn fdo_app_key(&mut self, root: &Root, app_id: &str, at: i64) -> Result<Payload> {
        check_text(app_id, "application id")?;
        let attributes: BTreeMap<String, String> = [
            ("app_id".to_string(), app_id.to_string()),
            ("xdg:schema".to_string(), APP_KEY_SCHEMA.to_string()),
        ]
        .into();
        let known = paths::find_group(&self.database().root, root.parts()).and_then(|top| {
            top.entries
                .iter()
                .find(|e| attributes_of(e) == attributes)
                .map(|e| e.uuid)
        });
        if let Some(id) = known {
            return self.fdo_secret(root, id);
        }
        let mut value = Zeroizing::new(vec![0u8; APP_KEY_BYTES]);
        getrandom::fill(value.as_mut_slice())
            .map_err(|e| VaultError::Invalid(format!("no randomness for the key: {e}")))?;
        let payload = Payload {
            value: value.clone(),
            content_type: APP_KEY_TYPE.to_string(),
        };
        let item = NewItem {
            label: format!("Application key for {app_id}"),
            attributes,
            payload,
            replace: false,
        };
        self.fdo_create_item(root, None, item, at)?;
        Ok(Payload {
            value,
            content_type: APP_KEY_TYPE.to_string(),
        })
    }

    pub fn fdo_create_item(
        &mut self,
        root: &Root,
        collection: Option<Uuid>,
        new: NewItem,
        at: i64,
    ) -> Result<Uuid> {
        check_text(&new.label, "label")?;
        check_attributes(&new.attributes)?;
        let db = self.database_mut();
        let group = match collection {
            Some(id) => collection_group(db, root, id)?,
            None => paths::ensure_group(&mut db.root, root.parts(), at)?,
        };
        let existing = new
            .replace
            .then(|| {
                db.group(group).and_then(|g| {
                    g.entries
                        .iter()
                        .find(|e| attributes_of(e) == new.attributes)
                        .map(|e| e.uuid)
                })
            })
            .flatten();
        if let Some(id) = existing {
            let entry = edit::snapshot(db, id)?;
            entry.set_field(TITLE, Value::Plain(new.label));
            store(entry, new.payload)?;
            entry.touch(at);
            return Ok(id);
        }
        let mut entry = Entry::new(at)?;
        let id = entry.uuid;
        entry.set_field(TITLE, Value::Plain(new.label));
        set_attributes(&mut entry, new.attributes);
        store(&mut entry, new.payload)?;
        db.group_mut(group)
            .ok_or(VaultError::NoEntry)?
            .entries
            .push(entry);
        Ok(id)
    }

    pub fn fdo_set_secret(
        &mut self,
        root: &Root,
        id: Uuid,
        payload: Payload,
        at: i64,
    ) -> Result<()> {
        let db = self.database_mut();
        exposed_entry(db, root, id)?;
        let entry = edit::snapshot(db, id)?;
        store(entry, payload)?;
        entry.touch(at);
        Ok(())
    }

    pub fn fdo_set_label(
        &mut self,
        root: &Root,
        id: Uuid,
        label: String,
        at: i64,
    ) -> Result<()> {
        check_text(&label, "label")?;
        let db = self.database_mut();
        exposed_entry(db, root, id)?;
        let entry = edit::snapshot(db, id)?;
        entry.set_field(TITLE, Value::Plain(label));
        entry.touch(at);
        Ok(())
    }

    pub fn fdo_set_attributes(
        &mut self,
        root: &Root,
        id: Uuid,
        attributes: BTreeMap<String, String>,
        at: i64,
    ) -> Result<()> {
        check_attributes(&attributes)?;
        let db = self.database_mut();
        exposed_entry(db, root, id)?;
        let entry = edit::snapshot(db, id)?;
        set_attributes(entry, attributes);
        entry.touch(at);
        Ok(())
    }

    pub fn fdo_delete_item(&mut self, root: &Root, id: Uuid, at: i64) -> Result<()> {
        let db = self.database_mut();
        exposed_entry(db, root, id)?;
        if db.recycle(id, at)? {
            Ok(())
        } else {
            Err(VaultError::NoEntry)
        }
    }

    pub fn fdo_create_collection(&mut self, root: &Root, label: &str, at: i64) -> Result<Uuid> {
        check_text(label, "label")?;
        let db = self.database_mut();
        let top = paths::ensure_group(&mut db.root, root.parts(), at)?;
        let parent = db.group_mut(top).ok_or(VaultError::NoEntry)?;
        let name = unique_name(parent, label);
        let group = Group::new(name, at)?;
        let id = group.uuid;
        parent.groups.push(group);
        Ok(id)
    }

    pub fn fdo_delete_collection(&mut self, root: &Root, id: Uuid, at: i64) -> Result<()> {
        let db = self.database_mut();
        let (top, _) = exposed_groups(db, root).ok_or(VaultError::NoEntry)?;
        if collection_group(db, root, id)? == top {
            return Err(VaultError::Invalid(
                "the default collection cannot be deleted".into(),
            ));
        }
        if db.recycle_group(id, at)? {
            Ok(())
        } else {
            Err(VaultError::NoEntry)
        }
    }

    pub fn fdo_set_collection_label(
        &mut self,
        root: &Root,
        id: Uuid,
        label: &str,
        at: i64,
    ) -> Result<()> {
        check_text(label, "label")?;
        let db = self.database_mut();
        let (top, _) = exposed_groups(db, root).ok_or(VaultError::NoEntry)?;
        if collection_group(db, root, id)? == top {
            return Err(VaultError::Invalid(
                "the default collection is named after its folder in Settings".into(),
            ));
        }
        let siblings = db
            .group(top)
            .is_some_and(|g| g.groups.iter().any(|c| c.name == label && c.uuid != id));
        if siblings || label.trim().is_empty() {
            return Err(VaultError::Invalid(format!(
                "a collection cannot be named {label:?} here"
            )));
        }
        let group = db.group_mut(id).ok_or(VaultError::NoEntry)?;
        group.name = label.to_string();
        group.times.modified = at;
        Ok(())
    }
}
