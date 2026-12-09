//! The time zones a place can be: every IANA zone in
//! `/usr/share/zoneinfo/tzdata.zi`, with city names from `zone1970.tab`.

use std::collections::{BTreeMap, BTreeSet};

const ZONEINFO: &str = "/usr/share/zoneinfo";
/// The areas of the tz database that name places (the rest is legacy).
const AREAS: [&str; 10] = [
    "Africa",
    "America",
    "Antarctica",
    "Arctic",
    "Asia",
    "Atlantic",
    "Australia",
    "Europe",
    "Indian",
    "Pacific",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    /// `America/Argentina/Buenos_Aires`
    pub name: String,
    /// `Buenos Aires`
    pub city: String,
    /// `America/Argentina`
    pub area: String,
    /// What `zone1970.tab` says about it (`Mountain (most areas)`), or "".
    pub note: String,
    /// Lowercase text a search matches against.
    haystack: String,
}

impl Zone {
    fn new(name: &str, note: &str) -> Zone {
        let (area, last) = name.rsplit_once('/').unwrap_or(("", name));
        let city = last.replace('_', " ");
        let haystack = format!("{} {city} {note}", name.replace('_', " ")).to_lowercase();
        Zone {
            name: name.to_owned(),
            city,
            area: area.replace('_', " "),
            note: note.to_owned(),
            haystack,
        }
    }

    /// Every word of `needle` occurs in the name, city or note.
    pub fn matches(&self, needle: &str) -> bool {
        needle
            .to_lowercase()
            .split_whitespace()
            .all(|w| self.haystack.contains(w))
    }
}

/// The zone names of a `tzdata.zi` (`Z name …` zones and `L target name`
/// links) that name a place, plus `UTC`.
fn names(zi: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    out.insert("UTC".to_owned());
    for line in zi.lines() {
        let mut w = line.split_whitespace();
        let name = match (w.next(), w.next(), w.next()) {
            (Some("Z"), Some(n), _) => n,
            (Some("L"), Some(_), Some(n)) => n,
            _ => continue,
        };
        if name
            .split_once('/')
            .is_some_and(|(area, _)| AREAS.contains(&area))
        {
            out.insert(name.to_owned());
        }
    }
    out
}

/// Zone name → comment of `zone1970.tab` (`CC<TAB>coordinates<TAB>TZ<TAB>comment`).
fn notes(tab: &str) -> BTreeMap<String, String> {
    tab.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (_, _, tz) = (f.next()?, f.next()?, f.next()?);
            Some((tz.to_owned(), f.next().unwrap_or("").trim().to_owned()))
        })
        .collect()
}

/// The zones of the two files' texts, sorted by name.
pub fn parse(zi: &str, tab: &str) -> Vec<Zone> {
    let notes = notes(tab);
    names(zi)
        .iter()
        .map(|n| Zone::new(n, notes.get(n).map_or("", String::as_str)))
        .collect()
}

/// The zones of this system (empty without tzdata).
pub fn load() -> Vec<Zone> {
    let read = |f: &str| {
        rot_sys::fsutil::read_capped(std::path::Path::new(&format!("{ZONEINFO}/{f}")), 1 << 20)
            .unwrap_or_default()
    };
    parse(&read("tzdata.zi"), &read("zone1970.tab"))
}

/// Indices into `zones` matching `needle` (all of them for an empty one).
pub fn filter(zones: &[Zone], needle: &str) -> Vec<usize> {
    zones
        .iter()
        .enumerate()
        .filter(|(_, z)| z.matches(needle))
        .map(|(i, _)| i)
        .collect()
}

/// The place name for a zone not in the list (a hand-edited state file).
pub fn city_of(name: &str) -> String {
    Zone::new(name, "").city
}

