use std::collections::HashSet;
use std::sync::OnceLock;

const TWO_FACTOR: &str = include_str!("../data/twofactor.txt");
const MAX_URL: usize = 4096;

fn two_factor() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        TWO_FACTOR
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect()
    })
}

pub fn scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.trim().split_once("://")?;
    Some(scheme.to_ascii_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    pub host: String,
    pub port: Option<u16>,
}

pub fn authority(url: &str) -> Option<Authority> {
    let url = url.trim();
    if url.is_empty() || url.len() > MAX_URL {
        return None;
    }
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (host, after) = v6.split_once(']')?;
        (host, after.strip_prefix(':'))
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        Some(p) if !p.is_empty() => Some(p.parse().ok()?),
        _ => None,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(Authority { host, port })
}

pub fn host(url: &str) -> Option<String> {
    authority(url).map(|a| a.host)
}

pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "https" => Some(443),
        "http" => Some(80),
        _ => None,
    }
}

pub fn insecure(url: &str) -> bool {
    scheme(url).is_some_and(|s| s == "http" || s == "ftp") && host(url).is_some_and(|h| !local(&h))
}

fn local(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".lan")
        || host.ends_with(".home.arpa")
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host == "::1"
}

pub fn suffixes(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, rest)| rest))
        .filter(|h| h.contains('.'))
}

pub fn offers_two_factor(url: &str) -> bool {
    host(url).is_some_and(|h| suffixes(&h).any(|s| two_factor().contains(s)))
}

pub fn same_host(stored: &Authority, origin_host: &str, subdomains: bool) -> bool {
    origin_host == stored.host
        || (subdomains
            && origin_host
                .strip_suffix(stored.host.as_str())
                .is_some_and(|rest| rest.ends_with('.')))
}
