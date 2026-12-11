use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use crate::field::Field;
use crate::library::{Library, Track, TrackId, values};
use crate::query::Expr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub field: Field,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Sort {
        Sort {
            field: Field::AlbumArtist,
            descending: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facet {
    pub field: Field,
    pub chosen: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bucket {
    pub name: String,
    pub count: u32,
}

fn multi(field: Field) -> bool {
    matches!(
        field,
        Field::Artist | Field::AlbumArtist | Field::Genre | Field::Composer
    )
}

pub fn facet_values<'a>(field: Field, t: &Track<'a>) -> Vec<Cow<'a, str>> {
    if multi(field) {
        let joined = match field {
            Field::Artist => t.artist(),
            Field::AlbumArtist => t.album_artist(),
            Field::Genre => t.genre(),
            _ => t.text(t.rec.composer),
        };
        values(joined).map(Cow::Borrowed).collect()
    } else {
        let v = field.text(t);
        if v.is_empty() { Vec::new() } else { vec![v] }
    }
}

pub fn base_ranks(lib: &Library) -> Vec<u32> {
    let mut order: Vec<u32> = (0..lib.recs.len() as u32).collect();
    let keys: Vec<(String, String, u32, u32)> = lib
        .tracks()
        .map(|t| {
            (
                Field::AlbumArtist.sort_text(&t),
                Field::Album.sort_text(&t),
                t.rec.disc,
                t.rec.track,
            )
        })
        .collect();
    order.sort_by(|a, b| keys.get(*a as usize).cmp(&keys.get(*b as usize)));
    let mut ranks = vec![0u32; lib.recs.len()];
    for (rank, id) in order.iter().enumerate() {
        if let Some(slot) = ranks.get_mut(*id as usize) {
            *slot = rank as u32;
        }
    }
    ranks
}

pub fn select(lib: &Library, expr: &Expr, facets: &[Facet]) -> Vec<u32> {
    lib.tracks()
        .filter(|t| {
            facets.iter().all(|f| {
                f.chosen.is_empty()
                    || facet_values(f.field, t)
                        .iter()
                        .any(|v| f.chosen.contains(v.as_ref()))
            }) && expr.matches(t)
        })
        .map(|t| t.id.0)
        .collect()
}

pub fn narrow(lib: &Library, rows: &[u32], facets: &[Facet]) -> Vec<u32> {
    rows.iter()
        .copied()
        .filter(|id| {
            lib.track(TrackId(*id)).is_some_and(|t| {
                facets.iter().all(|f| {
                    f.chosen.is_empty()
                        || facet_values(f.field, &t)
                            .iter()
                            .any(|v| f.chosen.contains(v.as_ref()))
                })
            })
        })
        .collect()
}

pub fn sort(lib: &Library, rows: &mut [u32], ranks: &[u32], by: Sort) {
    let rank = |id: &u32| ranks.get(*id as usize).copied().unwrap_or(0);
    let numeric = by.field.kind().numeric();
    if numeric {
        let value = |id: &u32| {
            lib.track(TrackId(*id))
                .and_then(|t| by.field.number(&t))
                .unwrap_or(f64::NEG_INFINITY)
        };
        rows.sort_by(|a, b| {
            let o = value(a).partial_cmp(&value(b)).unwrap_or(Ordering::Equal);
            o.then_with(|| rank(a).cmp(&rank(b)))
        });
    } else if by.field == Field::AlbumArtist {
        rows.sort_by_key(rank);
    } else {
        rows.sort_by_cached_key(|id| {
            (
                lib.track(TrackId(*id))
                    .map(|t| by.field.sort_text(&t))
                    .unwrap_or_default(),
                rank(id),
            )
        });
    }
    if by.descending {
        rows.reverse();
    }
}

pub fn buckets(lib: &Library, rows: &[u32], field: Field) -> Vec<Bucket> {
    let mut counts: HashMap<Cow<'_, str>, u32> = HashMap::new();
    for id in rows {
        if let Some(t) = lib.track(TrackId(*id)) {
            for v in facet_values(field, &t) {
                *counts.entry(v).or_insert(0) += 1;
            }
        }
    }
    let mut out: Vec<Bucket> = counts
        .into_iter()
        .map(|(name, count)| Bucket {
            name: name.into_owned(),
            count,
        })
        .collect();
    out.sort_by_cached_key(|b| b.name.to_lowercase());
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub secs: u64,
    pub bytes: u64,
}

pub fn totals(lib: &Library, ids: impl IntoIterator<Item = u32>) -> Totals {
    let mut t = Totals::default();
    for id in ids {
        if let Some(r) = lib.recs.get(id as usize) {
            t.secs += u64::from(r.duration_ms) / 1000;
            t.bytes += r.size;
        }
    }
    t
}
