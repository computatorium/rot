use std::sync::Arc;

use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use zeroize::Zeroizing;

use crate::crypto::sha512;
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::model::Binary;

const STREAM_CHACHA20: u32 = 3;

pub(crate) struct InnerStream(ChaCha20);

impl InnerStream {
    pub(crate) fn new(key: &[u8]) -> Result<InnerStream> {
        let h = sha512(&[key]);
        let (k, rest) = h.split_at(32);
        let nonce = rest.get(..12).ok_or(Error::Corrupt("inner stream nonce"))?;
        ChaCha20::new_from_slices(k, nonce)
            .map(InnerStream)
            .map_err(|_| Error::Corrupt("inner stream key"))
    }

    pub(crate) fn apply(&mut self, data: &mut [u8]) -> Result<()> {
        self.0
            .try_apply_keystream(data)
            .map_err(|_| Error::Corrupt("inner stream exhausted"))
    }
}

pub(crate) struct InnerHeader {
    pub(crate) key: Zeroizing<Vec<u8>>,
    pub(crate) binaries: Vec<Arc<Binary>>,
}

impl InnerHeader {
    pub(crate) fn parse(c: &mut Cursor<'_>) -> Result<InnerHeader> {
        let mut stream_id = None;
        let mut key = None;
        let mut binaries = Vec::new();
        loop {
            let id = c.u8()?;
            let len = c.len()?;
            let data = c.take(len)?;
            match id {
                0 => break,
                1 => {
                    stream_id = Some(u32::from_le_bytes(
                        data.try_into()
                            .map_err(|_| Error::Corrupt("inner stream id"))?,
                    ));
                }
                2 => key = Some(Zeroizing::new(data.to_vec())),
                3 => {
                    let (flags, rest) = data
                        .split_first()
                        .ok_or(Error::Corrupt("empty binary record"))?;
                    binaries.push(Arc::new(Binary {
                        data: Zeroizing::new(rest.to_vec()),
                        protect: flags & 1 != 0,
                    }));
                }
                _ => {}
            }
        }
        match stream_id {
            Some(STREAM_CHACHA20) => {}
            Some(other) => {
                return Err(Error::Unsupported(format!("inner random stream {other}")));
            }
            None => return Err(Error::Corrupt("missing inner stream id")),
        }
        Ok(InnerHeader {
            key: key.ok_or(Error::Corrupt("missing inner stream key"))?,
            binaries,
        })
    }

    pub(crate) fn write(&self, out: &mut Zeroizing<Vec<u8>>) -> Result<()> {
        field(out, 1, &STREAM_CHACHA20.to_le_bytes())?;
        field(out, 2, &self.key)?;
        for b in &self.binaries {
            let mut rec = Zeroizing::new(Vec::with_capacity(b.data.len() + 1));
            rec.push(u8::from(b.protect));
            rec.extend_from_slice(&b.data);
            field(out, 3, &rec)?;
        }
        field(out, 0, &[])
    }
}

fn field(out: &mut Vec<u8>, id: u8, data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len()).map_err(|_| Error::Corrupt("inner field too large"))?;
    out.push(id);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(data);
    Ok(())
}
