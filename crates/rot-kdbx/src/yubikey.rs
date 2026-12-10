use std::time::{Duration, Instant};

use data_encoding::HEXLOWER_PERMISSIVE;
use rot_sys::process::Cmd;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::key::ChallengeResponse;

const CHALLENGE_LEN: usize = 64;
const RESPONSE_LEN: usize = 20;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    One,
    Two,
}

impl Slot {
    pub fn number(self) -> u8 {
        match self {
            Slot::One => 1,
            Slot::Two => 2,
        }
    }

    pub fn from_number(n: u8) -> Option<Slot> {
        match n {
            1 => Some(Slot::One),
            2 => Some(Slot::Two),
            _ => None,
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Slot::One => "-1",
            Slot::Two => "-2",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
    pub serial: Option<u32>,
    pub version: String,
    pub slot_one: bool,
    pub slot_two: bool,
}

impl KeyInfo {
    pub fn configured(&self, slot: Slot) -> bool {
        match slot {
            Slot::One => self.slot_one,
            Slot::Two => self.slot_two,
        }
    }
}

#[derive(Clone, Debug)]
pub struct YubiKey {
    slot: Slot,
    timeout: Duration,
    touch: bool,
}

impl YubiKey {
    pub fn new(slot: Slot) -> YubiKey {
        YubiKey {
            slot,
            timeout: DEFAULT_TIMEOUT,
            touch: true,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> YubiKey {
        self.timeout = timeout;
        self
    }

    pub fn with_touch(mut self, touch: bool) -> YubiKey {
        self.touch = touch;
        self
    }

    pub fn slot(&self) -> Slot {
        self.slot
    }
}

fn pad(seed: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(seed.to_vec());
    if let Some(n) = CHALLENGE_LEN.checked_sub(out.len()).filter(|n| *n > 0) {
        out.resize(CHALLENGE_LEN, n as u8);
    }
    out
}

fn tool_error(e: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("YubiKey: {e}"))
}

impl ChallengeResponse for YubiKey {
    fn respond(&self, challenge: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let hex = HEXLOWER_PERMISSIVE.encode(&pad(challenge));
        let mut cmd = Cmd::tool("ykchalresp")
            .map_err(tool_error)?
            .arg(self.slot.flag())
            .arg("-H")
            .arg("-x");
        if !self.touch {
            cmd = cmd.arg("-N");
        }
        let deadline = Instant::now() + self.timeout;
        let mut done = cmd
            .arg(hex)
            .capture_until(&|| Instant::now() >= deadline)
            .map_err(tool_error)?;
        let stdout = Zeroizing::new(std::mem::take(&mut done.stdout));
        if done.cancelled {
            return Err(Error::Unsupported(
                "YubiKey: timed out waiting for the key or its touch".into(),
            ));
        }
        if !done.success() {
            let what = if self.touch {
                "the challenge-response"
            } else {
                "the challenge-response (the slot may need a touch)"
            };
            return Err(tool_error(done.describe_failure(what)));
        }
        let text = String::from_utf8_lossy(&stdout);
        let response = Zeroizing::new(
            HEXLOWER_PERMISSIVE
                .decode(text.trim().as_bytes())
                .map_err(|_| tool_error("unreadable response"))?,
        );
        if response.len() != RESPONSE_LEN {
            return Err(tool_error("unexpected response length"));
        }
        Ok(response)
    }

    fn label(&self) -> String {
        format!("YubiKey slot {}", self.slot.number())
    }
}

pub fn detect() -> Result<Option<KeyInfo>> {
    let done = Cmd::tool("ykinfo")
        .map_err(tool_error)?
        .arg("-a")
        .capture_until(&|| false)
        .map_err(tool_error)?;
    if !done.success() {
        return Ok(None);
    }
    let text = done.stdout_str();
    let value = |name: &str| {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.trim() == name).then(|| v.trim().to_string())
        })
    };
    let configured = |name: &str| {
        value(name)
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|v| v != 0)
    };
    Ok(Some(KeyInfo {
        serial: value("serial").and_then(|v| v.parse().ok()),
        version: value("version").unwrap_or_default(),
        slot_one: configured("slot1_status"),
        slot_two: configured("slot2_status"),
    }))
}
