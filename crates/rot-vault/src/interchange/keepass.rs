use rot_kdbx::{Database, Value};
use rot_kdbx::{read_plain_xml, write_plain_xml};
use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use super::csv::push_row;
use super::{Record, entry_rows};
use crate::edit::draft_of;
use crate::error::Result;
use crate::paths;
use crate::view::{NOTES, OTP, PASSWORD, TITLE, URL, USERNAME, trash_id};

const ROOT: &str = "Root";
const HEADER: [&str; 7] = [
    "Group", "Title", "Username", "Password", "URL", "Notes", "TOTP",
];

pub(crate) fn import(bytes: &[u8]) -> Result<Vec<Record>> {
    let db = read_plain_xml(bytes)?;
    let trash = trash_id(&db);
    let mut out = Vec::new();
    db.walk_entries(&mut |chain, entry| {
        if trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)) {
            return;
        }
        out.push(Record {
            folder: paths::chain_names(chain),
            draft: draft_of(entry),
            attachments: entry
                .attachments
                .iter()
                .map(|a| (a.name.clone(), Zeroizing::new(a.binary.data.to_vec())))
                .collect(),
            created: Some(entry.times.created),
            modified: Some(entry.times.modified),
            password_history: entry
                .history
                .iter()
                .filter_map(|h| {
                    h.field(PASSWORD)
                        .map(|v| (h.times.modified, Secret::new(v.as_str().to_string())))
                })
                .collect(),
        });
    });
    Ok(out)
}

pub(crate) fn export_xml(db: &Database) -> Result<Zeroizing<Vec<u8>>> {
    Ok(write_plain_xml(db)?)
}

pub(crate) fn export_csv(db: &Database) -> Zeroizing<Vec<u8>> {
    let mut out = String::new();
    push_row(&mut out, &HEADER);
    for row in entry_rows(db) {
        let get = |name: &str| row.entry.field(name).map_or("", Value::as_str);
        let group = std::iter::once(ROOT)
            .chain(row.folder.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("/");
        push_row(
            &mut out,
            &[
                &group,
                get(TITLE),
                get(USERNAME),
                get(PASSWORD),
                get(URL),
                get(NOTES),
                get(OTP),
            ],
        );
    }
    Zeroizing::new(out.into_bytes())
}
