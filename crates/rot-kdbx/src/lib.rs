#![forbid(unsafe_code)]
mod blocks;
mod cipher;
mod crypto;
mod cursor;
mod error;
pub mod file;
mod header;
mod inner;
mod kdf;
pub mod keeagent;
mod key;
pub mod keyfile;
pub mod limits;
pub mod merge;
mod model;
mod time;
mod uuid;
mod vdict;
mod xml;
pub mod yubikey;

use std::io::{self, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rot_sys::secret::{self, LockedBytes, WipedBuf};
use zeroize::Zeroizing;

pub use cipher::Cipher;
pub use error::{Error, Result};
pub use kdf::{Argon2Variant, Kdf};
pub use key::{ChallengeResponse, CompositeKey};
pub use model::{
    Association, Attachment, AutoType, Binary, CustomData, CustomIcon, CustomItem, Database,
    DeletedObject, Entry, Group, MemoryProtection, Meta, Settings, Times, Unknown, Value,
};
pub use uuid::Uuid;
pub use vdict::{Variant, VariantDict};
pub use xml::plain::{read_plain_xml, write_plain_xml};

use crate::crypto::{ct_eq, sha256, sha256_secret};
use crate::cursor::Cursor;
use crate::error::{random, random_fill};
use crate::header::{Header, Legacy};
use crate::inner::{InnerHeader, InnerStream};
use crate::limits::{FILE_MAX_BYTES, PAYLOAD_MAX_BYTES, admit};

fn cipher_key(
    key: &CompositeKey,
    master_seed: &[u8],
    transformed: &[u8],
    legacy: bool,
) -> Result<Zeroizing<[u8; 32]>> {
    let challenge = if legacy {
        key.challenge_hash(master_seed)?
    } else {
        None
    };
    Ok(match challenge {
        Some(c) => sha256_secret(&[master_seed, c.as_slice(), transformed]),
        None => sha256_secret(&[master_seed, transformed]),
    })
}

pub(crate) fn gunzip(data: &[u8], max: u64, what: &'static str) -> Result<Zeroizing<Vec<u8>>> {
    secret::read_wiped(GzDecoder::new(data), max).map_err(|e| match e.kind() {
        io::ErrorKind::FileTooLarge => Error::TooLarge(what),
        _ => Error::Corrupt("bad compressed data"),
    })
}

fn inflate(plain: Zeroizing<Vec<u8>>, compressed: bool) -> Result<Zeroizing<Vec<u8>>> {
    const WHAT: &str = "the decrypted vault";
    if !compressed {
        admit(&plain, PAYLOAD_MAX_BYTES, WHAT)?;
        return Ok(plain);
    }
    gunzip(&plain, PAYLOAD_MAX_BYTES, WHAT)
}

pub fn open(bytes: &[u8], key: &CompositeKey) -> Result<Database> {
    admit(bytes, FILE_MAX_BYTES, "the vault file")?;
    let (header, end) = Header::parse(bytes)?;
    let header_bytes = bytes.get(..end).ok_or(Error::Corrupt("truncated header"))?;
    match &header.legacy {
        Some(legacy) => open_legacy(bytes, header_bytes, &header, legacy, key),
        None => open_current(bytes, header_bytes, header, key),
    }
}

fn open_current(
    bytes: &[u8],
    header_bytes: &[u8],
    header: Header,
    key: &CompositeKey,
) -> Result<Database> {
    let end = header_bytes.len();
    let mut c = Cursor::new(bytes.get(end..).ok_or(Error::Corrupt("truncated header"))?);
    let digest: [u8; 32] = c.array()?;
    let mac: [u8; 32] = c.array()?;
    if !ct_eq(&digest, &sha256(&[header_bytes])) {
        return Err(Error::Corrupt("header checksum mismatch"));
    }
    let transformed = key.transformed(&header.kdf, false)?;
    let base = blocks::hmac_base(&header.master_seed, transformed.as_slice());
    blocks::verify_header(&base, header_bytes, &mac)?;
    let body_start = end + 64;
    let body = bytes
        .get(body_start..)
        .ok_or(Error::Corrupt("truncated body"))?;
    let ciphertext = blocks::read(body, &base)?;
    let ckey = cipher_key(key, &header.master_seed, transformed.as_slice(), false)?;
    let plain = header
        .cipher
        .decrypt(ckey.as_slice(), &header.iv, &ciphertext)?;
    let payload = LockedBytes::copy_of(&inflate(plain, header.compression)?)?;
    let mut pc = Cursor::new(payload.as_bytes());
    let inner = InnerHeader::parse(&mut pc)?;
    let mut stream = InnerStream::chacha(&inner.key)?;
    let xml_start = pc.position();
    let xml = payload
        .as_bytes()
        .get(xml_start..)
        .ok_or(Error::Corrupt("missing xml payload"))?;
    let parsed = xml::read::read(xml, Some(&mut stream), Some(&inner.binaries))?;
    Ok(assemble(parsed, header))
}

fn open_legacy(
    bytes: &[u8],
    header_bytes: &[u8],
    header: &Header,
    legacy: &Legacy,
    key: &CompositeKey,
) -> Result<Database> {
    let body = bytes
        .get(header_bytes.len()..)
        .ok_or(Error::Corrupt("truncated body"))?;
    let transformed = key.transformed(&header.kdf, true)?;
    let ckey = cipher_key(key, &header.master_seed, transformed.as_slice(), true)?;
    let plain = header
        .cipher
        .decrypt(ckey.as_slice(), &header.iv, body)
        .map_err(|_| Error::WrongKey)?;
    let (start, blocks) = plain.split_at_checked(32).ok_or(Error::WrongKey)?;
    if !ct_eq(start, &legacy.stream_start) {
        return Err(Error::WrongKey);
    }
    let xml = inflate(blocks::read_hashed(blocks)?, header.compression)?;
    let mut stream = InnerStream::for_id(legacy.stream_id, &legacy.stream_key)?;
    let parsed = xml::read::read(&xml, Some(&mut stream), None)?;
    if let Some(hash) = &parsed.header_hash
        && !ct_eq(hash, &sha256(&[header_bytes]))
    {
        return Err(Error::Corrupt("header hash mismatch"));
    }
    Ok(assemble(
        parsed,
        Header {
            legacy: None,
            version: header.version,
            cipher: header.cipher,
            compression: header.compression,
            master_seed: header.master_seed,
            iv: header.iv.clone(),
            kdf: header.kdf.clone(),
            public_custom_data: header.public_custom_data.clone(),
        },
    ))
}

fn assemble(parsed: xml::read::Parsed, header: Header) -> Database {
    Database {
        meta: parsed.meta,
        root: parsed.root,
        deleted: parsed.deleted,
        settings: Settings {
            cipher: header.cipher,
            kdf: header.kdf,
            compression: header.compression,
            public_custom_data: header.public_custom_data,
        },
        version: header.version,
        unknown: parsed.unknown,
        root_unknown: parsed.root_unknown,
    }
}

pub fn write(db: &Database, key: &CompositeKey) -> Result<Zeroizing<Vec<u8>>> {
    let version = if xml::write::needs_41(db) {
        (4, 1)
    } else {
        (4, 0)
    };
    let mut iv = vec![0u8; db.settings.cipher.iv_len()];
    random_fill(&mut iv)?;
    let header = Header {
        legacy: None,
        version,
        cipher: db.settings.cipher,
        compression: db.settings.compression,
        master_seed: random::<32>()?,
        iv,
        kdf: db.settings.kdf.clone(),
        public_custom_data: db.settings.public_custom_data.clone(),
    };
    let inner_key = Zeroizing::new(random::<64>()?.to_vec());
    let mut stream = InnerStream::chacha(&inner_key)?;
    let written = xml::write::write(db, version, &mut stream)?;
    let inner = InnerHeader {
        key: inner_key,
        binaries: written.binaries,
    };
    let mut payload = WipedBuf::new();
    inner.write(&mut payload)?;
    payload.write_all(&written.xml)?;
    let payload = if db.settings.compression {
        let mut enc = GzEncoder::new(WipedBuf::new(), Compression::default());
        enc.write_all(&payload.into_inner())?;
        enc.finish()?.into_inner()
    } else {
        payload.into_inner()
    };
    let header_bytes = header.write()?;
    let transformed = key.transformed(&header.kdf, false)?;
    let base = blocks::hmac_base(&header.master_seed, transformed.as_slice());
    let ckey = cipher_key(key, &header.master_seed, transformed.as_slice(), false)?;
    let ciphertext = header
        .cipher
        .encrypt(ckey.as_slice(), &header.iv, &payload)?;
    let mut out = Zeroizing::new(Vec::with_capacity(
        header_bytes.len() + ciphertext.len() + 128,
    ));
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(&sha256(&[&header_bytes]));
    out.extend_from_slice(&blocks::header_hmac(&base, &header_bytes)?);
    out.extend_from_slice(&blocks::write(&ciphertext, &base)?);
    Ok(out)
}
