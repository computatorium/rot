use std::collections::HashMap;
use std::sync::Arc;

use data_encoding::BASE64;
use zeroize::Zeroizing;

use crate::crypto::sha256;
use crate::error::Result;
use crate::inner::InnerStream;
use crate::model::{
    AutoType, Binary, CustomData, CustomIcon, Database, DeletedObject, Entry, Group,
    MemoryProtection, Meta, Times, Unknown, Uuid, Value,
};
use crate::time;
use crate::xml::dom::{self, Node};

#[derive(Clone, Copy)]
struct Fmt {
    extended: bool,
    plain: bool,
}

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

fn document(db: &Database, f: Fmt, stream: Option<&mut InnerStream>) -> Result<Written> {
    let mut pool = Pool::default();
    let mut root = Node::new("Root");
    root.push(group(&db.root, &mut pool, f)?);
    root.push(deleted(&db.deleted, f));
    unknown(&mut root, &db.root_unknown)?;
    let mut doc = Node::new("KeePassFile");
    doc.push(meta(&db.meta, &pool, f)?);
    doc.push(root);
    unknown(&mut doc, &db.unknown)?;
    if let Some(stream) = stream {
        doc.apply_stream(stream)?;
    }
    let mut xml =
        Zeroizing::new(b"<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n".to_vec());
    dom::serialize_into(&doc, &mut xml);
    Ok(Written {
        xml,
        binaries: pool.list,
    })
}

pub(crate) fn write(
    db: &Database,
    version: (u16, u16),
    stream: &mut InnerStream,
) -> Result<Written> {
    let f = Fmt {
        extended: version.1 >= 1,
        plain: false,
    };
    document(db, f, Some(stream))
}

pub(crate) fn write_plain(db: &Database) -> Result<Zeroizing<Vec<u8>>> {
    let f = Fmt {
        extended: true,
        plain: true,
    };
    Ok(document(db, f, None)?.xml)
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

fn stamp(f: Fmt, name: &str, v: i64) -> Node {
    text(
        name,
        if f.plain {
            time::iso(v)
        } else {
            time::encode(v)
        },
    )
}

fn unknown(parent: &mut Node, list: &[Unknown]) -> Result<()> {
    for u in list {
        parent.push(dom::parse(&u.0)?);
    }
    Ok(())
}

fn custom_data(d: &CustomData, f: Fmt) -> Node {
    let mut n = Node::new("CustomData");
    for (k, i) in d {
        let mut item = Node::new("Item");
        item.push(text("Key", k.as_str()));
        item.push(text("Value", i.value.as_str()));
        if f.extended
            && let Some(m) = i.modified
        {
            item.push(stamp(f, "LastModificationTime", m));
        }
        n.push(item);
    }
    n
}

fn times(t: &Times, f: Fmt) -> Node {
    let mut n = Node::new("Times");
    n.push(stamp(f, "CreationTime", t.created));
    n.push(stamp(f, "LastModificationTime", t.modified));
    n.push(stamp(f, "LastAccessTime", t.accessed));
    n.push(stamp(f, "ExpiryTime", t.expiry));
    n.push(boolean("Expires", t.expires));
    n.push(text("UsageCount", t.usage_count.to_string()));
    n.push(stamp(f, "LocationChanged", t.location_changed));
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

fn custom_icons(icons: &[CustomIcon], f: Fmt) -> Node {
    let mut n = Node::new("CustomIcons");
    for i in icons {
        let mut icon = Node::new("Icon");
        icon.push(text("UUID", i.uuid.to_base64()));
        icon.push(text("Data", BASE64.encode(&i.data)));
        if f.extended {
            if !i.name.is_empty() {
                icon.push(text("Name", i.name.as_str()));
            }
            if let Some(m) = i.modified {
                icon.push(stamp(f, "LastModificationTime", m));
            }
        }
        n.push(icon);
    }
    n
}

fn binaries(pool: &Pool) -> Node {
    let mut n = Node::new("Binaries");
    for (id, b) in pool.list.iter().enumerate() {
        let mut node = Node::with_text("Binary", BASE64.encode(&b.data));
        node.set_attr("ID", &id.to_string());
        node.set_attr("Compressed", "False");
        n.push(node);
    }
    n
}

fn meta(m: &Meta, pool: &Pool, f: Fmt) -> Result<Node> {
    let mut n = Node::new("Meta");
    n.push(text("Generator", m.generator.as_str()));
    n.push(stamp(f, "SettingsChanged", m.settings_changed));
    n.push(text("DatabaseName", m.name.as_str()));
    n.push(stamp(f, "DatabaseNameChanged", m.name_changed));
    n.push(text("DatabaseDescription", m.description.as_str()));
    n.push(stamp(
        f,
        "DatabaseDescriptionChanged",
        m.description_changed,
    ));
    n.push(text("DefaultUserName", m.default_username.as_str()));
    n.push(stamp(
        f,
        "DefaultUserNameChanged",
        m.default_username_changed,
    ));
    n.push(text(
        "MaintenanceHistoryDays",
        m.maintenance_history_days.to_string(),
    ));
    n.push(text("Color", m.color.as_str()));
    n.push(stamp(f, "MasterKeyChanged", m.master_key_changed));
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
        n.push(custom_icons(&m.custom_icons, f));
    }
    n.push(boolean("RecycleBinEnabled", m.recycle_bin_enabled));
    n.push(uuid("RecycleBinUUID", m.recycle_bin));
    n.push(stamp(f, "RecycleBinChanged", m.recycle_bin_changed));
    n.push(uuid("EntryTemplatesGroup", m.entry_templates_group));
    n.push(stamp(
        f,
        "EntryTemplatesGroupChanged",
        m.entry_templates_group_changed,
    ));
    n.push(text("HistoryMaxItems", m.history_max_items.to_string()));
    n.push(text("HistoryMaxSize", m.history_max_size.to_string()));
    n.push(uuid("LastSelectedGroup", m.last_selected_group));
    n.push(uuid("LastTopVisibleGroup", m.last_top_visible_group));
    if f.plain {
        n.push(binaries(pool));
    }
    n.push(custom_data(&m.custom_data, f));
    unknown(&mut n, &m.unknown)?;
    Ok(n)
}

fn deleted(list: &[DeletedObject], f: Fmt) -> Node {
    let mut n = Node::new("DeletedObjects");
    for d in list {
        let mut o = Node::new("DeletedObject");
        o.push(text("UUID", d.uuid.to_base64()));
        o.push(stamp(f, "DeletionTime", d.deleted));
        n.push(o);
    }
    n
}

fn group(g: &Group, pool: &mut Pool, f: Fmt) -> Result<Node> {
    let mut n = Node::new("Group");
    n.push(text("UUID", g.uuid.to_base64()));
    n.push(text("Name", g.name.as_str()));
    n.push(text("Notes", g.notes.as_str()));
    n.push(text("IconID", g.icon.to_string()));
    if let Some(c) = g.custom_icon {
        n.push(text("CustomIconUUID", c.to_base64()));
    }
    n.push(times(&g.times, f));
    n.push(boolean("IsExpanded", g.expanded));
    n.push(text("DefaultAutoTypeSequence", g.default_sequence.as_str()));
    n.push(tri("EnableAutoType", g.enable_auto_type));
    n.push(tri("EnableSearching", g.enable_searching));
    n.push(uuid("LastTopVisibleEntry", g.last_top_visible_entry));
    if f.extended {
        if !g.tags.is_empty() {
            n.push(text("Tags", g.tags.join(";")));
        }
        if let Some(p) = g.previous_parent {
            n.push(text("PreviousParentGroup", p.to_base64()));
        }
    }
    if !g.custom_data.is_empty() {
        n.push(custom_data(&g.custom_data, f));
    }
    for e in &g.entries {
        n.push(entry(e, pool, f)?);
    }
    for c in &g.groups {
        n.push(group(c, pool, f)?);
    }
    unknown(&mut n, &g.unknown)?;
    Ok(n)
}

fn entry(e: &Entry, pool: &mut Pool, f: Fmt) -> Result<Node> {
    let mut n = Node::new("Entry");
    n.push(text("UUID", e.uuid.to_base64()));
    n.push(text("IconID", e.icon.to_string()));
    if let Some(c) = e.custom_icon {
        n.push(text("CustomIconUUID", c.to_base64()));
    }
    n.push(text("ForegroundColor", e.foreground.as_str()));
    n.push(text("BackgroundColor", e.background.as_str()));
    n.push(text("OverrideURL", e.override_url.as_str()));
    if f.extended && !e.quality_check {
        n.push(boolean("QualityCheck", false));
    }
    n.push(text("Tags", e.tags.join(";")));
    if f.extended
        && let Some(p) = e.previous_parent
    {
        n.push(text("PreviousParentGroup", p.to_base64()));
    }
    n.push(times(&e.times, f));
    for (k, v) in &e.fields {
        let mut s = Node::new("String");
        s.push(text("Key", k.as_str()));
        let mut value = Node::new("Value");
        match v {
            Value::Plain(p) => value.kids.push(dom::Kid::Text(Zeroizing::new(p.clone()))),
            Value::Protected(p) => {
                let attr = if f.plain {
                    "ProtectInMemory"
                } else {
                    "Protected"
                };
                value.set_attr(attr, "True");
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
        n.push(custom_data(&e.custom_data, f));
    }
    unknown(&mut n, &e.unknown)?;
    if !e.history.is_empty() {
        let mut h = Node::new("History");
        for old in &e.history {
            h.push(entry(old, pool, f)?);
        }
        n.push(h);
    }
    Ok(n)
}

fn auto_type(a: &AutoType) -> Node {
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
