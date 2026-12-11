use std::fmt;
use std::sync::Arc;

use rot_sys::secret::Secret;
use zeroize::{Zeroize, Zeroizing};

use crate::cipher::Cipher;
use crate::error::Result;
use crate::kdf::Kdf;
pub use crate::uuid::Uuid;
pub use crate::vdict::VariantDict;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    pub created: i64,
    pub modified: i64,
    pub accessed: i64,
    pub expiry: i64,
    pub expires: bool,
    pub usage_count: u64,
    pub location_changed: i64,
}

impl Times {
    pub fn at(now: i64) -> Times {
        Times {
            created: now,
            modified: now,
            accessed: now,
            expiry: now,
            expires: false,
            usage_count: 0,
            location_changed: now,
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Value {
    Plain(String),
    Protected(Secret),
}

impl Value {
    pub fn as_str(&self) -> &str {
        match self {
            Value::Plain(s) => s,
            Value::Protected(s) => s.expose(),
        }
    }

    pub fn is_protected(&self) -> bool {
        matches!(self, Value::Protected(_))
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        if let Value::Plain(s) = self {
            s.zeroize();
        }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Plain(s) => write!(f, "Plain({s:?})"),
            Value::Protected(_) => f.write_str("Protected(<redacted>)"),
        }
    }
}

pub struct Binary {
    pub data: Zeroizing<Vec<u8>>,
    pub protect: bool,
}

impl fmt::Debug for Binary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Binary({} bytes)", self.data.len())
    }
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub binary: Arc<Binary>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Association {
    pub window: String,
    pub sequence: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoType {
    pub enabled: bool,
    pub obfuscation: u32,
    pub default_sequence: String,
    pub associations: Vec<Association>,
}

impl Default for AutoType {
    fn default() -> Self {
        AutoType {
            enabled: true,
            obfuscation: 0,
            default_sequence: String::new(),
            associations: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomItem {
    pub value: zeroize::Zeroizing<String>,
    pub modified: Option<i64>,
}

pub type CustomData = Vec<(String, CustomItem)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unknown(pub Zeroizing<Vec<u8>>);

#[derive(Clone, Debug)]
pub struct Entry {
    pub uuid: Uuid,
    pub icon: u32,
    pub custom_icon: Option<Uuid>,
    pub foreground: String,
    pub background: String,
    pub override_url: String,
    pub quality_check: bool,
    pub tags: Vec<String>,
    pub previous_parent: Option<Uuid>,
    pub times: Times,
    pub fields: Vec<(String, Value)>,
    pub attachments: Vec<Attachment>,
    pub auto_type: AutoType,
    pub custom_data: CustomData,
    pub history: Vec<Entry>,
    pub unknown: Vec<Unknown>,
}

impl Entry {
    pub fn new(now: i64) -> Result<Entry> {
        Ok(Entry {
            uuid: Uuid::random()?,
            icon: 0,
            custom_icon: None,
            foreground: String::new(),
            background: String::new(),
            override_url: String::new(),
            quality_check: true,
            tags: Vec::new(),
            previous_parent: None,
            times: Times::at(now),
            fields: Vec::new(),
            attachments: Vec::new(),
            auto_type: AutoType::default(),
            custom_data: Vec::new(),
            history: Vec::new(),
            unknown: Vec::new(),
        })
    }

    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn set_field(&mut self, name: impl Into<String>, value: Value) {
        let name = name.into();
        match self.fields.iter_mut().find(|(k, _)| *k == name) {
            Some((_, v)) => *v = value,
            None => self.fields.push((name, value)),
        }
    }

    pub fn remove_field(&mut self, name: &str) -> Option<Value> {
        let at = self.fields.iter().position(|(k, _)| k == name)?;
        Some(self.fields.remove(at).1)
    }

    pub fn snapshot_into_history(&mut self, max_items: i32, max_size: i64) {
        let mut snap = self.clone();
        snap.history.clear();
        self.history.push(snap);
        self.prune_history(max_items, max_size);
    }

    pub fn prune_history(&mut self, max_items: i32, max_size: i64) {
        self.history.sort_by_key(|h| h.times.modified);
        if let Ok(max) = usize::try_from(max_items)
            && self.history.len() > max
        {
            let excess = self.history.len() - max;
            self.history.drain(..excess);
        }
        if let Ok(limit) = usize::try_from(max_size) {
            let mut total: usize = self.history.iter().map(Entry::size).sum();
            while total > limit && !self.history.is_empty() {
                let gone = self.history.remove(0);
                total = total.saturating_sub(gone.size());
            }
        }
    }

    pub fn size(&self) -> usize {
        let fields: usize = self
            .fields
            .iter()
            .map(|(k, v)| k.len() + v.as_str().len())
            .sum();
        let files: usize = self
            .attachments
            .iter()
            .map(|a| a.name.len() + a.binary.data.len())
            .sum();
        let data: usize = self
            .custom_data
            .iter()
            .map(|(k, v)| k.len() + v.value.len())
            .sum();
        fields + files + data + self.tags.iter().map(String::len).sum::<usize>()
    }

    pub fn touch(&mut self, now: i64) {
        self.times.modified = now;
        self.times.accessed = now;
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub uuid: Uuid,
    pub name: String,
    pub notes: String,
    pub icon: u32,
    pub custom_icon: Option<Uuid>,
    pub times: Times,
    pub expanded: bool,
    pub default_sequence: String,
    pub enable_auto_type: Option<bool>,
    pub enable_searching: Option<bool>,
    pub last_top_visible_entry: Option<Uuid>,
    pub tags: Vec<String>,
    pub previous_parent: Option<Uuid>,
    pub custom_data: CustomData,
    pub groups: Vec<Group>,
    pub entries: Vec<Entry>,
    pub unknown: Vec<Unknown>,
}

impl Group {
    pub fn new(name: impl Into<String>, now: i64) -> Result<Group> {
        Ok(Group {
            uuid: Uuid::random()?,
            name: name.into(),
            notes: String::new(),
            icon: 48,
            custom_icon: None,
            times: Times::at(now),
            expanded: true,
            default_sequence: String::new(),
            enable_auto_type: None,
            enable_searching: None,
            last_top_visible_entry: None,
            tags: Vec::new(),
            previous_parent: None,
            custom_data: Vec::new(),
            groups: Vec::new(),
            entries: Vec::new(),
            unknown: Vec::new(),
        })
    }

    pub fn find_group(&self, uuid: Uuid) -> Option<&Group> {
        if self.uuid == uuid {
            return Some(self);
        }
        self.groups.iter().find_map(|g| g.find_group(uuid))
    }

    pub fn find_group_mut(&mut self, uuid: Uuid) -> Option<&mut Group> {
        if self.uuid == uuid {
            return Some(self);
        }
        self.groups.iter_mut().find_map(|g| g.find_group_mut(uuid))
    }

    fn find_entry<'a>(&'a self, uuid: Uuid, chain: &mut Vec<&'a Group>) -> Option<&'a Entry> {
        chain.push(self);
        if let Some(e) = self.entries.iter().find(|e| e.uuid == uuid) {
            return Some(e);
        }
        for g in &self.groups {
            if let Some(e) = g.find_entry(uuid, chain) {
                return Some(e);
            }
        }
        chain.pop();
        None
    }

    pub(crate) fn find_entry_mut(&mut self, uuid: Uuid) -> Option<&mut Entry> {
        if let Some(at) = self.entries.iter().position(|e| e.uuid == uuid) {
            return self.entries.get_mut(at);
        }
        self.groups.iter_mut().find_map(|g| g.find_entry_mut(uuid))
    }

    pub(crate) fn take_entry(&mut self, uuid: Uuid) -> Option<(Uuid, Entry)> {
        if let Some(at) = self.entries.iter().position(|e| e.uuid == uuid) {
            return Some((self.uuid, self.entries.remove(at)));
        }
        self.groups.iter_mut().find_map(|g| g.take_entry(uuid))
    }

    fn walk<'a>(&'a self, chain: &mut Vec<&'a Group>, f: &mut impl FnMut(&[&'a Group], &'a Entry)) {
        chain.push(self);
        for e in &self.entries {
            f(chain, e);
        }
        for g in &self.groups {
            g.walk(chain, f);
        }
        chain.pop();
    }

    pub(crate) fn take_group(&mut self, uuid: Uuid) -> Option<(Uuid, Group)> {
        if let Some(at) = self.groups.iter().position(|g| g.uuid == uuid) {
            return Some((self.uuid, self.groups.remove(at)));
        }
        self.groups.iter_mut().find_map(|g| g.take_group(uuid))
    }

    fn record_deleted(&self, out: &mut Vec<DeletedObject>, now: i64) {
        for e in &self.entries {
            out.push(DeletedObject {
                uuid: e.uuid,
                deleted: now,
            });
        }
        for g in &self.groups {
            g.record_deleted(out, now);
        }
        out.push(DeletedObject {
            uuid: self.uuid,
            deleted: now,
        });
    }

    pub fn contains_group(&self, uuid: Uuid) -> bool {
        self.find_group(uuid).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryProtection {
    pub title: bool,
    pub username: bool,
    pub password: bool,
    pub url: bool,
    pub notes: bool,
}

impl Default for MemoryProtection {
    fn default() -> Self {
        MemoryProtection {
            title: false,
            username: false,
            password: true,
            url: false,
            notes: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomIcon {
    pub uuid: Uuid,
    pub data: Vec<u8>,
    pub name: String,
    pub modified: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeletedObject {
    pub uuid: Uuid,
    pub deleted: i64,
}

#[derive(Clone, Debug)]
pub struct Meta {
    pub generator: String,
    pub settings_changed: i64,
    pub name: String,
    pub name_changed: i64,
    pub description: String,
    pub description_changed: i64,
    pub default_username: String,
    pub default_username_changed: i64,
    pub maintenance_history_days: u32,
    pub color: String,
    pub master_key_changed: i64,
    pub master_key_change_rec: i64,
    pub master_key_change_force: i64,
    pub master_key_change_force_once: bool,
    pub memory_protection: MemoryProtection,
    pub custom_icons: Vec<CustomIcon>,
    pub recycle_bin_enabled: bool,
    pub recycle_bin: Option<Uuid>,
    pub recycle_bin_changed: i64,
    pub entry_templates_group: Option<Uuid>,
    pub entry_templates_group_changed: i64,
    pub history_max_items: i32,
    pub history_max_size: i64,
    pub last_selected_group: Option<Uuid>,
    pub last_top_visible_group: Option<Uuid>,
    pub custom_data: CustomData,
    pub unknown: Vec<Unknown>,
}

impl Meta {
    pub fn new(name: impl Into<String>, now: i64) -> Meta {
        Meta {
            generator: "Rot".into(),
            settings_changed: now,
            name: name.into(),
            name_changed: now,
            description: String::new(),
            description_changed: now,
            default_username: String::new(),
            default_username_changed: now,
            maintenance_history_days: 365,
            color: String::new(),
            master_key_changed: now,
            master_key_change_rec: -1,
            master_key_change_force: -1,
            master_key_change_force_once: false,
            memory_protection: MemoryProtection::default(),
            custom_icons: Vec::new(),
            recycle_bin_enabled: true,
            recycle_bin: None,
            recycle_bin_changed: now,
            entry_templates_group: None,
            entry_templates_group_changed: now,
            history_max_items: 10,
            history_max_size: 6 * 1024 * 1024,
            last_selected_group: None,
            last_top_visible_group: None,
            custom_data: Vec::new(),
            unknown: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub cipher: Cipher,
    pub kdf: Kdf,
    pub compression: bool,
    pub public_custom_data: VariantDict,
}

#[derive(Clone, Debug)]
pub struct Database {
    pub meta: Meta,
    pub root: Group,
    pub deleted: Vec<DeletedObject>,
    pub settings: Settings,
    pub version: (u16, u16),
    pub unknown: Vec<Unknown>,
    pub root_unknown: Vec<Unknown>,
}

impl Database {
    pub fn new(name: &str, now: i64) -> Result<Database> {
        Ok(Database {
            meta: Meta::new(name, now),
            root: Group::new("Root", now)?,
            deleted: Vec::new(),
            settings: Settings {
                cipher: Cipher::ChaCha20,
                kdf: Kdf::default_argon2id()?,
                compression: true,
                public_custom_data: VariantDict::new(),
            },
            version: (4, 0),
            unknown: Vec::new(),
            root_unknown: Vec::new(),
        })
    }

    pub fn find_entry(&self, uuid: Uuid) -> Option<(Vec<&Group>, &Entry)> {
        let mut chain = Vec::new();
        let entry = self.root.find_entry(uuid, &mut chain)?;
        Some((chain, entry))
    }

    pub fn entry_mut(&mut self, uuid: Uuid) -> Option<&mut Entry> {
        self.root.find_entry_mut(uuid)
    }

    pub fn group_mut(&mut self, uuid: Uuid) -> Option<&mut Group> {
        self.root.find_group_mut(uuid)
    }

    pub fn group(&self, uuid: Uuid) -> Option<&Group> {
        self.root.find_group(uuid)
    }

    pub fn walk_entries<'a>(&'a self, f: &mut impl FnMut(&[&'a Group], &'a Entry)) {
        self.root.walk(&mut Vec::new(), f);
    }

    pub fn move_entry(&mut self, uuid: Uuid, to_group: Uuid, now: i64) -> bool {
        if !self.root.contains_group(to_group) {
            return false;
        }
        let Some((from, mut entry)) = self.root.take_entry(uuid) else {
            return false;
        };
        if from != to_group {
            entry.previous_parent = Some(from);
            entry.times.location_changed = now;
        }
        match self.root.find_group_mut(to_group) {
            Some(g) => {
                g.entries.push(entry);
                true
            }
            None => false,
        }
    }

    pub fn recycle_bin_group(&self) -> Option<&Group> {
        if !self.meta.recycle_bin_enabled {
            return None;
        }
        self.root.find_group(self.meta.recycle_bin?)
    }

    fn ensure_bin(&mut self, now: i64) -> Result<Uuid> {
        if let Some(g) = self.recycle_bin_group() {
            return Ok(g.uuid);
        }
        let mut g = Group::new("Recycle Bin", now)?;
        g.icon = 43;
        g.enable_auto_type = Some(false);
        g.enable_searching = Some(false);
        let id = g.uuid;
        self.root.groups.push(g);
        self.meta.recycle_bin = Some(id);
        self.meta.recycle_bin_changed = now;
        Ok(id)
    }

    fn in_bin(&self, uuid: Uuid) -> bool {
        self.recycle_bin_group()
            .is_some_and(|bin| bin.uuid != uuid && bin.contains_group(uuid))
    }

    pub fn recycle(&mut self, uuid: Uuid, now: i64) -> Result<bool> {
        let in_bin = self
            .recycle_bin_group()
            .is_some_and(|bin| bin.find_entry(uuid, &mut Vec::new()).is_some());
        if !self.meta.recycle_bin_enabled || in_bin {
            return Ok(self.delete_entry(uuid, now));
        }
        if self.find_entry(uuid).is_none() {
            return Ok(false);
        }
        let bin = self.ensure_bin(now)?;
        Ok(self.move_entry(uuid, bin, now))
    }

    pub fn move_group(&mut self, uuid: Uuid, to_group: Uuid, now: i64) -> bool {
        if uuid == self.root.uuid {
            return false;
        }
        let into_self = self.group(uuid).is_none_or(|g| g.contains_group(to_group));
        if into_self || !self.root.contains_group(to_group) {
            return false;
        }
        let Some((from, mut group)) = self.root.take_group(uuid) else {
            return false;
        };
        if from != to_group {
            group.previous_parent = Some(from);
            group.times.location_changed = now;
        }
        match self.root.find_group_mut(to_group) {
            Some(g) => {
                g.groups.push(group);
                true
            }
            None => false,
        }
    }

    pub fn recycle_group(&mut self, uuid: Uuid, now: i64) -> Result<bool> {
        let Some(group) = self.group(uuid) else {
            return Ok(false);
        };
        if uuid == self.root.uuid
            || self
                .recycle_bin_group()
                .is_some_and(|bin| group.contains_group(bin.uuid))
        {
            return Ok(false);
        }
        if !self.meta.recycle_bin_enabled || self.in_bin(uuid) {
            return Ok(self.delete_group(uuid, now));
        }
        let bin = self.ensure_bin(now)?;
        Ok(self.move_group(uuid, bin, now))
    }

    pub fn delete_entry(&mut self, uuid: Uuid, now: i64) -> bool {
        if self.root.take_entry(uuid).is_none() {
            return false;
        }
        self.deleted.push(DeletedObject { uuid, deleted: now });
        true
    }

    pub fn delete_group(&mut self, uuid: Uuid, now: i64) -> bool {
        if uuid == self.root.uuid {
            return false;
        }
        let Some((_, group)) = self.root.take_group(uuid) else {
            return false;
        };
        group.record_deleted(&mut self.deleted, now);
        if self
            .meta
            .recycle_bin
            .is_some_and(|bin| group.contains_group(bin))
        {
            self.meta.recycle_bin = None;
            self.meta.recycle_bin_changed = now;
        }
        true
    }

    pub fn restore(&mut self, uuid: Uuid, now: i64) -> bool {
        let entry = self
            .recycle_bin_group()
            .and_then(|bin| bin.find_entry(uuid, &mut Vec::new()))
            .map(|e| e.previous_parent);
        let group = self
            .in_bin(uuid)
            .then(|| self.group(uuid).map(|g| g.previous_parent))
            .flatten();
        let (previous, is_group) = match (entry, group) {
            (Some(p), _) => (p, false),
            (None, Some(p)) => (p, true),
            (None, None) => return false,
        };
        let target = previous
            .filter(|p| {
                !self.in_bin(*p)
                    && self.recycle_bin_group().is_none_or(|b| b.uuid != *p)
                    && self.root.contains_group(*p)
            })
            .unwrap_or(self.root.uuid);
        if is_group {
            self.move_group(uuid, target, now)
        } else {
            self.move_entry(uuid, target, now)
        }
    }
}
