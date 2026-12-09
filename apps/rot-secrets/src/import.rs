use std::collections::BTreeMap;
use std::path::Path;

use rot_desktop::secrets::SCHEMA_ATTRIBUTE;
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::model::{GENERIC_SCHEMA, NOTES, URL, USERNAME};

const GROUP: &str = "group";
use crate::service::NewItem;

const LIMIT: u64 = 64 << 20;

fn records(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn column(header: &[String], names: &[&str]) -> Option<usize> {
    header.iter().position(|h| {
        let h = h.trim().to_lowercase();
        names.iter().any(|n| h == *n)
    })
}

pub fn read(path: &Path, collection: &str) -> Result<Vec<NewItem>, String> {
    let text =
        Zeroizing::new(rot_sys::fsutil::read_capped(path, LIMIT).map_err(|e| format!("{e:#}"))?);
    parse(&text, collection)
}

pub fn parse(text: &str, collection: &str) -> Result<Vec<NewItem>, String> {
    let mut rows = records(text).into_iter();
    let header = rows
        .next()
        .ok_or_else(|| "The file is empty.".to_string())?;
    let title = column(&header, &["title", "name", "label", "account"]);
    let user = column(
        &header,
        &["username", "user name", "login", "login_username", "user"],
    );
    let pass = column(&header, &["password", "login_password", "pass"])
        .ok_or_else(|| "The file has no password column.".to_string())?;
    let url = column(&header, &["url", "website", "login_uri", "web site", "uri"]);
    let notes = column(&header, &["notes", "note", "comments", "extra"]);
    let group = column(&header, &["group"]);
    let at = |row: &[String], i: Option<usize>| -> String {
        i.and_then(|i| row.get(i)).cloned().unwrap_or_default()
    };
    let mut out = Vec::new();
    for mut row in rows {
        let secret = row.get_mut(pass).map(std::mem::take).unwrap_or_default();
        let mut label = at(&row, title);
        let user_name = at(&row, user);
        let address = at(&row, url);
        let note = at(&row, notes);
        let folder = at(&row, group);
        if secret.is_empty() && label.is_empty() && user_name.is_empty() && address.is_empty() {
            continue;
        }
        if label.is_empty() {
            label = if address.is_empty() {
                user_name.clone()
            } else {
                address.clone()
            };
        }
        let mut attributes = BTreeMap::new();
        attributes.insert(SCHEMA_ATTRIBUTE.to_string(), GENERIC_SCHEMA.to_string());
        for (k, v) in [
            (USERNAME, user_name),
            (URL, address),
            (NOTES, note),
            (GROUP, folder),
        ] {
            if !v.is_empty() {
                attributes.insert(k.to_string(), v);
            }
        }
        out.push(NewItem {
            collection: collection.to_string(),
            label,
            attributes,
            secret: Secret::new(secret),
        });
        for f in &mut row {
            zeroize::Zeroize::zeroize(f);
        }
    }
    if out.is_empty() {
        return Err("The file has no entries.".into());
    }
    Ok(out)
}
