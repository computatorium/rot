use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rot_base::Lru;

use rot_ui::{Cell, Image, SortDir, TableModel};

use crate::library::{Song, album_key};
use crate::player::Entry;

pub fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn file_title(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

#[derive(Default)]
pub struct QueueModel {
    pub entries: Vec<Entry>,
    pub current: Option<usize>,
    pub songs: HashMap<String, Song>,
}

impl QueueModel {
    pub fn title(&self, row: usize) -> String {
        let Some(e) = self.entries.get(row) else {
            return String::new();
        };
        if let Some(s) = self.songs.get(&e.path) {
            return s.title.clone();
        }
        if e.title.is_empty() {
            file_title(&e.path)
        } else {
            e.title.clone()
        }
    }
}

impl TableModel for QueueModel {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(e) = self.entries.get(row) else {
            return Cell::text("");
        };
        let song = self.songs.get(&e.path);
        match column {
            0 => Cell::text(if self.current == Some(row) { "▶" } else { "" }),
            1 => Cell::text(self.title(row)).bold(self.current == Some(row)),
            2 => Cell::text(song.map_or("", |s| s.artist.as_str())).muted(),
            _ => Cell::text(
                song.filter(|s| s.secs > 0)
                    .map(|s| clock(f64::from(s.secs)))
                    .unwrap_or_default(),
            )
            .muted(),
        }
    }
}

#[derive(Default)]
pub struct SongsModel {
    pub songs: Vec<Song>,
}

impl SongsModel {
    pub fn sort(&mut self, column: usize, dir: SortDir) {
        let key = |s: &Song| -> (String, u32) {
            match column {
                0 => (s.title.to_lowercase(), 0),
                1 => (s.artist.to_lowercase(), s.track),
                2 => (s.album.to_lowercase(), s.disc * 1000 + s.track),
                3 => (s.genre.to_lowercase(), 0),
                _ => (String::new(), s.secs),
            }
        };
        self.songs.sort_by_key(key);
        if dir == SortDir::Desc {
            self.songs.reverse();
        }
    }
}

impl TableModel for SongsModel {
    fn len(&self) -> usize {
        self.songs.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(s) = self.songs.get(row) else {
            return Cell::text("");
        };
        match column {
            0 => Cell::text(s.title.as_str()),
            1 => Cell::text(s.artist.as_str()).muted(),
            2 => Cell::text(s.album.as_str()).muted(),
            3 => Cell::text(s.genre.as_str()).muted(),
            _ => Cell::text(clock(f64::from(s.secs))).muted(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub artist: String,
    pub songs: usize,
    pub secs: u32,
}

pub struct GroupModel {
    pub groups: Vec<Group>,
    pub covers: Rc<RefCell<Lru<u64, Image>>>,
    pub albums: bool,
}

impl Default for GroupModel {
    fn default() -> GroupModel {
        GroupModel {
            groups: Vec::new(),
            covers: Rc::new(RefCell::new(Lru::new(0))),
            albums: false,
        }
    }
}

impl TableModel for GroupModel {
    fn len(&self) -> usize {
        self.groups.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(g) = self.groups.get(row) else {
            return Cell::text("");
        };
        match column {
            0 if self.albums && !g.artist.is_empty() => {
                Cell::text(Cow::Owned(format!("{}\n{}", g.name, g.artist)))
            }
            0 => Cell::text(g.name.as_str()),
            1 => Cell::text(rot_core::fmt::count(g.songs, "track", "tracks")).muted(),
            _ => Cell::text(clock(f64::from(g.secs))).muted(),
        }
    }

    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        self.albums.then_some(Cow::Borrowed("media-optical"))
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        let g = self.groups.get(row)?;
        self.covers
            .borrow_mut()
            .get(&album_key(&g.artist, &g.name))
            .cloned()
    }
}

pub fn group_by(songs: &[Song], field: fn(&Song) -> &str) -> Vec<(String, Vec<usize>)> {
    let mut map: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
    for (i, s) in songs.iter().enumerate() {
        let name = field(s);
        let name = if name.is_empty() { "Unknown" } else { name };
        map.entry(name.to_string()).or_default().push(i);
    }
    map.into_iter().collect()
}
