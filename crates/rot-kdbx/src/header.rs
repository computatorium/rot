use crate::cipher::Cipher;
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::kdf::Kdf;
use crate::vdict::VariantDict;
use zeroize::Zeroizing;

const SIGNATURE_1: u32 = 0x9AA2_D903;
const SIGNATURE_2: u32 = 0xB54B_FB67;

pub(crate) struct Legacy {
    pub(crate) stream_start: [u8; 32],
    pub(crate) stream_key: Zeroizing<Vec<u8>>,
    pub(crate) stream_id: u32,
}

pub(crate) struct Header {
    pub(crate) legacy: Option<Legacy>,
    pub(crate) version: (u16, u16),
    pub(crate) cipher: Cipher,
    pub(crate) compression: bool,
    pub(crate) master_seed: [u8; 32],
    pub(crate) iv: Vec<u8>,
    pub(crate) kdf: Kdf,
    pub(crate) public_custom_data: VariantDict,
}

impl Header {
    pub(crate) fn parse(data: &[u8]) -> Result<(Header, usize)> {
        let mut c = Cursor::new(data);
        if c.u32()? != SIGNATURE_1 || c.u32()? != SIGNATURE_2 {
            return Err(Error::BadSignature);
        }
        let minor = c.u16()?;
        let major = c.u16()?;
        let legacy = match major {
            3 if minor <= 1 => true,
            4 => false,
            _ => return Err(Error::UnsupportedVersion(major, minor)),
        };
        let mut cipher = None;
        let mut compression = None;
        let mut master_seed = None;
        let mut iv = None;
        let mut kdf = None;
        let mut public_custom_data = VariantDict::new();
        let mut transform_seed = None;
        let mut rounds = None;
        let mut stream_key = None;
        let mut stream_start = None;
        let mut stream_id = None;
        loop {
            let id = c.u8()?;
            let len = if legacy {
                usize::from(c.u16()?)
            } else {
                c.len()?
            };
            let field = c.take(len)?;
            match id {
                0 => break,
                2 => cipher = Some(Cipher::from_uuid(field)?),
                3 => {
                    let flag = u32::from_le_bytes(
                        field
                            .try_into()
                            .map_err(|_| Error::Corrupt("compression flag"))?,
                    );
                    compression = Some(match flag {
                        0 => false,
                        1 => true,
                        _ => return Err(Error::Unsupported("compression algorithm".into())),
                    });
                }
                4 => {
                    master_seed = Some(
                        <[u8; 32]>::try_from(field).map_err(|_| Error::Corrupt("master seed"))?,
                    );
                }
                5 if legacy => {
                    transform_seed = Some(
                        <[u8; 32]>::try_from(field)
                            .map_err(|_| Error::Corrupt("transform seed"))?,
                    );
                }
                6 if legacy => {
                    rounds = Some(u64::from_le_bytes(
                        field
                            .try_into()
                            .map_err(|_| Error::Corrupt("transform rounds"))?,
                    ));
                }
                7 => iv = Some(field.to_vec()),
                8 if legacy => stream_key = Some(Zeroizing::new(field.to_vec())),
                9 if legacy => {
                    stream_start = Some(
                        <[u8; 32]>::try_from(field)
                            .map_err(|_| Error::Corrupt("stream start bytes"))?,
                    );
                }
                10 if legacy => {
                    stream_id = Some(u32::from_le_bytes(
                        field
                            .try_into()
                            .map_err(|_| Error::Corrupt("inner stream id"))?,
                    ));
                }
                11 if !legacy => kdf = Some(Kdf::from_dict(&VariantDict::parse(field)?)?),
                12 if !legacy => public_custom_data = VariantDict::parse(field)?,
                _ => {}
            }
        }
        let cipher = cipher.ok_or(Error::Corrupt("missing cipher"))?;
        let iv = iv.ok_or(Error::Corrupt("missing initialisation vector"))?;
        if iv.len() != cipher.iv_len() {
            return Err(Error::Corrupt("initialisation vector length"));
        }
        let (kdf, legacy) = if legacy {
            let kdf = Kdf::Aes {
                seed: transform_seed.ok_or(Error::Corrupt("missing transform seed"))?,
                rounds: rounds.ok_or(Error::Corrupt("missing transform rounds"))?,
            }
            .checked()?;
            let legacy = Legacy {
                stream_start: stream_start.ok_or(Error::Corrupt("missing stream start bytes"))?,
                stream_key: stream_key.ok_or(Error::Corrupt("missing inner stream key"))?,
                stream_id: stream_id.ok_or(Error::Corrupt("missing inner stream id"))?,
            };
            (kdf, Some(legacy))
        } else {
            (kdf.ok_or(Error::Corrupt("missing kdf parameters"))?, None)
        };
        let header = Header {
            legacy,
            version: (major, minor),
            cipher,
            compression: compression.ok_or(Error::Corrupt("missing compression"))?,
            master_seed: master_seed.ok_or(Error::Corrupt("missing master seed"))?,
            iv,
            kdf,
            public_custom_data,
        };
        Ok((header, c.position()))
    }

    pub(crate) fn write(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(&SIGNATURE_1.to_le_bytes());
        out.extend_from_slice(&SIGNATURE_2.to_le_bytes());
        out.extend_from_slice(&self.version.1.to_le_bytes());
        out.extend_from_slice(&self.version.0.to_le_bytes());
        field(&mut out, 2, &self.cipher.uuid())?;
        field(&mut out, 3, &u32::from(self.compression).to_le_bytes())?;
        field(&mut out, 4, &self.master_seed)?;
        field(&mut out, 7, &self.iv)?;
        field(&mut out, 11, &self.kdf.to_dict().to_bytes()?)?;
        if !self.public_custom_data.0.is_empty() {
            field(&mut out, 12, &self.public_custom_data.to_bytes()?)?;
        }
        field(&mut out, 0, b"\r\n\r\n")?;
        Ok(out)
    }
}

fn field(out: &mut Vec<u8>, id: u8, data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len()).map_err(|_| Error::Corrupt("header field too large"))?;
    out.push(id);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(data);
    Ok(())
}
