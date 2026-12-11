use std::collections::HashMap;

use rot_kdbx::{Database, Entry, Uuid};
use rot_sys::cancel::CancelToken;
use sha2::{Digest, Sha256};

use crate::paths;
use crate::pwned;
use crate::strength;
use crate::view::{self, HealthFlags, PASSWORD, TITLE, URL, USERNAME};

const DAY: i64 = 86_400;

#[derive(Clone, Debug)]
pub struct HealthOptions {
    pub old_days: u32,
    pub expiring_days: u32,
    pub weak_below: u8,
    pub pwned: bool,
}

impl Default for HealthOptions {
    fn default() -> Self {
        HealthOptions {
            old_days: 365,
            expiring_days: 30,
            weak_below: 3,
            pwned: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HealthItem {
    pub id: Uuid,
    pub path: String,
    pub flags: HealthFlags,
    pub score: u8,
    pub pwned_count: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HealthCounts {
    pub weak: usize,
    pub reused: usize,
    pub old: usize,
    pub expired: usize,
    pub expiring: usize,
    pub pwned: usize,
    pub insecure: usize,
    pub no_2fa: usize,
}

#[derive(Clone, Debug, Default)]
pub struct HealthReport {
    pub checked: usize,
    pub items: Vec<HealthItem>,
    pub counts: HealthCounts,
    pub pwned_error: Option<String>,
}

struct Row<'a> {
    id: Uuid,
    path: String,
    entry: &'a Entry,
    password: &'a str,
}

fn password_set_at(entry: &Entry) -> i64 {
    let current = view::text(entry, PASSWORD);
    let mut at = entry.times.modified;
    let mut past: Vec<&Entry> = entry.history.iter().collect();
    past.sort_by_key(|h| std::cmp::Reverse(h.times.modified));
    for h in past {
        if view::text(h, PASSWORD) != current {
            break;
        }
        at = h.times.modified;
    }
    at
}

pub fn analyse(
    db: &Database,
    opts: &HealthOptions,
    now: i64,
    cache: &mut pwned::Cache,
    cancel: &CancelToken,
) -> HealthReport {
    let trash = view::trash_id(db);
    let mut rows: Vec<Row<'_>> = Vec::new();
    db.walk_entries(&mut |chain, entry| {
        if trash.is_some_and(|t| chain.iter().any(|g| g.uuid == t)) {
            return;
        }
        let group = paths::chain_names(chain);
        rows.push(Row {
            id: entry.uuid,
            path: paths::path_of(&group, view::text(entry, TITLE)),
            entry,
            password: view::text(entry, PASSWORD),
        });
    });

    let mut seen: HashMap<[u8; 32], usize> = HashMap::new();
    for row in rows.iter().filter(|r| !r.password.is_empty()) {
        let digest: [u8; 32] = Sha256::digest(row.password.as_bytes()).into();
        *seen.entry(digest).or_default() += 1;
    }

    let mut report = HealthReport {
        checked: rows.len(),
        ..HealthReport::default()
    };
    let mut pwned_ok = opts.pwned;
    for row in &rows {
        let mut flags = view::expiry_flags(row.entry, now, i64::from(opts.expiring_days));
        let site = view::site_flags(row.entry);
        flags.insecure = site.insecure;
        flags.no_2fa = site.no_2fa;
        let mut score = 4;
        let mut pwned_count = 0;
        if !row.password.is_empty() {
            let digest: [u8; 32] = Sha256::digest(row.password.as_bytes()).into();
            flags.reused = seen.get(&digest).is_some_and(|n| *n > 1);
            if opts.old_days > 0 {
                flags.old = now - password_set_at(row.entry) > i64::from(opts.old_days) * DAY;
            }
            if row.entry.quality_check {
                let inputs = [
                    view::text(row.entry, TITLE),
                    view::text(row.entry, USERNAME),
                    view::text(row.entry, URL),
                ];
                score = strength::score(row.password, &inputs).0;
                flags.weak = score < opts.weak_below;
            }
            if pwned_ok {
                match cache.count(row.password, cancel) {
                    Ok(n) => {
                        pwned_count = n;
                        flags.pwned = n > 0;
                    }
                    Err(e) => {
                        report.pwned_error = Some(e.to_string());
                        pwned_ok = false;
                    }
                }
            }
        }
        if flags.any() {
            report.counts.weak += usize::from(flags.weak);
            report.counts.reused += usize::from(flags.reused);
            report.counts.old += usize::from(flags.old);
            report.counts.expired += usize::from(flags.expired);
            report.counts.expiring += usize::from(flags.expiring);
            report.counts.pwned += usize::from(flags.pwned);
            report.counts.insecure += usize::from(flags.insecure);
            report.counts.no_2fa += usize::from(flags.no_2fa);
            report.items.push(HealthItem {
                id: row.id,
                path: row.path.clone(),
                flags,
                score,
                pwned_count,
            });
        }
    }
    report
}
