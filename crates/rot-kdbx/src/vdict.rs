use crate::cursor::Cursor;
use crate::error::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Variant {
    U32(u32),
    U64(u64),
    Bool(bool),
    I32(i32),
    I64(i64),
    Str(String),
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantDict(pub Vec<(String, Variant)>);

impl VariantDict {
    pub fn new() -> Self {
        VariantDict(Vec::new())
    }

    pub fn get(&self, key: &str) -> Option<&Variant> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, value: Variant) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.0.push((key.to_string(), value)),
        }
    }

    pub(crate) fn u32(&self, key: &str) -> Option<u32> {
        match self.get(key)? {
            Variant::U32(v) => Some(*v),
            _ => None,
        }
    }

    pub(crate) fn u64(&self, key: &str) -> Option<u64> {
        match self.get(key)? {
            Variant::U64(v) => Some(*v),
            _ => None,
        }
    }

    pub(crate) fn bytes(&self, key: &str) -> Option<&[u8]> {
        match self.get(key)? {
            Variant::Bytes(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn parse(data: &[u8]) -> Result<VariantDict> {
        let mut c = Cursor::new(data);
        let version = c.u16()?;
        if version >> 8 != 1 {
            return Err(Error::Unsupported(format!(
                "variant dictionary version {version:#06x}"
            )));
        }
        let mut out = VariantDict::new();
        loop {
            let kind = c.u8()?;
            if kind == 0 {
                break;
            }
            let key_len = c.len()?;
            let key = String::from_utf8(c.take(key_len)?.to_vec())
                .map_err(|_| Error::Corrupt("variant key"))?;
            let len = c.len()?;
            let raw = c.take(len)?;
            let value = match kind {
                0x04 => Variant::U32(u32::from_le_bytes(
                    raw.try_into().map_err(|_| Error::Corrupt("variant u32"))?,
                )),
                0x05 => Variant::U64(u64::from_le_bytes(
                    raw.try_into().map_err(|_| Error::Corrupt("variant u64"))?,
                )),
                0x08 => Variant::Bool(raw.first().copied().unwrap_or(0) != 0),
                0x0C => Variant::I32(i32::from_le_bytes(
                    raw.try_into().map_err(|_| Error::Corrupt("variant i32"))?,
                )),
                0x0D => Variant::I64(i64::from_le_bytes(
                    raw.try_into().map_err(|_| Error::Corrupt("variant i64"))?,
                )),
                0x18 => Variant::Str(
                    String::from_utf8(raw.to_vec())
                        .map_err(|_| Error::Corrupt("variant string"))?,
                ),
                0x42 => Variant::Bytes(raw.to_vec()),
                other => {
                    return Err(Error::Unsupported(format!(
                        "variant dictionary entry type {other:#04x}"
                    )));
                }
            };
            out.0.push((key, value));
        }
        Ok(out)
    }

    pub(crate) fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = vec![0x00, 0x01];
        for (key, value) in &self.0 {
            let (kind, raw): (u8, Vec<u8>) = match value {
                Variant::U32(v) => (0x04, v.to_le_bytes().to_vec()),
                Variant::U64(v) => (0x05, v.to_le_bytes().to_vec()),
                Variant::Bool(v) => (0x08, vec![u8::from(*v)]),
                Variant::I32(v) => (0x0C, v.to_le_bytes().to_vec()),
                Variant::I64(v) => (0x0D, v.to_le_bytes().to_vec()),
                Variant::Str(v) => (0x18, v.as_bytes().to_vec()),
                Variant::Bytes(v) => (0x42, v.clone()),
            };
            out.push(kind);
            push_len(&mut out, key.len())?;
            out.extend_from_slice(key.as_bytes());
            push_len(&mut out, raw.len())?;
            out.extend_from_slice(&raw);
        }
        out.push(0);
        Ok(out)
    }
}

fn push_len(out: &mut Vec<u8>, len: usize) -> Result<()> {
    let n = i32::try_from(len).map_err(|_| Error::Corrupt("variant entry too large"))?;
    out.extend_from_slice(&n.to_le_bytes());
    Ok(())
}
