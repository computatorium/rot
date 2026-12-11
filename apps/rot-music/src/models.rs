use std::borrow::Cow;
use std::collections::BTreeSet;

use rot_core::fmt::clock;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use rot_ui::{Cell, Image, TableModel, Thumbs};

use crate::field::Field;
use crate::library::{Shared, TrackId};
use crate::source::{ArtRef, Origin};
use crate::view::Bucket;

pub struct TrackModel {
    pub lib: Shared,
    pub rows: Vec<u32>,
    position: Vec<u32>,
}

impl TrackModel {
    pub fn new(lib: Shared) -> TrackModel {
        TrackModel {
            lib,
            rows: Vec::new(),
            position: Vec::new(),
        }
    }

    pub fn set(&mut self, lib: Shared, rows: Vec<u32>) {
        let mut position = vec![u32::MAX; lib.len()];
        for (row, id) in rows.iter().enumerate() {
            if let Some(slot) = position.get_mut(*id as usize) {
                *slot = row as u32;
            }
        }
        self.lib = lib;
        self.rows = rows;
        self.position = position;
    }
}

impl TableModel for TrackModel {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(u64::MAX, |id| u64::from(*id))
    }

    fn row_of_key(&self, key: u64) -> Option<usize> {
        let row = *self.position.get(usize::try_from(key).ok()?)?;
        (row != u32::MAX).then_some(row as usize)
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let (Some(id), Some(field)) = (self.rows.get(row), Field::at(column)) else {
            return Cell::text("");
        };
        let Some(t) = self.lib.track(TrackId(*id)) else {
            return Cell::text("");
        };
        let text = field.text(&t);
        let cell = Cell::text(text);
        if field == Field::Title {
            cell
        } else {
            cell.muted()
        }
    }
}

pub struct FacetModel {
    pub items: Vec<Bucket>,
    pub total: u32,
    pub chosen: BTreeSet<String>,
    pub all_label: String,
}

impl FacetModel {
    pub fn new(all_label: String) -> FacetModel {
        FacetModel {
            items: Vec::new(),
            total: 0,
            chosen: BTreeSet::new(),
            all_label,
        }
    }

    pub fn value_at(&self, row: usize) -> Option<&str> {
        self.items.get(row.checked_sub(1)?).map(|b| b.name.as_str())
    }
}

impl TableModel for FacetModel {
    fn len(&self) -> usize {
        self.items.len() + 1
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        match (row.checked_sub(1), column) {
            (None, 0) => Cell::text(Cow::Owned(format!(
                "{} ({})",
                self.all_label,
                self.items.len()
            )))
            .bold(true),
            (None, _) => Cell::number(self.total).muted(),
            (Some(i), 0) => Cell::text(self.items.get(i).map_or("", |b| b.name.as_str())),
            (Some(i), _) => Cell::number(self.items.get(i).map_or(0, |b| b.count)).muted(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueueItem {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub secs: u32,
    pub target: String,
    pub origin: Origin,
    pub art: Option<ArtRef>,
    pub art_key: u64,
    pub corpus: usize,
    pub track: Option<u32>,
}

#[derive(Default)]
pub struct QueueModel {
    pub items: Vec<QueueItem>,
    pub current: Option<usize>,
}

impl TableModel for QueueModel {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(i) = self.items.get(row) else {
            return Cell::text("");
        };
        let now = self.current == Some(row);
        match column {
            0 => Cell::text(if now { "▶" } else { "" }),
            1 => Cell::text(i.title.as_str()).bold(now),
            2 => Cell::text(i.artist.as_str()).muted(),
            3 => Cell::text(i.album.as_str()).muted(),
            _ => Cell::text(if i.secs > 0 {
                clock(f64::from(i.secs))
            } else {
                String::new()
            })
            .muted(),
        }
    }
}

pub struct Album {
    pub first: u32,
    pub members: Range<usize>,
    pub art: Option<(u64, PathBuf)>,
}

#[derive(Default)]
pub struct AlbumModel {
    pub lib: Shared,
    pub ids: Vec<u32>,
    pub albums: Vec<Album>,
    pub thumbs: Option<Rc<Thumbs>>,
}

impl AlbumModel {
    pub fn build(
        lib: Shared,
        rows: &[u32],
        thumbs: Option<Rc<Thumbs>>,
        art: impl Fn(&crate::library::Library, TrackId) -> Option<(u64, PathBuf)>,
    ) -> AlbumModel {
        let mut slots: HashMap<(&str, &str), usize> = HashMap::new();
        let mut groups: Vec<Vec<u32>> = Vec::new();
        for id in rows {
            let Some(t) = lib.track(TrackId(*id)) else {
                continue;
            };
            let at = *slots
                .entry((t.album_artist(), t.album()))
                .or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
            if let Some(g) = groups.get_mut(at) {
                g.push(*id);
            }
        }
        let mut ids = Vec::with_capacity(rows.len());
        let mut albums = Vec::with_capacity(groups.len());
        for g in groups {
            let start = ids.len();
            let first = g.first().copied().unwrap_or_default();
            ids.extend(g);
            albums.push(Album {
                first,
                members: start..ids.len(),
                art: art(&lib, TrackId(first)),
            });
        }
        AlbumModel {
            lib,
            ids,
            albums,
            thumbs,
        }
    }

    pub fn members(&self, row: usize) -> &[u32] {
        self.albums
            .get(row)
            .and_then(|a| self.ids.get(a.members.clone()))
            .unwrap_or_default()
    }
}

impl TableModel for AlbumModel {
    fn len(&self) -> usize {
        self.albums.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        let Some(t) = self
            .albums
            .get(row)
            .and_then(|a| self.lib.track(TrackId(a.first)))
        else {
            return Cell::text("");
        };
        let title = if t.album().is_empty() {
            "Unknown album"
        } else {
            t.album()
        };
        Cell::text(Cow::Owned(format!("{title}\n{}", t.album_artist())))
    }

    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed("media-optical"))
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        let (key, path) = self.albums.get(row)?.art.as_ref()?;
        self.thumbs.as_ref()?.get(*key, 0, path)
    }
}
