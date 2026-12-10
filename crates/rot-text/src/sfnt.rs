use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const TTC_TAG: &[u8; 4] = b"ttcf";
const HEADER_LEN: usize = 12;
const RECORD_LEN: usize = 16;
const MAX_TABLES: usize = 512;
const MAX_TABLE_BYTES: u64 = 64 << 20;
const MAX_FACES: u32 = 1024;
const ALIGN: usize = 4;

#[derive(Clone, Copy)]
struct Record {
    tag: [u8; 4],
    checksum: u32,
    offset: u32,
    length: u32,
}

struct Directory {
    file: File,
    len: u64,
    version: [u8; 4],
    records: Vec<Record>,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn read_at(f: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

impl Directory {
    fn open(path: &Path, index: u32) -> Option<Directory> {
        let mut file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let head = read_at(&mut file, 0, HEADER_LEN)?;
        let base = if head.get(..4)? == TTC_TAG {
            if index >= be32(&head, 8)?.min(MAX_FACES) {
                return None;
            }
            let slot = usize::try_from(index).ok()?.checked_mul(4)?;
            let offsets = read_at(&mut file, HEADER_LEN as u64, slot.checked_add(4)?)?;
            u64::from(be32(&offsets, slot)?)
        } else {
            0
        };
        let sfnt = read_at(&mut file, base, HEADER_LEN)?;
        let version: [u8; 4] = sfnt.get(..4)?.try_into().ok()?;
        let tables =
            usize::from(u16::from_be_bytes([*sfnt.get(4)?, *sfnt.get(5)?])).min(MAX_TABLES);
        let dir = read_at(&mut file, base + HEADER_LEN as u64, tables * RECORD_LEN)?;
        let records = dir
            .as_chunks::<RECORD_LEN>()
            .0
            .iter()
            .filter_map(|r| {
                Some(Record {
                    tag: r.get(..4)?.try_into().ok()?,
                    checksum: be32(r, 4)?,
                    offset: be32(r, 8)?,
                    length: be32(r, 12)?,
                })
            })
            .collect();
        let dir = Directory {
            file,
            len,
            version,
            records,
        };
        dir.valid().then_some(dir)
    }

    fn valid(&self) -> bool {
        let mut spans: Vec<(u64, u64)> = Vec::new();
        for (i, r) in self.records.iter().enumerate() {
            let start = u64::from(r.offset);
            let end = start + u64::from(r.length);
            if end > self.len || self.records.iter().skip(i + 1).any(|o| o.tag == r.tag) {
                return false;
            }
            if r.length > 0 {
                spans.push((start, end));
            }
        }
        spans.sort_unstable();
        spans
            .iter()
            .zip(spans.iter().skip(1))
            .all(|(a, b)| a.1 <= b.0)
    }

    fn find(&self, tag: &[u8; 4]) -> Option<Record> {
        self.records.iter().find(|r| &r.tag == tag).copied()
    }

    fn within(&self, r: Record, at: u64, len: u64) -> Option<u64> {
        let start = u64::from(r.offset).checked_add(at)?;
        let end = start.checked_add(len)?;
        (at.checked_add(len)? <= u64::from(r.length) && end <= self.len).then_some(start)
    }
}

pub fn face_count(path: &Path) -> u32 {
    let Ok(mut file) = File::open(path) else {
        return 0;
    };
    let Some(head) = read_at(&mut file, 0, HEADER_LEN) else {
        return 0;
    };
    if head.get(..4) == Some(TTC_TAG.as_slice()) {
        be32(&head, 8).unwrap_or(0).min(MAX_FACES)
    } else {
        1
    }
}

pub fn read_range(path: &Path, index: u32, tag: &[u8; 4], at: u64, len: usize) -> Option<Vec<u8>> {
    let mut dir = Directory::open(path, index)?;
    let record = dir.find(tag)?;
    let start = dir.within(record, at, len as u64)?;
    read_at(&mut dir.file, start, len)
}

pub fn subset(path: &Path, index: u32, wanted: &[(&[u8; 4], u32)]) -> Option<Vec<u8>> {
    assemble(path, index, |tag| {
        wanted.iter().find(|(t, _)| *t == tag).map(|(_, cap)| *cap)
    })
}

pub fn face(path: &Path, index: u32) -> Option<Vec<u8>> {
    assemble(path, index, |_| Some(u32::MAX))
}

fn assemble(path: &Path, index: u32, cap: impl Fn(&[u8; 4]) -> Option<u32>) -> Option<Vec<u8>> {
    let mut dir = Directory::open(path, index)?;
    let mut picked: Vec<(Record, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    for record in dir.records.clone() {
        let Some(cap) = cap(&record.tag) else {
            continue;
        };
        let length = record.length.min(cap);
        if u64::from(length) > MAX_TABLE_BYTES {
            continue;
        }
        let Some(start) = dir.within(record, 0, u64::from(length)) else {
            continue;
        };
        total += u64::from(length);
        if total > dir.len {
            return None;
        }
        let data = read_at(&mut dir.file, start, usize::try_from(length).ok()?)?;
        picked.push((Record { length, ..record }, data));
    }
    let count = u16::try_from(picked.len()).ok()?;
    let mut offset = HEADER_LEN + picked.len() * RECORD_LEN;
    let mut out = Vec::with_capacity(offset);
    out.extend_from_slice(&dir.version);
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    for (r, data) in &picked {
        out.extend_from_slice(&r.tag);
        out.extend_from_slice(&r.checksum.to_be_bytes());
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&r.length.to_be_bytes());
        offset += data.len().next_multiple_of(ALIGN);
    }
    for (_, data) in &picked {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(ALIGN), 0);
    }
    Some(out)
}
