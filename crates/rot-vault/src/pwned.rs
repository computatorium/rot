use std::collections::HashMap;

use data_encoding::HEXUPPER;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use sha1::{Digest, Sha1};

use crate::error::{Result, VaultError};

const ENDPOINT: &str = "https://api.pwnedpasswords.com/range/";
const PREFIX_LEN: usize = 5;
const TIMEOUT_SECONDS: &str = "15";

#[derive(Default)]
pub struct Cache {
    ranges: HashMap<String, Vec<(String, u64)>>,
}

impl Cache {
    pub fn new() -> Cache {
        Cache::default()
    }

    pub fn count(&mut self, password: &str, cancel: &CancelToken) -> Result<u64> {
        let digest = HEXUPPER.encode(Sha1::digest(password.as_bytes()).as_slice());
        let prefix = digest.get(..PREFIX_LEN).unwrap_or_default();
        let suffix = digest.get(PREFIX_LEN..).unwrap_or_default();
        if !self.ranges.contains_key(prefix) {
            let range = fetch(prefix, cancel)?;
            self.ranges.insert(prefix.to_string(), range);
        }
        Ok(self
            .ranges
            .get(prefix)
            .and_then(|r| r.iter().find(|(s, _)| s == suffix))
            .map_or(0, |(_, n)| *n))
    }
}

fn fetch(prefix: &str, cancel: &CancelToken) -> Result<Vec<(String, u64)>> {
    let network = |e: String| VaultError::Network(format!("Have I Been Pwned lookup failed: {e}"));
    let cmd = Cmd::tool("curl")
        .map_err(|e| network(format!("{e:#}")))?
        .args(["-sfL", "--max-time", TIMEOUT_SECONDS])
        .args(["-H", "Add-Padding: true"])
        .arg(format!("{ENDPOINT}{prefix}"));
    let done = cmd.capture(cancel).map_err(|e| network(format!("{e:#}")))?;
    if !done.success() {
        return Err(network(done.describe_failure("curl")));
    }
    Ok(done
        .stdout_str()
        .lines()
        .filter_map(|line| {
            let (suffix, count) = line.trim().split_once(':')?;
            let count: u64 = count.trim().parse().ok()?;
            (count > 0).then(|| (suffix.trim().to_ascii_uppercase(), count))
        })
        .collect())
}
