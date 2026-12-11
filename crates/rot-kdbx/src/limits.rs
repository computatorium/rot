use crate::error::{Error, Result};

pub const FILE_MAX_BYTES: u64 = 512 << 20;
pub const KEY_FILE_MAX_BYTES: u64 = 1 << 20;
pub const PAYLOAD_MAX_BYTES: u64 = 512 << 20;
pub const XML_MAX_DEPTH: usize = 128;
pub const XML_MAX_NODES: usize = 1 << 24;

pub(crate) fn admit(bytes: &[u8], max: u64, what: &'static str) -> Result<()> {
    if bytes.len() as u64 > max {
        Err(Error::TooLarge(what))
    } else {
        Ok(())
    }
}

pub(crate) struct Budget(u64);

impl Budget {
    pub(crate) fn payload() -> Budget {
        Budget(PAYLOAD_MAX_BYTES)
    }

    pub(crate) fn left(&self) -> u64 {
        self.0
    }

    pub(crate) fn spend(&mut self, n: usize, what: &'static str) -> Result<()> {
        self.0 = self.0.checked_sub(n as u64).ok_or(Error::TooLarge(what))?;
        Ok(())
    }
}
