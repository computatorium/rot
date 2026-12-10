use std::fmt;
use std::time::{Duration, Instant};

use aes::Aes256;
use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};
use rot_sys::sysconf::physical_memory;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{sha256, sha256_secret};
use crate::error::{Error, Result, random, random_fill};
use crate::vdict::{Variant, VariantDict};

const UUID_AES: [u8; 16] = [
    0xc9, 0xd9, 0xf3, 0x9a, 0x62, 0x8a, 0x44, 0x60, 0xbf, 0x74, 0x0d, 0x08, 0xc1, 0x8a, 0x4f, 0xea,
];
const UUID_ARGON2D: [u8; 16] = [
    0xef, 0x63, 0x6d, 0xdf, 0x8c, 0x29, 0x44, 0x4b, 0x91, 0xf7, 0xa9, 0xa4, 0x03, 0xe3, 0x0a, 0x0c,
];
const UUID_ARGON2ID: [u8; 16] = [
    0x9e, 0x29, 0x8b, 0x19, 0x56, 0xdb, 0x47, 0x73, 0xb2, 0x3d, 0xfc, 0x3e, 0xc6, 0xf0, 0xa1, 0xe6,
];

const DEFAULT_MEMORY: u64 = 64 << 20;
const MAX_PARALLELISM: usize = 4;
const LIMIT_MEMORY: u64 = 4 << 30;
const LIMIT_PARALLELISM: u32 = 256;
const LIMIT_ITERATIONS: u64 = 1000;
const LIMIT_AES_ROUNDS: u64 = 1 << 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Argon2Variant {
    D,
    Id,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Kdf {
    Aes {
        seed: [u8; 32],
        rounds: u64,
    },
    Argon2 {
        variant: Argon2Variant,
        salt: Vec<u8>,
        parallelism: u32,
        memory: u64,
        iterations: u64,
        version: u32,
        secret: Option<Vec<u8>>,
        assoc: Option<Vec<u8>>,
    },
}

impl fmt::Debug for Kdf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kdf::Aes { rounds, .. } => write!(f, "Kdf::Aes({rounds} rounds)"),
            Kdf::Argon2 {
                variant,
                parallelism,
                memory,
                iterations,
                ..
            } => write!(
                f,
                "Kdf::Argon2({variant:?}, {memory} bytes, {iterations} iterations, {parallelism} lanes)"
            ),
        }
    }
}

impl Kdf {
    pub fn default_argon2id() -> Result<Kdf> {
        let lanes = std::thread::available_parallelism().map_or(1, |n| n.get());
        let mut kdf = Kdf::Argon2 {
            variant: Argon2Variant::Id,
            salt: random::<32>()?.to_vec(),
            parallelism: u32::try_from(lanes.min(MAX_PARALLELISM)).unwrap_or(1),
            memory: DEFAULT_MEMORY,
            iterations: 2,
            version: 0x13,
            secret: None,
            assoc: None,
        };
        kdf.calibrate(Duration::from_secs(1));
        Ok(kdf)
    }

    pub fn calibrate(&mut self, target: Duration) {
        let probe: u64 = match self {
            Kdf::Aes { .. } => 200_000,
            Kdf::Argon2 { .. } => 3,
        };
        let mut trial = self.clone();
        match &mut trial {
            Kdf::Aes { rounds, .. } => *rounds = probe,
            Kdf::Argon2 { iterations, .. } => *iterations = probe,
        }
        let start = Instant::now();
        if trial.transform(&[0u8; 32]).is_err() {
            return;
        }
        let per_unit = start.elapsed().as_secs_f64() / probe as f64;
        if per_unit <= 0.0 {
            return;
        }
        let wanted = ((target.as_secs_f64() / per_unit) as u64).max(1);
        match self {
            Kdf::Aes { rounds, .. } => *rounds = wanted.clamp(10_000, LIMIT_AES_ROUNDS),
            Kdf::Argon2 { iterations, .. } => *iterations = wanted.clamp(2, LIMIT_ITERATIONS),
        }
    }

    pub fn reseed(&mut self) -> Result<()> {
        match self {
            Kdf::Aes { seed, .. } => random_fill(seed),
            Kdf::Argon2 { salt, .. } => {
                *salt = random::<32>()?.to_vec();
                Ok(())
            }
        }
    }

    pub(crate) fn from_dict(dict: &VariantDict) -> Result<Kdf> {
        let uuid = dict
            .bytes("$UUID")
            .ok_or(Error::Corrupt("missing kdf identifier"))?;
        if uuid == UUID_AES {
            let seed: [u8; 32] = dict
                .bytes("S")
                .and_then(|s| s.try_into().ok())
                .ok_or(Error::Corrupt("aes-kdf seed"))?;
            let rounds = dict.u64("R").ok_or(Error::Corrupt("aes-kdf rounds"))?;
            return Kdf::Aes { seed, rounds }.checked();
        }
        let variant = if uuid == UUID_ARGON2D {
            Argon2Variant::D
        } else if uuid == UUID_ARGON2ID {
            Argon2Variant::Id
        } else {
            return Err(Error::Unsupported("unknown key derivation function".into()));
        };
        let salt = dict
            .bytes("S")
            .ok_or(Error::Corrupt("argon2 salt"))?
            .to_vec();
        Kdf::Argon2 {
            variant,
            salt,
            parallelism: dict.u32("P").ok_or(Error::Corrupt("argon2 parallelism"))?,
            memory: dict.u64("M").ok_or(Error::Corrupt("argon2 memory"))?,
            iterations: dict.u64("I").ok_or(Error::Corrupt("argon2 iterations"))?,
            version: dict.u32("V").unwrap_or(0x13),
            secret: dict.bytes("K").map(<[u8]>::to_vec),
            assoc: dict.bytes("A").map(<[u8]>::to_vec),
        }
        .checked()
    }

    pub(crate) fn checked(self) -> Result<Kdf> {
        match &self {
            Kdf::Aes { rounds, .. } => {
                if *rounds > LIMIT_AES_ROUNDS {
                    return Err(Error::Unsupported(format!(
                        "the key derivation needs {rounds} AES rounds, more than the limit of {LIMIT_AES_ROUNDS}"
                    )));
                }
            }
            Kdf::Argon2 {
                parallelism,
                memory,
                iterations,
                ..
            } => {
                let limit = LIMIT_MEMORY.min(physical_memory() / 2);
                if *memory > limit {
                    return Err(Error::Unsupported(format!(
                        "the key derivation needs {} MiB of memory, more than the limit of {} MiB on this computer",
                        memory >> 20,
                        limit >> 20
                    )));
                }
                if *parallelism > LIMIT_PARALLELISM {
                    return Err(Error::Unsupported(format!(
                        "the key derivation needs {parallelism} threads, more than the limit of {LIMIT_PARALLELISM}"
                    )));
                }
                if *iterations > LIMIT_ITERATIONS {
                    return Err(Error::Unsupported(format!(
                        "the key derivation needs {iterations} iterations, more than the limit of {LIMIT_ITERATIONS}"
                    )));
                }
            }
        }
        Ok(self)
    }

    pub(crate) fn to_dict(&self) -> VariantDict {
        let mut d = VariantDict::new();
        match self {
            Kdf::Aes { seed, rounds } => {
                d.set("$UUID", Variant::Bytes(UUID_AES.to_vec()));
                d.set("R", Variant::U64(*rounds));
                d.set("S", Variant::Bytes(seed.to_vec()));
            }
            Kdf::Argon2 {
                variant,
                salt,
                parallelism,
                memory,
                iterations,
                version,
                secret,
                assoc,
            } => {
                let id = match variant {
                    Argon2Variant::D => UUID_ARGON2D,
                    Argon2Variant::Id => UUID_ARGON2ID,
                };
                d.set("$UUID", Variant::Bytes(id.to_vec()));
                d.set("S", Variant::Bytes(salt.clone()));
                d.set("P", Variant::U32(*parallelism));
                d.set("M", Variant::U64(*memory));
                d.set("I", Variant::U64(*iterations));
                d.set("V", Variant::U32(*version));
                if let Some(k) = secret {
                    d.set("K", Variant::Bytes(k.clone()));
                }
                if let Some(a) = assoc {
                    d.set("A", Variant::Bytes(a.clone()));
                }
            }
        }
        d
    }

    pub(crate) fn seed(&self) -> &[u8] {
        match self {
            Kdf::Aes { seed, .. } => seed,
            Kdf::Argon2 { salt, .. } => salt,
        }
    }

    pub(crate) fn fingerprint(&self) -> Result<[u8; 32]> {
        Ok(sha256(&[&self.to_dict().to_bytes()?]))
    }

    pub(crate) fn transform(&self, composite: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
        match self {
            Kdf::Aes { seed, rounds } => {
                let cipher =
                    Aes256::new_from_slice(seed).map_err(|_| Error::Corrupt("aes-kdf seed"))?;
                let mut blocks: [Array<u8, aes::cipher::consts::U16>; 2] =
                    [Array::default(), Array::default()];
                let (halves, _) = composite.as_chunks::<16>();
                for (block, chunk) in blocks.iter_mut().zip(halves) {
                    block.copy_from_slice(chunk);
                }
                for _ in 0..*rounds {
                    cipher.encrypt_blocks(&mut blocks);
                }
                let mut joined = Zeroizing::new([0u8; 32]);
                let (out, _) = joined.as_chunks_mut::<16>();
                for (dst, block) in out.iter_mut().zip(blocks.iter_mut()) {
                    dst.copy_from_slice(block);
                    block.as_mut_slice().zeroize();
                }
                Ok(sha256_secret(&[joined.as_slice()]))
            }
            Kdf::Argon2 {
                variant,
                salt,
                parallelism,
                memory,
                iterations,
                version,
                secret,
                assoc,
            } => {
                let fail = |e: argon2::Error| Error::Unsupported(format!("argon2: {e}"));
                let m_cost = u32::try_from(memory / 1024)
                    .map_err(|_| Error::Unsupported("argon2 memory too large".into()))?;
                let t_cost = u32::try_from(*iterations)
                    .map_err(|_| Error::Unsupported("argon2 iterations too large".into()))?;
                let mut builder = ParamsBuilder::new();
                builder
                    .m_cost(m_cost)
                    .t_cost(t_cost)
                    .p_cost(*parallelism)
                    .output_len(32);
                if let Some(a) = assoc {
                    let data = AssociatedData::new(a).map_err(|_| {
                        Error::Unsupported("argon2 associated data too long".into())
                    })?;
                    builder.data(data);
                }
                let params = builder.build().map_err(fail)?;
                let algorithm = match variant {
                    Argon2Variant::D => Algorithm::Argon2d,
                    Argon2Variant::Id => Algorithm::Argon2id,
                };
                let version = Version::try_from(*version).map_err(fail)?;
                let ctx = match secret {
                    Some(k) => {
                        Argon2::new_with_secret(k, algorithm, version, params).map_err(fail)?
                    }
                    None => Argon2::new(algorithm, version, params),
                };
                let mut out = Zeroizing::new([0u8; 32]);
                ctx.hash_password_into(composite, salt, out.as_mut_slice())
                    .map_err(fail)?;
                Ok(out)
            }
        }
    }
}
