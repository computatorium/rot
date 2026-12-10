use data_encoding::{BASE32_NOPAD, BASE64, HEXLOWER_PERMISSIVE};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

const STEAM_ALPHABET: &[u8] = b"23456789BCDFGHJKMNPQRTVWXY";
const STEAM_DIGITS: u32 = 5;
const DEFAULT_DIGITS: u32 = 6;
const DEFAULT_PERIOD: u32 = 30;
const MIN_DIGITS: u32 = 4;
const MAX_DIGITS: u32 = 10;
const MAX_PERIOD: u32 = 86400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl Algorithm {
    pub const ALL: [Algorithm; 3] = [Algorithm::Sha1, Algorithm::Sha256, Algorithm::Sha512];

    pub fn name(self) -> &'static str {
        match self {
            Algorithm::Sha1 => "SHA1",
            Algorithm::Sha256 => "SHA256",
            Algorithm::Sha512 => "SHA512",
        }
    }

    pub fn parse(text: &str) -> Option<Algorithm> {
        let t: String = text
            .to_ascii_uppercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        match t.as_str() {
            "SHA1" | "HMACSHA1" => Some(Algorithm::Sha1),
            "SHA256" | "HMACSHA256" => Some(Algorithm::Sha256),
            "SHA512" | "HMACSHA512" => Some(Algorithm::Sha512),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub secret: Zeroizing<Vec<u8>>,
    pub digits: u32,
    pub period: u32,
    pub algorithm: Algorithm,
    pub steam: bool,
    pub issuer: String,
    pub account: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TotpCode {
    pub code: String,
    pub period: u32,
    pub valid_until: i64,
}

impl Spec {
    pub fn new(secret: Vec<u8>) -> Spec {
        Spec {
            secret: Zeroizing::new(secret),
            digits: DEFAULT_DIGITS,
            period: DEFAULT_PERIOD,
            algorithm: Algorithm::Sha1,
            steam: false,
            issuer: String::new(),
            account: String::new(),
        }
    }

    fn valid(self) -> Option<Spec> {
        let ok = !self.secret.is_empty()
            && (MIN_DIGITS..=MAX_DIGITS).contains(&self.digits)
            && (1..=MAX_PERIOD).contains(&self.period);
        ok.then_some(self)
    }
}

pub fn decode_base32(text: &str) -> Option<Vec<u8>> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_ascii_uppercase();
    BASE32_NOPAD.decode(clean.as_bytes()).ok()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = |k: usize| bytes.get(k).and_then(|c| char::from(*c).to_digit(16));
        match (b, hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b'+', _, _) => {
                out.push(b' ');
                i += 1;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn query_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k).to_ascii_lowercase(), percent_decode(v))
        })
        .collect()
}

fn find<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

pub fn parse_uri(uri: &str) -> Option<Spec> {
    let rest = uri.trim().strip_prefix("otpauth://")?;
    let (kind, rest) = rest.split_once('/')?;
    if !kind.eq_ignore_ascii_case("totp") {
        return None;
    }
    let (label, query) = rest.split_once('?').unwrap_or((rest, ""));
    let pairs = query_pairs(query);
    let label = percent_decode(label);
    let (label_issuer, account) = match label.split_once(':') {
        Some((i, a)) => (i.trim().to_string(), a.trim().to_string()),
        None => (String::new(), label.trim().to_string()),
    };
    let steam = find(&pairs, "encoder").is_some_and(|e| e.eq_ignore_ascii_case("steam"));
    let mut spec = Spec::new(decode_base32(find(&pairs, "secret")?)?);
    spec.steam = steam;
    spec.digits = match find(&pairs, "digits") {
        Some(d) => d.parse().ok()?,
        None if steam => STEAM_DIGITS,
        None => DEFAULT_DIGITS,
    };
    if let Some(p) = find(&pairs, "period") {
        spec.period = p.parse().ok()?;
    }
    if let Some(a) = find(&pairs, "algorithm") {
        spec.algorithm = Algorithm::parse(a)?;
    }
    spec.issuer = find(&pairs, "issuer")
        .map(str::to_string)
        .unwrap_or(label_issuer);
    spec.account = account;
    spec.valid()
}

fn parse_keeotp(text: &str) -> Option<Spec> {
    let pairs = query_pairs(text);
    let mut spec = Spec::new(decode_base32(find(&pairs, "key")?)?);
    spec.steam = find(&pairs, "type").is_some_and(|t| t.eq_ignore_ascii_case("steam"));
    spec.digits = match find(&pairs, "size") {
        Some(s) => s.parse().ok()?,
        None if spec.steam => STEAM_DIGITS,
        None => DEFAULT_DIGITS,
    };
    if let Some(s) = find(&pairs, "step") {
        spec.period = s.parse().ok()?;
    }
    if let Some(a) = find(&pairs, "otphashmode") {
        spec.algorithm = Algorithm::parse(a)?;
    }
    spec.valid()
}

fn parse_legacy(seed: &str, settings: Option<&str>) -> Option<Spec> {
    let mut spec = Spec::new(decode_base32(seed)?);
    if let Some(s) = settings {
        let (period, digits) = s.split_once(';')?;
        spec.period = period.trim().parse().ok()?;
        if digits.trim().eq_ignore_ascii_case("s") {
            spec.steam = true;
            spec.digits = STEAM_DIGITS;
        } else {
            spec.digits = digits.trim().parse().ok()?;
        }
    }
    spec.valid()
}

fn parse_timeotp(get: &dyn Fn(&str) -> Option<String>) -> Option<Spec> {
    let secret = if let Some(s) = get("TimeOtp-Secret-Base32") {
        decode_base32(&s)?
    } else if let Some(s) = get("TimeOtp-Secret-Hex") {
        HEXLOWER_PERMISSIVE.decode(s.trim().as_bytes()).ok()?
    } else if let Some(s) = get("TimeOtp-Secret-Base64") {
        BASE64.decode(s.trim().as_bytes()).ok()?
    } else {
        get("TimeOtp-Secret")?.into_bytes()
    };
    let mut spec = Spec::new(secret);
    if let Some(l) = get("TimeOtp-Length") {
        spec.digits = l.trim().parse().ok()?;
    }
    if let Some(p) = get("TimeOtp-Period") {
        spec.period = p.trim().parse().ok()?;
    }
    if let Some(a) = get("TimeOtp-Algorithm") {
        spec.algorithm = Algorithm::parse(&a)?;
    }
    spec.valid()
}

pub fn parse(fields: &[(String, &str)]) -> Option<Spec> {
    let get = |name: &str| {
        fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_string())
            .filter(|v| !v.trim().is_empty())
    };
    if let Some(otp) = get("otp") {
        let otp = otp.trim();
        return if otp.starts_with("otpauth://") {
            parse_uri(otp)
        } else {
            parse_keeotp(otp)
        };
    }
    if let Some(seed) = get("TOTP Seed") {
        return parse_legacy(&seed, get("TOTP Settings").as_deref());
    }
    parse_timeotp(&get)
}

fn mac(spec: &Spec, counter: u64) -> Option<Vec<u8>> {
    let msg = counter.to_be_bytes();
    let key = spec.secret.as_slice();
    Some(match spec.algorithm {
        Algorithm::Sha1 => {
            let mut m = <Hmac<Sha1> as KeyInit>::new_from_slice(key).ok()?;
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
        Algorithm::Sha256 => {
            let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).ok()?;
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
        Algorithm::Sha512 => {
            let mut m = <Hmac<Sha512> as KeyInit>::new_from_slice(key).ok()?;
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
    })
}

fn truncate(digest: &[u8]) -> u32 {
    let offset = digest.last().map_or(0, |b| usize::from(b & 0x0f));
    let word: [u8; 4] = digest
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .unwrap_or_default();
    u32::from_be_bytes(word) & 0x7fff_ffff
}

pub fn code(spec: &Spec, now: i64) -> TotpCode {
    let period = i64::from(spec.period.max(1));
    let step = now.div_euclid(period);
    let value = mac(spec, step.max(0) as u64)
        .map(|d| truncate(&d))
        .unwrap_or_default();
    let text = if spec.steam {
        let mut v = value;
        (0..STEAM_DIGITS)
            .map(|_| {
                let c = STEAM_ALPHABET
                    .get(v as usize % STEAM_ALPHABET.len())
                    .copied()
                    .unwrap_or(b'2');
                v /= STEAM_ALPHABET.len() as u32;
                char::from(c)
            })
            .collect()
    } else {
        let modulus = 10u64.pow(spec.digits);
        format!(
            "{:0width$}",
            u64::from(value) % modulus,
            width = spec.digits as usize
        )
    };
    TotpCode {
        code: text,
        period: spec.period,
        valid_until: (step + 1) * period,
    }
}

pub fn to_otpauth(spec: &Spec) -> String {
    let secret = BASE32_NOPAD.encode(spec.secret.as_slice());
    let label = match (spec.issuer.is_empty(), spec.account.is_empty()) {
        (true, _) => percent_encode(&spec.account),
        (false, true) => percent_encode(&spec.issuer),
        (false, false) => format!(
            "{}:{}",
            percent_encode(&spec.issuer),
            percent_encode(&spec.account)
        ),
    };
    let mut uri = format!("otpauth://totp/{label}?secret={secret}");
    if !spec.issuer.is_empty() {
        uri.push_str(&format!("&issuer={}", percent_encode(&spec.issuer)));
    }
    if spec.steam {
        uri.push_str("&encoder=steam");
    }
    uri.push_str(&format!(
        "&algorithm={}&digits={}&period={}",
        spec.algorithm.name(),
        if spec.steam {
            STEAM_DIGITS
        } else {
            spec.digits
        },
        spec.period
    ));
    uri
}
