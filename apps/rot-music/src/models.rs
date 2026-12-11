use std::borrow::Cow;
use std::collections::BTreeSet;

use rot_core::fmt::clock;
use rot_ui::{Cell, TableModel};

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
