use rot_kdbx::{Database, Entry, Value};
use zeroize::Zeroizing;

use crate::otp;
use crate::paths;
use crate::view::{self, NOTES, PASSWORD, STANDARD_FIELDS, TITLE, URL, USERNAME};

const MAX_DEPTH: usize = 8;

pub fn expand(db: &Database, entry: &Entry, text: &str, now: i64) -> Zeroizing<String> {
    Expander { db, now }.text(entry, text, 0)
}

pub fn placeholder(
    db: &Database,
    entry: &Entry,
    token: &str,
    now: i64,
) -> Option<Zeroizing<String>> {
    Expander { db, now }.token(entry, token, 0)
}

struct Expander<'a> {
    db: &'a Database,
    now: i64,
}

fn standard(letter: char) -> Option<&'static str> {
    match letter.to_ascii_uppercase() {
        'T' => Some(TITLE),
        'U' => Some(USERNAME),
        'P' => Some(PASSWORD),
        'A' => Some(URL),
        'N' => Some(NOTES),
        _ => None,
    }
}

fn prefixed<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .and_then(|_| text.get(prefix.len()..))
}

fn contains(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack.char_indices().any(|(at, _)| {
        haystack
            .as_bytes()
            .get(at..at + needle.len())
            .is_some_and(|window| window.eq_ignore_ascii_case(needle))
    })
}

fn custom(entry: &Entry) -> impl Iterator<Item = &(String, Value)> {
    entry
        .fields
        .iter()
        .filter(|(name, _)| !STANDARD_FIELDS.contains(&name.as_str()))
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

impl Expander<'_> {
    fn text(&self, entry: &Entry, text: &str, depth: usize) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::with_capacity(text.len()));
        if depth >= MAX_DEPTH {
            out.push_str(text);
            return out;
        }
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('{') {
            out.push_str(before);
            let expanded = after
                .split_once('}')
                .and_then(|(inner, tail)| Some((self.token(entry, inner, depth)?, tail)));
            match expanded {
                Some((value, tail)) => {
                    out.push_str(&value);
                    rest = tail;
                }
                None => {
                    out.push('{');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn field(&self, entry: &Entry, name: &str, depth: usize) -> Zeroizing<String> {
        match entry.field(name) {
            Some(value) => self.text(entry, value.as_str(), depth + 1),
            None => Zeroizing::new(String::new()),
        }
    }

    fn token(&self, entry: &Entry, inner: &str, depth: usize) -> Option<Zeroizing<String>> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let name = match inner.to_ascii_uppercase().as_str() {
            "TITLE" => Some(TITLE),
            "USERNAME" => Some(USERNAME),
            "PASSWORD" => Some(PASSWORD),
            "URL" => Some(URL),
            "NOTES" => Some(NOTES),
            _ => None,
        };
        if let Some(name) = name {
            return Some(self.field(entry, name, depth));
        }
        if inner.eq_ignore_ascii_case("TOTP") {
            let code = view::otp_spec(entry).map(|spec| otp::code(&spec, self.now).code);
            return Some(Zeroizing::new(code.unwrap_or_default()));
        }
        if let Some(name) = prefixed(inner, "S:") {
            return Some(self.field(entry, name, depth));
        }
        self.reference(prefixed(inner, "REF:")?, depth)
    }

    fn reference(&self, body: &str, depth: usize) -> Option<Zeroizing<String>> {
        let (spec, query) = body.split_once(':')?;
        let (wanted, search) = spec.split_once('@')?;
        let (wanted, search) = (single(wanted)?, single(search)?);
        if query.is_empty() {
            return None;
        }
        let mut found = None;
        self.db.walk_entries(&mut |_, candidate| {
            if found.is_none() && Self::matches(candidate, search, query) {
                found = Some(candidate);
            }
        });
        let target = found?;
        match wanted.to_ascii_uppercase() {
            'I' => Some(Zeroizing::new(paths::id_hex(target.uuid))),
            'O' => {
                let (_, value) = custom(target).next()?;
                Some(self.text(target, value.as_str(), depth + 1))
            }
            other => Some(self.field(target, standard(other)?, depth)),
        }
    }

    fn matches(entry: &Entry, search: char, query: &str) -> bool {
        match search.to_ascii_uppercase() {
            'I' => paths::parse_id(query) == Some(entry.uuid),
            'O' => custom(entry).any(|(_, v)| contains(v.as_str(), query)),
            other => standard(other)
                .and_then(|name| entry.field(name))
                .is_some_and(|v| contains(v.as_str(), query)),
        }
    }
}
