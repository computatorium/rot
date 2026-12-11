use aes::Aes128;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use crypto_bigint::modular::{FixedMontyForm, FixedMontyParams};
use crypto_bigint::{Encoding, Odd, U1024};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Result, VaultError};

pub const PLAIN: &str = "plain";
pub const DH: &str = "dh-ietf1024-sha256-aes128-cbc-pkcs7";
pub const MAX_SECRET_BYTES: usize = 1 << 20;

const GROUP_BYTES: usize = 128;
const KEY_BYTES: usize = 16;
const IV_BYTES: usize = 16;

const PRIME: Odd<U1024> = Odd::<U1024>::from_be_hex(concat!(
    "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD1",
    "29024E088A67CC74020BBEA63B139B22514A08798E3404DD",
    "EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245",
    "E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED",
    "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381",
    "FFFFFFFFFFFFFFFF"
));

pub enum Transport {
    Plain,
    Aes(Zeroizing<[u8; KEY_BYTES]>),
}

pub struct Sealed {
    pub parameters: Vec<u8>,
    pub value: Zeroizing<Vec<u8>>,
}

fn invalid(what: &str) -> VaultError {
    VaultError::Invalid(what.to_string())
}

fn number(bytes: &[u8]) -> Result<U1024> {
    let trimmed = bytes
        .iter()
        .position(|b| *b != 0)
        .and_then(|at| bytes.get(at..))
        .unwrap_or_default();
    if trimmed.len() > GROUP_BYTES {
        return Err(invalid("the session public key is too long"));
    }
    let mut padded = Zeroizing::new([0u8; GROUP_BYTES]);
    let start = GROUP_BYTES - trimmed.len();
    padded
        .get_mut(start..)
        .ok_or_else(|| invalid("the session public key is too long"))?
        .copy_from_slice(trimmed);
    let repr = <U1024 as Encoding>::Repr::try_from(padded.as_slice())
        .map_err(|_| invalid("the session public key cannot be read"))?;
    Ok(U1024::from_be_bytes(repr))
}

fn bytes_of(n: &U1024) -> Zeroizing<Vec<u8>> {
    let raw = Zeroizing::new(Encoding::to_be_bytes(n));
    Zeroizing::new(raw.as_ref().to_vec())
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut out = Zeroizing::new([0u8; N]);
    getrandom::fill(out.as_mut_slice())
        .map_err(|e| VaultError::Invalid(format!("no randomness for the session: {e}")))?;
    Ok(out)
}

impl Transport {
    pub fn negotiate(algorithm: &str, input: &[u8]) -> Result<(Transport, Vec<u8>)> {
        match algorithm {
            PLAIN => Ok((Transport::Plain, Vec::new())),
            DH => Transport::agree(input),
            other => Err(VaultError::Invalid(format!(
                "the {other} session algorithm is not supported"
            ))),
        }
    }

    fn agree(peer: &[u8]) -> Result<(Transport, Vec<u8>)> {
        let params = FixedMontyParams::new_vartime(PRIME);
        let theirs = number(peer)?;
        let top = PRIME.get().wrapping_sub(&U1024::ONE);
        if theirs.cmp_vartime(&U1024::ONE).is_le() || theirs.cmp_vartime(&top).is_ge() {
            return Err(invalid("the session public key is out of range"));
        }
        let private_bytes = random::<GROUP_BYTES>()?;
        let private = Zeroizing::new(number(private_bytes.as_slice())?);
        let generator = FixedMontyForm::new(&U1024::from_u8(2), &params);
        let public = generator.pow(&private).retrieve();
        let agreed = Zeroizing::new(FixedMontyForm::new(&theirs, &params).pow(&private));
        let shared = Zeroizing::new(agreed.retrieve());
        let ikm = bytes_of(&shared);
        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        Hkdf::<Sha256>::new(None, &ikm)
            .expand(&[], key.as_mut_slice())
            .map_err(|_| invalid("the session key cannot be derived"))?;
        Ok((Transport::Aes(key), bytes_of(&public).to_vec()))
    }

    pub fn seal(&self, secret: &[u8]) -> Result<Sealed> {
        match self {
            Transport::Plain => Ok(Sealed {
                parameters: Vec::new(),
                value: Zeroizing::new(secret.to_vec()),
            }),
            Transport::Aes(key) => {
                let iv = random::<IV_BYTES>()?;
                let value =
                    cbc::Encryptor::<Aes128>::new_from_slices(key.as_slice(), iv.as_slice())
                        .map_err(|_| invalid("the session key has the wrong length"))?
                        .encrypt_padded_vec::<Pkcs7>(secret);
                Ok(Sealed {
                    parameters: iv.to_vec(),
                    value: Zeroizing::new(value),
                })
            }
        }
    }

    pub fn open(&self, parameters: &[u8], value: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if value.len() > MAX_SECRET_BYTES + IV_BYTES {
            return Err(invalid("the secret is too large"));
        }
        match self {
            Transport::Plain => Ok(Zeroizing::new(value.to_vec())),
            Transport::Aes(key) => {
                let mut buf = Zeroizing::new(value.to_vec());
                let n = cbc::Decryptor::<Aes128>::new_from_slices(key.as_slice(), parameters)
                    .map_err(|_| invalid("the secret parameters are not an AES-128 IV"))?
                    .decrypt_padded::<Pkcs7>(buf.as_mut_slice())
                    .map_err(|_| invalid("the secret cannot be decrypted"))?
                    .len();
                buf.truncate(n);
                Ok(buf)
            }
        }
    }
}
