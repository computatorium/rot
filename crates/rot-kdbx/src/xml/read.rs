use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use data_encoding::BASE64;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::inner::InnerStream;
use crate::limits::Budget;
use crate::model::{
    Association, Attachment, AutoType, Binary, CustomData, CustomIcon, CustomItem, DeletedObject,
    Entry, Group, MemoryProtection, Meta, Times, Unknown, Uuid, Value,
};
use crate::time;
use crate::xml::dom::{self, Node};

type Pool = HashMap<usize, Arc<Binary>>;

pub(crate) struct Parsed {
    pub(crate) meta: Meta,
    pub(crate) root: Group,
    pub(crate) deleted: Vec<DeletedObject>,
    pub(crate) header_hash: Option<Vec<u8>>,
    pub(crate) unknown: Vec<Unknown>,
    pub(crate) root_unknown: Vec<Unknown>,
}

pub(crate) fn read(
    xml: &[u8],
    stream: Option<&mut InnerStream>,
    binaries: Option<&[Arc<Binary>]>,
) -> Result<Parsed> {
    let mut doc = dom::parse(xml)?;
    if doc.name != "KeePassFile" {
        return Err(Error::Corrupt("not a KeePassFile document"));
    }
    if let Some(stream) = stream {
        doc.apply_stream(stream)?;
    }
    let meta_node = doc.first("Meta");
    let pool: Pool = match binaries {
        Some(list) => list.iter().cloned().enumerate().collect(),
        None => meta_node
            .map(meta_binaries)
            .transpose()?
            .unwrap_or_default(),
    };
    let header_hash = meta_node
        .and_then(|m| m.child_text("HeaderHash"))
        .and_then(|h| BASE64.decode(h.trim().as_bytes()).ok())
        .filter(|h| !h.is_empty());
    let meta = meta_node.map(meta).unwrap_or_else(|| Meta::new("", 0));
    let root_node = doc.first("Root").ok_or(Error::Corrupt("missing Root"))?;
    let group_node = root_node
        .first("Group")
        .ok_or(Error::Corrupt("missing root group"))?;
    let deleted = root_node
        .first("DeletedObjects")
        .map(deleted_objects)
        .unwrap_or_default();
    let others = |n: &Node, known: &[&str]| -> Vec<Unknown> {
        n.elements()
            .filter(|c| !known.contains(&c.name.as_str()))
            .map(unknown)
            .collect()
    };
    Ok(Parsed {
        meta,
        root: group(group_node, &pool)?,
        deleted,
        header_hash,
        unknown: others(&doc, &["Meta", "Root"]),
        root_unknown: others(root_node, &["Group", "DeletedObjects"]),
    })
}

fn meta_binaries(n: &Node) -> Result<Pool> {
    const WHAT: &str = "the attachments";
    let mut pool = Pool::new();
    let mut budget = Budget::payload();
    let Some(list) = n.first("Binaries") else {
        return Ok(pool);
    };
    for b in list.elements().filter(|b| b.name == "Binary") {
        let id: usize = b
            .attr("ID")
            .and_then(|i| i.trim().parse().ok())
            .ok_or(Error::Corrupt("binary id"))?;
        let raw = match b.secret_bytes() {
            Some(s) => Zeroizing::new(s.to_vec()),
            None => {
                let text = b.text();
                let mut packed = Zeroizing::new(String::with_capacity(text.len()));
                packed.extend(text.split_whitespace());
                Zeroizing::new(
                    BASE64
                        .decode(packed.as_bytes())
                        .map_err(|_| Error::Corrupt("binary encoding"))?,
                )
            }
        };
        let data = if b
            .attr("Compressed")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            crate::gunzip(&raw, budget.left(), WHAT)?
        } else {
            raw
        };
        budget.spend(data.len(), WHAT)?;
        pool.insert(
            id,
            Arc::new(Binary {
                data,
                protect: b.is_protected(),
            }),
        );
    }
    Ok(pool)
}

fn flag(n: &Node) -> bool {
    n.text().trim().eq_ignore_ascii_case("true")
}

fn tri(n: &Node) -> Option<bool> {
    match n.text().trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn num<T: FromStr + Default>(n: &Node) -> T {
    n.text().trim().parse().unwrap_or_default()
}

fn stamp(n: &Node) -> i64 {
    time::decode(&n.text()).unwrap_or(0)
}

fn uuid(n: &Node) -> Option<Uuid> {
    Uuid::from_base64(&n.text()).filter(|u| !u.is_nil())
}

fn owned(mut text: Zeroizing<String>) -> String {
    std::mem::take(&mut *text)
}

fn unknown(n: &Node) -> Unknown {
    Unknown(dom::serialize(n))
}

fn tags(text: &str) -> Vec<String> {
    text.split([';', ','])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn times(n: &Node) -> Times {
    let mut t = Times::default();
    for c in n.elements() {
        match c.name.as_str() {
            "CreationTime" => t.created = stamp(c),
            "LastModificationTime" => t.modified = stamp(c),
            "LastAccessTime" => t.accessed = stamp(c),
            "ExpiryTime" => t.expiry = stamp(c),
            "Expires" => t.expires = flag(c),
            "UsageCount" => t.usage_count = num(c),
            "LocationChanged" => t.location_changed = stamp(c),
            _ => {}
        }
    }
    t
}

fn custom_data(n: &Node) -> CustomData {
    n.elements()
        .filter(|i| i.name == "Item")
        .map(|i| {
            (
                i.child_text("Key").map(owned).unwrap_or_default(),
                CustomItem {
                    value: i.child_text("Value").map(owned).unwrap_or_default().into(),
                    modified: i
                        .child_text("LastModificationTime")
                        .and_then(|t| time::decode(&t)),
                },
            )
        })
        .collect()
}

fn deleted_objects(n: &Node) -> Vec<DeletedObject> {
    n.elements()
        .filter(|d| d.name == "DeletedObject")
        .filter_map(|d| {
            Some(DeletedObject {
                uuid: Uuid::from_base64(&d.child_text("UUID")?)?,
                deleted: d
                    .child_text("DeletionTime")
                    .and_then(|t| time::decode(&t))
                    .unwrap_or(0),
            })
        })
        .collect()
}

fn meta(n: &Node) -> Meta {
    let mut m = Meta::new("", 0);
    for c in n.elements() {
        match c.name.as_str() {
            "Generator" => m.generator = owned(c.text()),
            "SettingsChanged" => m.settings_changed = stamp(c),
            "DatabaseName" => m.name = owned(c.text()),
            "DatabaseNameChanged" => m.name_changed = stamp(c),
            "DatabaseDescription" => m.description = owned(c.text()),
            "DatabaseDescriptionChanged" => m.description_changed = stamp(c),
            "DefaultUserName" => m.default_username = owned(c.text()),
            "DefaultUserNameChanged" => m.default_username_changed = stamp(c),
            "MaintenanceHistoryDays" => m.maintenance_history_days = num(c),
            "Color" => m.color = owned(c.text()),
            "MasterKeyChanged" => m.master_key_changed = stamp(c),
            "MasterKeyChangeRec" => m.master_key_change_rec = num(c),
            "MasterKeyChangeForce" => m.master_key_change_force = num(c),
            "MasterKeyChangeForceOnce" => m.master_key_change_force_once = flag(c),
            "MemoryProtection" => m.memory_protection = memory_protection(c),
            "CustomIcons" => m.custom_icons = custom_icons(c),
            "RecycleBinEnabled" => m.recycle_bin_enabled = flag(c),
            "RecycleBinUUID" => m.recycle_bin = uuid(c),
            "RecycleBinChanged" => m.recycle_bin_changed = stamp(c),
            "EntryTemplatesGroup" => m.entry_templates_group = uuid(c),
            "EntryTemplatesGroupChanged" => m.entry_templates_group_changed = stamp(c),
            "HistoryMaxItems" => m.history_max_items = num(c),
            "HistoryMaxSize" => m.history_max_size = num(c),
            "LastSelectedGroup" => m.last_selected_group = uuid(c),
            "LastTopVisibleGroup" => m.last_top_visible_group = uuid(c),
            "CustomData" => m.custom_data = custom_data(c),
            "HeaderHash" | "Binaries" => {}
            _ => m.unknown.push(unknown(c)),
        }
    }
    m
}

fn memory_protection(n: &Node) -> MemoryProtection {
    let mut p = MemoryProtection {
        title: false,
        username: false,
        password: false,
        url: false,
        notes: false,
    };
    for c in n.elements() {
        match c.name.as_str() {
            "ProtectTitle" => p.title = flag(c),
            "ProtectUserName" => p.username = flag(c),
            "ProtectPassword" => p.password = flag(c),
            "ProtectURL" => p.url = flag(c),
            "ProtectNotes" => p.notes = flag(c),
            _ => {}
        }
    }
    p
}

fn custom_icons(n: &Node) -> Vec<CustomIcon> {
    n.elements()
        .filter(|i| i.name == "Icon")
        .filter_map(|i| {
            Some(CustomIcon {
                uuid: Uuid::from_base64(&i.child_text("UUID")?)?,
                data: BASE64
                    .decode(i.child_text("Data")?.trim().as_bytes())
                    .ok()?,
                name: i.child_text("Name").map(owned).unwrap_or_default(),
                modified: i
                    .child_text("LastModificationTime")
                    .and_then(|t| time::decode(&t)),
            })
        })
        .collect()
}

fn group(n: &Node, binaries: &Pool) -> Result<Group> {
    let mut g = Group::new("", 0)?;
    g.uuid = Uuid::nil();
    g.times = Times::default();
    g.expanded = true;
    g.icon = 0;
    for c in n.elements() {
        match c.name.as_str() {
            "UUID" => g.uuid = Uuid::from_base64(&c.text()).ok_or(Error::Corrupt("group uuid"))?,
            "Name" => g.name = owned(c.text()),
            "Notes" => g.notes = owned(c.text()),
            "IconID" => g.icon = num(c),
            "CustomIconUUID" => g.custom_icon = uuid(c),
            "Times" => g.times = times(c),
            "IsExpanded" => g.expanded = flag(c),
            "DefaultAutoTypeSequence" => g.default_sequence = owned(c.text()),
            "EnableAutoType" => g.enable_auto_type = tri(c),
            "EnableSearching" => g.enable_searching = tri(c),
            "LastTopVisibleEntry" => g.last_top_visible_entry = uuid(c),
            "Tags" => g.tags = tags(&c.text()),
            "PreviousParentGroup" => g.previous_parent = uuid(c),
            "CustomData" => g.custom_data = custom_data(c),
            "Entry" => g.entries.push(entry(c, binaries)?),
            "Group" => g.groups.push(group(c, binaries)?),
            _ => g.unknown.push(unknown(c)),
        }
    }
    Ok(g)
}

fn value(n: Option<&Node>) -> Result<Value> {
    let Some(n) = n else {
        return Ok(Value::Plain(String::new()));
    };
    let in_memory = n
        .attr("ProtectInMemory")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if n.is_protected() || in_memory {
        let bytes = match n.secret_bytes() {
            Some(b) => b.to_vec(),
            None => owned(n.text()).into_bytes(),
        };
        return Secret::from_utf8(bytes)
            .map(Value::Protected)
            .ok_or(Error::Corrupt("protected value is not text"));
    }
    Ok(Value::Plain(owned(n.text())))
}

fn entry(n: &Node, binaries: &Pool) -> Result<Entry> {
    let mut e = Entry::new(0)?;
    e.uuid = Uuid::nil();
    e.times = Times::default();
    for c in n.elements() {
        match c.name.as_str() {
            "UUID" => e.uuid = Uuid::from_base64(&c.text()).ok_or(Error::Corrupt("entry uuid"))?,
            "IconID" => e.icon = num(c),
            "CustomIconUUID" => e.custom_icon = uuid(c),
            "ForegroundColor" => e.foreground = owned(c.text()),
            "BackgroundColor" => e.background = owned(c.text()),
            "OverrideURL" => e.override_url = owned(c.text()),
            "QualityCheck" => e.quality_check = flag(c),
            "Tags" => e.tags = tags(&c.text()),
            "PreviousParentGroup" => e.previous_parent = uuid(c),
            "Times" => e.times = times(c),
            "String" => {
                let key = c.child_text("Key").map(owned).unwrap_or_default();
                e.fields.push((key, value(c.first("Value"))?));
            }
            "Binary" => {
                let name = c.child_text("Key").map(owned).unwrap_or_default();
                let index: usize = c
                    .first("Value")
                    .and_then(|v| v.attr("Ref"))
                    .and_then(|r| r.trim().parse().ok())
                    .ok_or(Error::Corrupt("binary reference"))?;
                let binary = binaries
                    .get(&index)
                    .ok_or(Error::Corrupt("binary reference out of range"))?;
                e.attachments.push(Attachment {
                    name,
                    binary: Arc::clone(binary),
                });
            }
            "AutoType" => e.auto_type = auto_type(c),
            "CustomData" => e.custom_data = custom_data(c),
            "History" => {
                for h in c.elements().filter(|h| h.name == "Entry") {
                    e.history.push(entry(h, binaries)?);
                }
            }
            _ => e.unknown.push(unknown(c)),
        }
    }
    Ok(e)
}

fn auto_type(n: &Node) -> AutoType {
    let mut a = AutoType::default();
    for c in n.elements() {
        match c.name.as_str() {
            "Enabled" => a.enabled = flag(c),
            "DataTransferObfuscation" => a.obfuscation = num(c),
            "DefaultSequence" => a.default_sequence = owned(c.text()),
            "Association" => a.associations.push(Association {
                window: c.child_text("Window").map(owned).unwrap_or_default(),
                sequence: c
                    .child_text("KeystrokeSequence")
                    .map(owned)
                    .unwrap_or_default(),
            }),
            _ => {}
        }
    }
    a
}
