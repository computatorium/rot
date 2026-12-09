use std::path::PathBuf;

use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil::{atomic_write, read_capped, xdg_state_home};
use rot_sys::process::Cmd;

const FEED: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";
const CACHE_MAX: u64 = 1 << 20;
const SYMBOLS: [(&str, &str); 4] = [("EUR", "€"), ("USD", "$"), ("GBP", "£"), ("JPY", "¥")];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rates {
    pub date: String,
    list: Vec<(String, String)>,
}

pub struct Fetched(pub Result<Rates, String>);

fn cache_path() -> Result<PathBuf> {
    Ok(xdg_state_home()?.join("rot/calculate/rates.txt"))
}

fn plain_number(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && s.bytes().filter(|b| *b == b'.').count() <= 1
}

fn iso_date(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for q in ['\'', '"'] {
        let key = format!("{name}={q}");
        if let Some(at) = tag.find(&key) {
            let rest = tag.get(at + key.len()..)?;
            return rest.split(q).next();
        }
    }
    None
}

impl Rates {
    pub fn parse_feed(xml: &str) -> Result<Rates> {
        let mut date = String::new();
        let mut list = vec![("EUR".to_string(), "1".to_string())];
        for tag in xml.split('<') {
            if let Some(t) = attr(tag, "time").filter(|t| iso_date(t)) {
                date = t.to_string();
            }
            if let (Some(c), Some(r)) = (attr(tag, "currency"), attr(tag, "rate"))
                && c.len() == 3
                && c.bytes().all(|b| b.is_ascii_uppercase())
                && plain_number(r)
            {
                list.push((c.to_string(), r.to_string()));
            }
        }
        if date.is_empty() || list.len() < 2 {
            bail!("the exchange rate feed has no rates");
        }
        Ok(Rates { date, list })
    }

    fn parse_cache(text: &str) -> Option<Rates> {
        let mut lines = text.lines();
        let date = lines.next()?.to_string();
        if !iso_date(&date) {
            return None;
        }
        let mut list = Vec::new();
        for l in lines {
            let (c, r) = l.split_once(' ')?;
            if c.len() != 3 || !plain_number(r) {
                return None;
            }
            list.push((c.to_string(), r.to_string()));
        }
        (!list.is_empty()).then_some(Rates { date, list })
    }

    pub fn load() -> Option<Rates> {
        let text = read_capped(&cache_path().ok()?, CACHE_MAX).ok()?;
        Rates::parse_cache(&text)
    }

    fn store(&self) -> Result<()> {
        let mut text = format!("{}\n", self.date);
        for (c, r) in &self.list {
            text.push_str(&format!("{c} {r}\n"));
        }
        atomic_write(&cache_path()?, text.as_bytes(), 0o644)
    }

    pub fn fetch() -> Fetched {
        Fetched(Rates::download().map_err(|e| format!("{e:#}")))
    }

    fn download() -> Result<Rates> {
        let out = Cmd::tool("curl")?
            .args([
                "-fsSL",
                "--max-time",
                "20",
                "--max-filesize",
                "1M",
                "--proto",
                "=https",
                FEED,
            ])
            .capture(&CancelToken::new())?;
        if !out.success() {
            bail!(out.describe_failure("fetching exchange rates"));
        }
        let rates = Rates::parse_feed(&out.stdout_str())?;
        rates.store()?;
        Ok(rates)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, Option<&str>, &str)> {
        self.list.iter().map(|(c, r)| {
            let symbol = SYMBOLS.iter().find(|(k, _)| k == c).map(|(_, s)| *s);
            (c.as_str(), symbol, r.as_str())
        })
    }
}
