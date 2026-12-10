use data_encoding::BASE64;

use crate::error::{Result, random};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Uuid(pub [u8; 16]);

impl Uuid {
    pub fn random() -> Result<Uuid> {
        let mut b = random::<16>()?;
        if let Some(v) = b.get_mut(6) {
            *v = (*v & 0x0f) | 0x40;
        }
        if let Some(v) = b.get_mut(8) {
            *v = (*v & 0x3f) | 0x80;
        }
        Ok(Uuid(b))
    }

    pub fn nil() -> Uuid {
        Uuid([0; 16])
    }

    pub fn is_nil(&self) -> bool {
        self.0 == [0; 16]
    }

    pub fn to_base64(&self) -> String {
        BASE64.encode(&self.0)
    }

    pub fn from_base64(s: &str) -> Option<Uuid> {
        let bytes = BASE64.decode(s.trim().as_bytes()).ok()?;
        Some(Uuid(bytes.try_into().ok()?))
    }
}
