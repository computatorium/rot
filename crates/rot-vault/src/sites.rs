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

pub fn host(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() || url.len() > MAX_URL {
        return None;
    }
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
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

pub fn same_site(stored: &str, origin_host: &str) -> bool {
    host(stored).is_some_and(|h| {
        let h = h.strip_prefix("www.").unwrap_or(&h);
        origin_host == h || origin_host.ends_with(&format!(".{h}"))
    })
}
