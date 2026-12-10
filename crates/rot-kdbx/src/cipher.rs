use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, StreamCipher};
use chacha20::ChaCha20;
use twofish::Twofish;
use zeroize::Zeroizing;

use crate::error::{Error, Result};

const UUID_AES256: [u8; 16] = [
    0x31, 0xc1, 0xf2, 0xe6, 0xbf, 0x71, 0x43, 0x50, 0xbe, 0x58, 0x05, 0x21, 0x6a, 0xfc, 0x5a, 0xff,
];
const UUID_CHACHA20: [u8; 16] = [
    0xd6, 0x03, 0x8a, 0x2b, 0x8b, 0x6f, 0x4c, 0xb5, 0xa5, 0x24, 0x33, 0x9a, 0x31, 0xdb, 0xb5, 0x9a,
];
const UUID_TWOFISH: [u8; 16] = [
    0xad, 0x68, 0xf2, 0x9f, 0x57, 0x6f, 0x4b, 0xb9, 0xa3, 0x6a, 0xd4, 0x7a, 0xf9, 0x65, 0x34, 0x6c,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cipher {
    Aes256,
    ChaCha20,
    Twofish,
}

impl Cipher {
    pub(crate) fn uuid(self) -> [u8; 16] {
        match self {
            Cipher::Aes256 => UUID_AES256,
            Cipher::ChaCha20 => UUID_CHACHA20,
            Cipher::Twofish => UUID_TWOFISH,
        }
    }

    pub(crate) fn from_uuid(id: &[u8]) -> Result<Cipher> {
        if id == UUID_AES256 {
            Ok(Cipher::Aes256)
        } else if id == UUID_CHACHA20 {
            Ok(Cipher::ChaCha20)
        } else if id == UUID_TWOFISH {
            Ok(Cipher::Twofish)
        } else {
            Err(Error::Unsupported("unknown outer cipher".into()))
        }
    }

    pub(crate) fn iv_len(self) -> usize {
        match self {
            Cipher::ChaCha20 => 12,
            Cipher::Aes256 | Cipher::Twofish => 16,
        }
    }

    pub(crate) fn decrypt(self, key: &[u8], iv: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let bad = |_| Error::Corrupt("cipher key or iv length");
        let mut buf = Zeroizing::new(data.to_vec());
        match self {
            Cipher::ChaCha20 => {
                let mut c = ChaCha20::new_from_slices(key, iv).map_err(bad)?;
                c.try_apply_keystream(buf.as_mut_slice())
                    .map_err(|_| Error::Corrupt("cipher stream exhausted"))?;
                Ok(buf)
            }
            Cipher::Aes256 => {
                let c = cbc::Decryptor::<Aes256>::new_from_slices(key, iv).map_err(bad)?;
                let n = c
                    .decrypt_padded::<Pkcs7>(buf.as_mut_slice())
                    .map_err(|_| Error::Corrupt("bad padding"))?
                    .len();
                buf.truncate(n);
                Ok(buf)
            }
            Cipher::Twofish => {
                let c = cbc::Decryptor::<Twofish>::new_from_slices(key, iv).map_err(bad)?;
                let n = c
                    .decrypt_padded::<Pkcs7>(buf.as_mut_slice())
                    .map_err(|_| Error::Corrupt("bad padding"))?
                    .len();
                buf.truncate(n);
                Ok(buf)
            }
        }
    }

    pub(crate) fn encrypt(self, key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        let bad = |_| Error::Corrupt("cipher key or iv length");
        match self {
            Cipher::ChaCha20 => {
                let mut c = ChaCha20::new_from_slices(key, iv).map_err(bad)?;
                let mut buf = data.to_vec();
                c.try_apply_keystream(&mut buf)
                    .map_err(|_| Error::Corrupt("cipher stream exhausted"))?;
                Ok(buf)
            }
            Cipher::Aes256 => Ok(cbc::Encryptor::<Aes256>::new_from_slices(key, iv)
                .map_err(bad)?
                .encrypt_padded_vec::<Pkcs7>(data)),
            Cipher::Twofish => Ok(cbc::Encryptor::<Twofish>::new_from_slices(key, iv)
                .map_err(bad)?
                .encrypt_padded_vec::<Pkcs7>(data)),
        }
    }
}
