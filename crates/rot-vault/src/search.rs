use std::cmp::Reverse;

use rot_kdbx::Uuid;
use rot_search::Field;

use crate::paths;
use crate::view::EntrySummary;

pub struct Index {
    rows: Vec<(EntrySummary, String)>,
    finder: rot_search::Index,
}

impl Index {
    pub fn new(rows: Vec<(EntrySummary, String)>) -> Index {
        let mut finder = rot_search::Index::new();
        for (i, (s, notes)) in rows.iter().enumerate() {
            let keywords = std::iter::once(s.username.as_str())
                .chain(s.tags.iter().map(String::as_str))
                .chain(s.urls.iter().map(String::as_str))
                .map(|k| (Field::Keywords, k));
            let parts = std::iter::once((Field::Title, s.title.as_str()))
                .chain(keywords)
                .chain([
                    (Field::Description, notes.as_str()),
                    (Field::Crumb, s.path.as_str()),
                ]);
            finder.add(i as u32, parts);
        }
        Index { rows, finder }
    }
}

type Hit<'a> = (Reverse<u32>, Reverse<bool>, Reverse<u64>, &'a str, Uuid);

#[derive(Default)]
struct Parsed {
    text: Vec<String>,
    paths: Vec<String>,
    tags: Vec<String>,
    users: Vec<String>,
    urls: Vec<String>,
    folders: Vec<String>,
    states: Vec<String>,
}

fn parse(query: &str) -> Parsed {
    let mut p = Parsed::default();
    for token in query.split_whitespace() {
        let lower = token.to_lowercase();
        let rest = |prefix: &str| lower.strip_prefix(prefix).map(str::to_string);
        if let Some(v) = rest("tag:") {
            p.tags.push(v);
        } else if let Some(v) = rest("user:") {
            p.users.push(v);
        } else if let Some(v) = rest("url:") {
            p.urls.push(v);
        } else if let Some(v) = rest("in:") {
            p.folders.push(v);
        } else if let Some(v) = rest("is:") {
            p.states.push(v);
        } else if token.contains('/') {
            p.paths.push(lower);
        } else {
            p.text.push(token.to_string());
        }
    }
    p
}

fn state_matches(s: &EntrySummary, state: &str) -> bool {
    match state {
        "weak" => s.flags.weak,
        "reused" => s.flags.reused,
        "old" => s.flags.old,
        "expired" => s.flags.expired,
        "expiring" => s.flags.expiring,
        "fav" | "favourite" | "favorite" => s.favourite,
        "totp" | "otp" => s.has_totp,
        "passkey" => s.has_passkey,
        "pwned" => s.flags.pwned,
        "insecure" | "http" => s.flags.insecure,
        "no2fa" | "2fa" => s.flags.no_2fa,
        "trash" => s.in_trash,
        _ => false,
    }
}

fn filters_match(s: &EntrySummary, p: &Parsed) -> bool {
    let path = s.path.to_lowercase();
    let folder = paths::group_path(&s.group).to_lowercase();
    p.tags
        .iter()
        .all(|t| s.tags.iter().any(|x| x.to_lowercase() == *t))
        && p.users
            .iter()
            .all(|u| s.username.to_lowercase().contains(u))
        && p.urls
            .iter()
            .all(|u| s.urls.iter().any(|x| x.to_lowercase().contains(u)))
        && p.folders
            .iter()
            .all(|f| folder == *f || folder.starts_with(&format!("{f}/")))
        && p.states.iter().all(|st| state_matches(s, st))
        && p.paths
            .iter()
            .all(|q| path.starts_with(q) || path.contains(&format!("/{q}")))
}

pub fn query(index: &Index, text: &str) -> Vec<Uuid> {
    let p = parse(text);
    let want_trash = p.states.iter().any(|s| s == "trash");
    let free = p.text.join(" ");
    let candidates: Vec<(u32, usize)> = if free.trim().is_empty() {
        (0..index.rows.len()).map(|i| (0, i)).collect()
    } else {
        index
            .finder
            .search(&free)
            .into_iter()
            .map(|h| (h.score, h.id as usize))
            .collect()
    };
    let mut hits: Vec<Hit<'_>> = Vec::new();
    for (score, i) in candidates {
        let Some((s, _)) = index.rows.get(i) else {
            continue;
        };
        if s.in_trash != want_trash || !filters_match(s, &p) {
            continue;
        }
        hits.push((
            Reverse(score),
            Reverse(s.favourite),
            Reverse(s.uses),
            s.title.as_str(),
            s.id,
        ));
    }
    hits.sort_by(|a, b| (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3)));
    hits.into_iter().map(|h| h.4).collect()
}
