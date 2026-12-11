use std::io::Write;
use std::sync::Arc;

use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use rot_sys::secret::WipedBuf;
use salsa20::Salsa20;
use zeroize::Zeroizing;

use crate::crypto::{sha256_secret, sha512};
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::model::Binary;

pub(crate) const STREAM_SALSA20: u32 = 2;
pub(crate) const STREAM_CHACHA20: u32 = 3;
const SALSA20_IV: [u8; 8] = [0xE8, 0x30, 0x09, 0x4B, 0x97, 0x20, 0x5D, 0x2A];

pub(crate) enum InnerStream {
    ChaCha(ChaCha20),
    Salsa(Salsa20),
}

impl InnerStream {
    pub(crate) fn chacha(key: &[u8]) -> Result<InnerStream> {
        let h = sha512(&[key]);
        let (k, rest) = h.split_at(32);
        let nonce = rest.get(..12).ok_or(Error::Corrupt("inner stream nonce"))?;
        ChaCha20::new_from_slices(k, nonce)
            .map(InnerStream::ChaCha)
            .map_err(|_| Error::Corrupt("inner stream key"))
    }

    pub(crate) fn salsa(key: &[u8]) -> Result<InnerStream> {
        let k = sha256_secret(&[key]);
        Salsa20::new_from_slices(k.as_slice(), &SALSA20_IV)
            .map(InnerStream::Salsa)
            .map_err(|_| Error::Corrupt("inner stream key"))
    }

    pub(crate) fn for_id(id: u32, key: &[u8]) -> Result<InnerStream> {
        match id {
            STREAM_SALSA20 => InnerStream::salsa(key),
            STREAM_CHACHA20 => InnerStream::chacha(key),
            other => Err(Error::Unsupported(format!("inner random stream {other}"))),
        }
    }

    pub(crate) fn apply(&mut self, data: &mut [u8]) -> Result<()> {
        let done = match self {
            InnerStream::ChaCha(c) => c.try_apply_keystream(data),
            InnerStream::Salsa(c) => c.try_apply_keystream(data),
        };
        done.map_err(|_| Error::Corrupt("inner stream exhausted"))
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

    pub(crate) fn write(&self, out: &mut WipedBuf) -> Result<()> {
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

fn field(out: &mut WipedBuf, id: u8, data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len()).map_err(|_| Error::Corrupt("inner field too large"))?;
    out.write_all(&[id])?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(data)?;
    Ok(())
}
