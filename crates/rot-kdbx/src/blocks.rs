use zeroize::Zeroizing;

use crate::crypto::{ct_eq, hmac_sha256, sha256, sha512};
use crate::cursor::Cursor;
use crate::error::{Error, Result};

const BLOCK_SIZE: usize = 1 << 20;
pub(crate) const MAX_STREAM: usize = 1 << 30;

pub(crate) fn hmac_base(master_seed: &[u8], transformed: &[u8]) -> Zeroizing<[u8; 64]> {
    sha512(&[master_seed, transformed, &[1u8]])
}

pub(crate) fn block_key(base: &[u8; 64], index: u64) -> Zeroizing<[u8; 64]> {
    sha512(&[&index.to_le_bytes(), base])
}

pub(crate) fn header_hmac(base: &[u8; 64], header: &[u8]) -> Result<[u8; 32]> {
    hmac_sha256(block_key(base, u64::MAX).as_slice(), &[header])
}

pub(crate) fn verify_header(base: &[u8; 64], header: &[u8], mac: &[u8]) -> Result<()> {
    if ct_eq(&header_hmac(base, header)?, mac) {
        Ok(())
    } else {
        Err(Error::WrongKey)
    }
}

pub(crate) fn read(data: &[u8], base: &[u8; 64]) -> Result<Vec<u8>> {
    let mut c = Cursor::new(data);
    let mut out = Vec::new();
    let mut index = 0u64;
    loop {
        let mac: [u8; 32] = c.array()?;
        let raw_len = c.i32()?;
        let len = usize::try_from(raw_len).map_err(|_| Error::Corrupt("negative block length"))?;
        let block = c.take(len)?;
        let key = block_key(base, index);
        let expected = hmac_sha256(
            key.as_slice(),
            &[&index.to_le_bytes(), &raw_len.to_le_bytes(), block],
        )?;
        if !ct_eq(&expected, &mac) {
            return Err(Error::Corrupt("block authentication failed"));
        }
        if len == 0 {
            return Ok(out);
        }
        if out.len().saturating_add(len) > MAX_STREAM {
            return Err(Error::Corrupt("payload too large"));
        }
        out.extend_from_slice(block);
        index += 1;
    }
}

pub(crate) fn write(data: &[u8], base: &[u8; 64]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() + data.len() / BLOCK_SIZE * 36 + 72);
    let blocks = data.chunks(BLOCK_SIZE).chain(std::iter::once(&[][..]));
    for (i, block) in blocks.enumerate() {
        let index = i as u64;
        let len = i32::try_from(block.len()).map_err(|_| Error::Corrupt("block too large"))?;
        let key = block_key(base, index);
        let mac = hmac_sha256(
            key.as_slice(),
            &[&index.to_le_bytes(), &len.to_le_bytes(), block],
        )?;
        out.extend_from_slice(&mac);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(block);
    }
    Ok(out)
}

pub(crate) fn read_hashed(data: &[u8]) -> Result<Vec<u8>> {
    let mut c = Cursor::new(data);
    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        if c.u32()? != index {
            return Err(Error::Corrupt("block index out of order"));
        }
        let hash: [u8; 32] = c.array()?;
        let len = usize::try_from(c.i32()?).map_err(|_| Error::Corrupt("negative block length"))?;
        let block = c.take(len)?;
        if len == 0 {
            return Ok(out);
        }
        if !ct_eq(&sha256(&[block]), &hash) {
            return Err(Error::Corrupt("block hash mismatch"));
        }
        if out.len().saturating_add(len) > MAX_STREAM {
            return Err(Error::Corrupt("payload too large"));
        }
        out.extend_from_slice(block);
        index = index.wrapping_add(1);
    }
}
