use std::fmt;
use std::sync::{Arc, Mutex};

use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::crypto::{sha256, sha256_secret};
use crate::error::{Error, Result};
use crate::kdf::Kdf;
use crate::keyfile;

pub trait ChallengeResponse: Send + Sync {
    fn respond(&self, challenge: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
    fn label(&self) -> String;
}

type TransformCache = Option<([u8; 32], Zeroizing<[u8; 32]>)>;

const SEALED_LEN: usize = 65;

#[derive(Default)]
pub struct CompositeKey {
    password: Option<Zeroizing<[u8; 32]>>,
    key_file: Option<Zeroizing<[u8; 32]>>,
    challenge: Option<Arc<dyn ChallengeResponse>>,
    cache: Mutex<TransformCache>,
}

impl fmt::Debug for CompositeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompositeKey")
            .field("password", &self.password.is_some())
            .field("key_file", &self.key_file.is_some())
            .field("challenge", &self.challenge.as_ref().map(|c| c.label()))
            .finish()
    }
}

impl Clone for CompositeKey {
    fn clone(&self) -> Self {
        CompositeKey {
            password: self.password.clone(),
            key_file: self.key_file.clone(),
            challenge: self.challenge.clone(),
            cache: Mutex::new(self.cache.lock().map_or(None, |c| c.clone())),
        }
    }
}

impl CompositeKey {
    pub fn new() -> Self {
        CompositeKey::default()
    }

    pub fn with_password(mut self, password: &Secret) -> Self {
        self.password = Some(sha256_secret(&[password.expose().as_bytes()]));
        self.reset_cache();
        self
    }

    pub fn with_key_file(mut self, bytes: &[u8]) -> Result<Self> {
        self.key_file = Some(keyfile::derive(bytes)?);
        self.reset_cache();
        Ok(self)
    }

    pub fn with_challenge(mut self, challenge: Arc<dyn ChallengeResponse>) -> Self {
        self.challenge = Some(challenge);
        self
    }

    pub fn sealed(&self) -> Option<Zeroizing<Vec<u8>>> {
        if self.challenge.is_some() || (self.password.is_none() && self.key_file.is_none()) {
            return None;
        }
        let mut out = Zeroizing::new(Vec::with_capacity(SEALED_LEN));
        out.push(u8::from(self.password.is_some()) | (u8::from(self.key_file.is_some()) << 1));
        out.extend_from_slice(self.password.as_deref().map_or(&[0u8; 32], |p| p));
        out.extend_from_slice(self.key_file.as_deref().map_or(&[0u8; 32], |k| k));
        Some(out)
    }

    pub fn from_sealed(bytes: &[u8]) -> Result<Self> {
        let (&flags, rest) = bytes
            .split_first()
            .filter(|_| bytes.len() == SEALED_LEN)
            .ok_or(Error::Corrupt("sealed key has the wrong length"))?;
        let (password, key_file) = rest
            .split_at_checked(32)
            .ok_or(Error::Corrupt("sealed key has the wrong length"))?;
        let part = |on: bool, raw: &[u8]| -> Result<Option<Zeroizing<[u8; 32]>>> {
            if !on {
                return Ok(None);
            }
            let mut out = Zeroizing::new([0u8; 32]);
            out.copy_from_slice(raw);
            Ok(Some(out))
        };
        let key = CompositeKey {
            password: part(flags & 1 != 0, password)?,
            key_file: part(flags & 2 != 0, key_file)?,
            ..CompositeKey::default()
        };
        if key.is_empty() || flags > 3 {
            return Err(Error::Corrupt("sealed key is empty"));
        }
        Ok(key)
    }

    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.key_file.is_none() && self.challenge.is_none()
    }

    fn reset_cache(&mut self) {
        if let Ok(mut c) = self.cache.lock() {
            *c = None;
        }
    }

    fn composite(&self, challenge: Option<&[u8; 32]>) -> Zeroizing<[u8; 32]> {
        let mut parts: Vec<&[u8]> = Vec::new();
        if let Some(p) = &self.password {
            parts.push(p.as_slice());
        }
        if let Some(k) = &self.key_file {
            parts.push(k.as_slice());
        }
        if let Some(c) = challenge {
            parts.push(c.as_slice());
        }
        sha256_secret(&parts)
    }

    pub(crate) fn transformed(&self, kdf: &Kdf, legacy: bool) -> Result<Zeroizing<[u8; 32]>> {
        let print = sha256(&[&kdf.fingerprint()?, &[u8::from(legacy)]]);
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| Error::Corrupt("key cache poisoned"))?;
        if let Some((p, t)) = cache.as_ref()
            && *p == print
        {
            return Ok(t.clone());
        }
        let challenge = if legacy {
            None
        } else {
            self.challenge_hash(kdf.seed())?
        };
        let t = kdf.transform(&self.composite(challenge.as_deref()))?;
        *cache = Some((print, t.clone()));
        Ok(t)
    }

    pub(crate) fn challenge_hash(&self, seed: &[u8]) -> Result<Option<Zeroizing<[u8; 32]>>> {
        match &self.challenge {
            Some(c) => {
                let response = c.respond(seed)?;
                Ok(Some(sha256_secret(&[response.as_slice()])))
            }
            None => Ok(None),
        }
    }
}
