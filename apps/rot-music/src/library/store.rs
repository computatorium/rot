use std::path::PathBuf;

use rot_sys::fsutil;

use super::rec::{Count, Put, Take, Words};
use super::strings::Strings;
use super::{Library, Rec};

const MAGIC: &[u8; 8] = b"ROTMUS02";
const INDEX_CAP: u64 = 1 << 30;
const HEADER: usize = 8 + 3 * 4;

fn index_path(name: &str) -> Option<PathBuf> {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    fsutil::xdg_data_home()
        .ok()
        .map(|d| d.join(format!("rot/music/{clean}.idx")))
}

fn words_per_rec() -> usize {
    let mut c = Count(0);
    Rec::default().walk(&mut c);
    c.0
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(slice).ok()?))
}

pub fn decode(bytes: &[u8]) -> Option<Library> {
    if bytes.get(..8)? != MAGIC {
        return None;
    }
    let strings = word(bytes, 8)? as usize;
    let recs = word(bytes, 12)? as usize;
    let blob_len = word(bytes, 16)? as usize;
    let offsets_at = HEADER;
    let blob_at = offsets_at.checked_add(strings.checked_add(1)?.checked_mul(4)?)?;
    let recs_at = blob_at.checked_add(blob_len)?;
    let rec_bytes = words_per_rec() * 4;
    let end = recs_at.checked_add(recs.checked_mul(rec_bytes)?)?;
    if bytes.len() != end {
        return None;
    }
    let offsets: Vec<u32> = bytes
        .get(offsets_at..blob_at)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let blob = String::from_utf8(bytes.get(blob_at..recs_at)?.to_vec()).ok()?;
    let strings = Strings::from_parts(blob, offsets)?;
    let count = strings.count() as u32;
    let mut out = Vec::with_capacity(recs);
    for chunk in bytes.get(recs_at..end)?.chunks_exact(rec_bytes) {
        let mut rec = Rec::default();
        rec.walk(&mut Take(chunk));
        if rec.strings_mut().iter().any(|id| id.0 >= count) {
            return None;
        }
        out.push(rec);
    }
    Some(Library { strings, recs: out })
}

pub fn encode(lib: &mut Library) -> Vec<u8> {
    let mut out =
        Vec::with_capacity(lib.recs.len() * words_per_rec() * 4 + lib.strings.blob().len());
    out.extend_from_slice(MAGIC);
    let mut put = Put(Vec::new());
    for n in [
        lib.strings.count(),
        lib.recs.len(),
        lib.strings.blob().len(),
    ] {
        let mut v = u32::try_from(n).unwrap_or(u32::MAX);
        put.word(&mut v);
    }
    for o in lib.strings.offsets() {
        let mut v = *o;
        put.word(&mut v);
    }
    out.extend_from_slice(&put.0);
    out.extend_from_slice(lib.strings.blob().as_bytes());
    let mut recs = Put(Vec::new());
    for r in &mut lib.recs {
        r.walk(&mut recs);
    }
    out.extend_from_slice(&recs.0);
    out
}

pub fn load(name: &str) -> Library {
    index_path(name)
        .and_then(|p| fsutil::read_bytes_capped(&p, INDEX_CAP).ok())
        .and_then(|b| decode(&b))
        .unwrap_or_default()
}

pub fn save(name: &str, lib: &mut Library) -> anyhow::Result<()> {
    let path = index_path(name).ok_or_else(|| anyhow::anyhow!("no data directory"))?;
    fsutil::atomic_write(&path, &encode(lib), 0o644)
}
