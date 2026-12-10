use std::collections::HashMap;
use std::sync::Arc;

use data_encoding::BASE64;
use zeroize::Zeroizing;

use crate::crypto::sha256;
use crate::error::Result;
use crate::inner::InnerStream;
use crate::model::{
    Binary, CustomData, CustomIcon, Database, DeletedObject, Entry, Group, MemoryProtection, Meta,
    Times, Unknown, Uuid, Value,
};
use crate::time;
use crate::xml::dom::{self, Node};

#[derive(Default)]
struct Pool {
    index: HashMap<([u8; 32], bool), usize>,
    list: Vec<Arc<Binary>>,
}

impl Pool {
    fn slot(&mut self, b: &Arc<Binary>) -> usize {
        let key = (sha256(&[&b.data]), b.protect);
        *self.index.entry(key).or_insert_with(|| {
            self.list.push(Arc::clone(b));
            self.list.len() - 1
        })
    }
}

pub(crate) struct Written {
    pub(crate) xml: Zeroizing<Vec<u8>>,
    pub(crate) binaries: Vec<Arc<Binary>>,
}

pub(crate) fn needs_41(db: &Database) -> bool {
    let data = |d: &CustomData| d.iter().any(|(_, i)| i.modified.is_some());
    let entry = |e: &Entry| !e.quality_check || e.previous_parent.is_some() || data(&e.custom_data);
    fn group(
        g: &Group,
        entry: &impl Fn(&Entry) -> bool,
        data: &impl Fn(&CustomData) -> bool,
    ) -> bool {
        !g.tags.is_empty()
            || g.previous_parent.is_some()
            || data(&g.custom_data)
            || g.entries
                .iter()
                .any(|e| entry(e) || e.history.iter().any(entry))
            || g.groups.iter().any(|c| group(c, entry, data))
    }
    data(&db.meta.custom_data)
        || db
            .meta
            .custom_icons
            .iter()
            .any(|i| !i.name.is_empty() || i.modified.is_some())
        || group(&db.root, &entry, &data)
}

pub(crate) fn write(
    db: &Database,
    version: (u16, u16),
    stream: &mut InnerStream,
) -> Result<Written> {
    let extended = version.1 >= 1;
    let mut pool = Pool::default();
    let mut doc = Node::new("KeePassFile");
    doc.push(meta(&db.meta, extended)?);
    let mut root = Node::new("Root");
    root.push(group(&db.root, &mut pool, extended)?);
    root.push(deleted(&db.deleted));
    doc.push(root);
    doc.apply_stream(stream)?;
    let mut xml =
        Zeroizing::new(b"<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n".to_vec());
    dom::serialize_into(&doc, &mut xml);
    Ok(Written {
        xml,
        binaries: pool.list,
    })
}

fn text(name: &str, value: impl Into<String>) -> Node {
    Node::with_text(name, value)
}

fn boolean(name: &str, v: bool) -> Node {
    text(name, if v { "True" } else { "False" })
}

fn tri(name: &str, v: Option<bool>) -> Node {
    match v {
        Some(v) => boolean(name, v),
        None => text(name, "null"),
    }
}

fn uuid(name: &str, v: Option<Uuid>) -> Node {
    text(name, v.unwrap_or_else(Uuid::nil).to_base64())
}

fn stamp(name: &str, v: i64) -> Node {
    text(name, time::encode(v))
}

fn unknown(parent: &mut Node, list: &[Unknown]) -> Result<()> {
    for u in list {
        parent.push(dom::parse(&u.0)?);
    }
    Ok(())
}

fn custom_data(d: &CustomData, extended: bool) -> Node {
    let mut n = Node::new("CustomData");
    for (k, i) in d {
        let mut item = Node::new("Item");
        item.push(text("Key", k.as_str()));
        item.push(text("Value", i.value.as_str()));
        if extended && let Some(m) = i.modified {
            item.push(stamp("LastModificationTime", m));
        }
        n.push(item);
    }
    n
}

fn times(t: &Times) -> Node {
    let mut n = Node::new("Times");
    n.push(stamp("CreationTime", t.created));
    n.push(stamp("LastModificationTime", t.modified));
    n.push(stamp("LastAccessTime", t.accessed));
    n.push(stamp("ExpiryTime", t.expiry));
    n.push(boolean("Expires", t.expires));
    n.push(text("UsageCount", t.usage_count.to_string()));
    n.push(stamp("LocationChanged", t.location_changed));
    n
}

fn memory_protection(p: &MemoryProtection) -> Node {
    let mut n = Node::new("MemoryProtection");
    n.push(boolean("ProtectTitle", p.title));
    n.push(boolean("ProtectUserName", p.username));
    n.push(boolean("ProtectPassword", p.password));
    n.push(boolean("ProtectURL", p.url));
    n.push(boolean("ProtectNotes", p.notes));
    n
}

fn custom_icons(icons: &[CustomIcon], extended: bool) -> Node {
    let mut n = Node::new("CustomIcons");
    for i in icons {
        let mut icon = Node::new("Icon");
        icon.push(text("UUID", i.uuid.to_base64()));
        icon.push(text("Data", BASE64.encode(&i.data)));
        if extended {
            if !i.name.is_empty() {
                icon.push(text("Name", i.name.as_str()));
            }
            if let Some(m) = i.modified {
                icon.push(stamp("LastModificationTime", m));
            }
        }
        n.push(icon);
    }
    n
}

fn meta(m: &Meta, extended: bool) -> Result<Node> {
    let mut n = Node::new("Meta");
    n.push(text("Generator", m.generator.as_str()));
    n.push(stamp("SettingsChanged", m.settings_changed));
    n.push(text("DatabaseName", m.name.as_str()));
    n.push(stamp("DatabaseNameChanged", m.name_changed));
    n.push(text("DatabaseDescription", m.description.as_str()));
    n.push(stamp("DatabaseDescriptionChanged", m.description_changed));
    n.push(text("DefaultUserName", m.default_username.as_str()));
    n.push(stamp("DefaultUserNameChanged", m.default_username_changed));
    n.push(text(
        "MaintenanceHistoryDays",
        m.maintenance_history_days.to_string(),
    ));
    n.push(text("Color", m.color.as_str()));
    n.push(stamp("MasterKeyChanged", m.master_key_changed));
    n.push(text(
        "MasterKeyChangeRec",
        m.master_key_change_rec.to_string(),
    ));
    n.push(text(
        "MasterKeyChangeForce",
        m.master_key_change_force.to_string(),
    ));
    n.push(boolean(
        "MasterKeyChangeForceOnce",
        m.master_key_change_force_once,
    ));
    n.push(memory_protection(&m.memory_protection));
    if !m.custom_icons.is_empty() {
        n.push(custom_icons(&m.custom_icons, extended));
    }
    n.push(boolean("RecycleBinEnabled", m.recycle_bin_enabled));
    n.push(uuid("RecycleBinUUID", m.recycle_bin));
    n.push(stamp("RecycleBinChanged", m.recycle_bin_changed));
    n.push(uuid("EntryTemplatesGroup", m.entry_templates_group));
    n.push(stamp(
        "EntryTemplatesGroupChanged",
        m.entry_templates_group_changed,
    ));
    n.push(text("HistoryMaxItems", m.history_max_items.to_string()));
    n.push(text("HistoryMaxSize", m.history_max_size.to_string()));
    n.push(uuid("LastSelectedGroup", m.last_selected_group));
    n.push(uuid("LastTopVisibleGroup", m.last_top_visible_group));
    n.push(custom_data(&m.custom_data, extended));
    unknown(&mut n, &m.unknown)?;
    Ok(n)
}

fn deleted(list: &[DeletedObject]) -> Node {
    let mut n = Node::new("DeletedObjects");
    for d in list {
        let mut o = Node::new("DeletedObject");
        o.push(text("UUID", d.uuid.to_base64()));
        o.push(stamp("DeletionTime", d.deleted));
        n.push(o);
    }
    n
}

fn group(g: &Group, pool: &mut Pool, extended: bool) -> Result<Node> {
    let mut n = Node::new("Group");
    n.push(text("UUID", g.uuid.to_base64()));
    n.push(text("Name", g.name.as_str()));
    n.push(text("Notes", g.notes.as_str()));
    n.push(text("IconID", g.icon.to_string()));
    if let Some(c) = g.custom_icon {
        n.push(text("CustomIconUUID", c.to_base64()));
    }
    n.push(times(&g.times));
    n.push(boolean("IsExpanded", g.expanded));
    n.push(text("DefaultAutoTypeSequence", g.default_sequence.as_str()));
    n.push(tri("EnableAutoType", g.enable_auto_type));
    n.push(tri("EnableSearching", g.enable_searching));
    n.push(uuid("LastTopVisibleEntry", g.last_top_visible_entry));
    if extended {
        if !g.tags.is_empty() {
            n.push(text("Tags", g.tags.join(";")));
        }
        if let Some(p) = g.previous_parent {
            n.push(text("PreviousParentGroup", p.to_base64()));
        }
    }
    if !g.custom_data.is_empty() {
        n.push(custom_data(&g.custom_data, extended));
    }
    for e in &g.entries {
        n.push(entry(e, pool, extended)?);
    }
    for c in &g.groups {
        n.push(group(c, pool, extended)?);
    }
    unknown(&mut n, &g.unknown)?;
    Ok(n)
}

fn entry(e: &Entry, pool: &mut Pool, extended: bool) -> Result<Node> {
    let mut n = Node::new("Entry");
    n.push(text("UUID", e.uuid.to_base64()));
    n.push(text("IconID", e.icon.to_string()));
    if let Some(c) = e.custom_icon {
        n.push(text("CustomIconUUID", c.to_base64()));
    }
    n.push(text("ForegroundColor", e.foreground.as_str()));
    n.push(text("BackgroundColor", e.background.as_str()));
    n.push(text("OverrideURL", e.override_url.as_str()));
    if extended && !e.quality_check {
        n.push(boolean("QualityCheck", false));
    }
    n.push(text("Tags", e.tags.join(";")));
    if extended && let Some(p) = e.previous_parent {
        n.push(text("PreviousParentGroup", p.to_base64()));
    }
    n.push(times(&e.times));
    for (k, v) in &e.fields {
        let mut s = Node::new("String");
        s.push(text("Key", k.as_str()));
        let mut value = Node::new("Value");
        match v {
            Value::Plain(p) => value.kids.push(dom::Kid::Text(p.clone())),
            Value::Protected(p) => {
                value.set_attr("Protected", "True");
                value.secret = Some(Zeroizing::new(p.expose().as_bytes().to_vec()));
            }
        }
        s.push(value);
        n.push(s);
    }
    for a in &e.attachments {
        let mut b = Node::new("Binary");
        b.push(text("Key", a.name.as_str()));
        let mut value = Node::new("Value");
        value.set_attr("Ref", &pool.slot(&a.binary).to_string());
        b.push(value);
        n.push(b);
    }
    n.push(auto_type(&e.auto_type));
    if !e.custom_data.is_empty() {
        n.push(custom_data(&e.custom_data, extended));
    }
    unknown(&mut n, &e.unknown)?;
    if !e.history.is_empty() {
        let mut h = Node::new("History");
        for old in &e.history {
            h.push(entry(old, pool, extended)?);
        }
        n.push(h);
    }
    Ok(n)
}

fn auto_type(a: &crate::model::AutoType) -> Node {
    let mut n = Node::new("AutoType");
    n.push(boolean("Enabled", a.enabled));
    n.push(text("DataTransferObfuscation", a.obfuscation.to_string()));
    if !a.default_sequence.is_empty() {
        n.push(text("DefaultSequence", a.default_sequence.as_str()));
    }
    for assoc in &a.associations {
        let mut x = Node::new("Association");
        x.push(text("Window", assoc.window.as_str()));
        x.push(text("KeystrokeSequence", assoc.sequence.as_str()));
        n.push(x);
    }
    n
}
