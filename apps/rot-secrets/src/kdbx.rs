use std::collections::BTreeMap;
use std::path::Path;

use keepass::db::GroupRef;
use keepass::{Database, DatabaseKey};
use rot_desktop::secrets::SCHEMA_ATTRIBUTE;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::model::{GENERIC_SCHEMA, NOTES, URL, USERNAME};
use crate::service::NewItem;

const LIMIT: u64 = 256 << 20;
const GROUP: &str = "group";

struct Walk<'a> {
    collection: &'a str,
    bin: Option<keepass::db::GroupId>,
    out: Vec<NewItem>,
}

impl Walk<'_> {
    fn group(&mut self, g: GroupRef<'_>, path: &str) {
        if Some(g.id()) == self.bin {
            return;
        }
        for e in g.entries() {
            let title = e.get_title().unwrap_or_default().to_string();
            let user = e.get_username().unwrap_or_default().to_string();
            let address = e.get_url().unwrap_or_default().to_string();
            let notes = e
                .get(keepass::db::fields::NOTES)
                .unwrap_or_default()
                .to_string();
            let secret = Zeroizing::new(e.get_password().unwrap_or_default().to_string());
            if title.is_empty() && user.is_empty() && address.is_empty() && secret.is_empty() {
                continue;
            }
            let label = if !title.is_empty() {
                title
            } else if !address.is_empty() {
                address.clone()
            } else {
                user.clone()
            };
            let mut attributes = BTreeMap::new();
            attributes.insert(SCHEMA_ATTRIBUTE.to_string(), GENERIC_SCHEMA.to_string());
            for (k, v) in [
                (USERNAME, user),
                (URL, address),
                (NOTES, notes),
                (GROUP, path.to_string()),
            ] {
                if !v.is_empty() {
                    attributes.insert(k.to_string(), v);
                }
            }
            self.out.push(NewItem {
                collection: self.collection.to_string(),
                label,
                attributes,
                secret: Secret::new(secret.to_string()),
            });
        }
        for child in g.groups() {
            let name = child.name.clone();
            let next = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            self.group(child, &next);
        }
    }
}

pub fn read(
    path: &Path,
    password: &Zeroizing<String>,
    collection: &str,
) -> Result<Vec<NewItem>, String> {
    let bytes = rot_sys::fsutil::read_bytes_capped(path, LIMIT).map_err(|e| format!("{e:#}"))?;
    let key = DatabaseKey::new().with_password(password);
    let db = Database::parse(&bytes, key).map_err(|e| format!("{e}"))?;
    let mut walk = Walk {
        collection,
        bin: db.recycle_bin().map(|b| b.id()),
        out: Vec::new(),
    };
    walk.group(db.root(), "");
    if walk.out.is_empty() {
        return Err("The database has no entries.".into());
    }
    Ok(walk.out)
}
