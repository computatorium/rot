use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use rot_desktop::secrets::ItemInfo;
use rot_ui::{Cell, SortDir, TableModel};

pub const NOTES: &str = "rot:notes";
pub const GENERIC_SCHEMA: &str = "org.freedesktop.Secret.Generic";
pub const USERNAME: &str = "username";
pub const URL: &str = "url";

const USER_KEYS: [&str; 5] = ["username", "user", "login", "account", "UserName"];
const URL_KEYS: [&str; 4] = ["url", "URL", "uri", "server"];

pub fn key_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub collection: String,
    pub keyring: String,
    pub label: String,
    pub kind: String,
    pub username: String,
    pub url: String,
    pub attributes: BTreeMap<String, String>,
    pub created: i64,
    pub modified: i64,
}

fn first_of(attrs: &BTreeMap<String, String>, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|n| attrs.get(*n))
        .cloned()
        .unwrap_or_default()
}

pub fn kind_name(schema: Option<&str>) -> String {
    match schema {
        None | Some(GENERIC_SCHEMA) => "Password".into(),
        Some("org.gnome.keyring.NetworkPassword") => "Network password".into(),
        Some("org.gnome.keyring.Note") => "Note".into(),
        Some(s) if s.starts_with("chrome_libsecret") => "Chrome safe storage".into(),
        Some(other) => other
            .rsplit('.')
            .next()
            .unwrap_or(other)
            .replace('_', " "),
    }
}

impl Entry {
    pub fn new(info: ItemInfo, collection: &str, keyring: &str) -> Entry {
        let kind = kind_name(info.schema());
        let username = first_of(&info.attributes, &USER_KEYS);
        let url = first_of(&info.attributes, &URL_KEYS);
        Entry {
            path: info.path,
            collection: collection.to_string(),
            keyring: keyring.to_string(),
            label: info.label,
            kind,
            username,
            url,
            created: i64::try_from(info.created).unwrap_or(0),
            modified: i64::try_from(info.modified).unwrap_or(0),
            attributes: info.attributes.into_iter().collect(),
        }
    }

    pub fn matches(&self, needle: &str) -> bool {
        let n = needle.to_lowercase();
        let hit = |s: &str| s.to_lowercase().contains(&n);
        hit(&self.label)
            || hit(&self.keyring)
            || hit(&self.kind)
            || self
                .attributes
                .iter()
                .any(|(k, v)| k != NOTES && (hit(k) || hit(v)))
    }

    pub fn cells(&self) -> Vec<String> {
        vec![
            self.label.clone(),
            self.username.clone(),
            self.kind.clone(),
            self.keyring.clone(),
            rot_core::fmt::datetime(self.modified),
        ]
    }
}

pub fn sort_entries(v: &mut [Entry], column: usize, dir: SortDir) {
    v.sort_by(|a, b| {
        let o = match column {
            1 => a.username.to_lowercase().cmp(&b.username.to_lowercase()),
            2 => a.kind.cmp(&b.kind),
            3 => a.keyring.to_lowercase().cmp(&b.keyring.to_lowercase()),
            4 => a.modified.cmp(&b.modified),
            _ => a.label.to_lowercase().cmp(&b.label.to_lowercase()),
        }
        .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        match dir {
            SortDir::Asc => o,
            SortDir::Desc => o.reverse(),
        }
    });
}

pub fn set_rows(ui: &mut rot_ui::Ui, id: rot_ui::Id<rot_ui::Table<TextRows>>, rows: TextRows) {
    if let Some(t) = ui.get_mut(id) {
        t.update(|m| *m = rows);
    }
}

#[derive(Default)]
pub struct TextRows {
    pub rows: Vec<(u64, Vec<String>)>,
}

impl TextRows {
    pub fn keyed(rows: impl IntoIterator<Item = (String, Vec<String>)>) -> TextRows {
        TextRows {
            rows: rows.into_iter().map(|(k, c)| (key_of(&k), c)).collect(),
        }
    }
}

impl TableModel for TextRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.0)
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        Cell::text(
            self.rows
                .get(row)
                .and_then(|r| r.1.get(column))
                .map_or("", String::as_str),
        )
    }
}
