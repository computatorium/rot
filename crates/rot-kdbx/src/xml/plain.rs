use zeroize::Zeroizing;

use crate::cipher::Cipher;
use crate::error::Result;
use crate::kdf::Kdf;
use crate::limits::{FILE_MAX_BYTES, admit};
use crate::model::{Database, Settings};
use crate::vdict::VariantDict;
use crate::xml::{read, write};

pub fn read_plain_xml(bytes: &[u8]) -> Result<Database> {
    admit(bytes, FILE_MAX_BYTES, "the KeePass XML file")?;
    let parsed = read::read(bytes, None, None)?;
    Ok(Database {
        meta: parsed.meta,
        root: parsed.root,
        deleted: parsed.deleted,
        settings: Settings {
            cipher: Cipher::ChaCha20,
            kdf: Kdf::default_argon2id()?,
            compression: true,
            public_custom_data: VariantDict::new(),
        },
        version: (4, 0),
        unknown: parsed.unknown,
        root_unknown: parsed.root_unknown,
    })
}

pub fn write_plain_xml(db: &Database) -> Result<Zeroizing<Vec<u8>>> {
    write::write_plain(db)
}
