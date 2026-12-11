use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;

use rot_plex::{MediaKind, Metadata};
use rot_ui::{Cell, Image, TableModel, Thumbs};

use rot_playback::player::Entry;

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
}

impl QueueModel {
    pub fn title(&self, row: usize) -> String {
        let Some(e) = self.entries.get(row) else {
            return String::new();
        };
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
        match column {
            0 => Cell::text(if self.current == Some(row) { "▶" } else { "" }),
            1 => Cell::text(self.title(row)).bold(self.current == Some(row)),
            _ => Cell::text(Cow::Borrowed(e.path.as_str())).muted(),
        }
    }
}

#[derive(Default)]
pub struct PosterModel {
    pub items: Vec<Metadata>,
    pub thumbs: Option<Rc<Thumbs>>,
    pub machine: String,
}

impl PosterModel {
    fn caption(m: &Metadata) -> String {
        match m.kind {
            MediaKind::Episode => format!(
                "S{}E{}  {}",
                m.parent_index.unwrap_or(0),
                m.index.unwrap_or(0),
                m.title
            ),
            MediaKind::Season | MediaKind::Show if m.leaf_count > 0 => format!(
                "{}\n{}",
                m.title,
                rot_core::fmt::count(m.leaf_count as usize, "episode", "episodes")
            ),
            _ => match m.year {
                Some(y) => format!("{}\n{y}", m.title),
                None => m.title.clone(),
            },
        }
    }

    pub fn art(m: &Metadata) -> &str {
        match m.kind {
            MediaKind::Episode if !m.grandparent_thumb.is_empty() => &m.grandparent_thumb,
            MediaKind::Season if m.thumb.is_empty() => &m.parent_thumb,
            _ => &m.thumb,
        }
    }
}

impl TableModel for PosterModel {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        match self.items.get(row) {
            Some(m) => {
                let cell = Cell::text(Cow::Owned(PosterModel::caption(m)));
                if m.watched() { cell.muted() } else { cell }
            }
            None => Cell::text(""),
        }
    }

    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed("video-x-generic"))
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        let m = self.items.get(row)?;
        let art = PosterModel::art(m);
        if art.is_empty() {
            return None;
        }
        let path = format!("{}{art}", self.machine);
        self.thumbs
            .as_ref()?
            .get(poster_key(m, &self.machine), m.added_at, Path::new(&path))
    }
}

fn poster_key(m: &Metadata, machine: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (machine, m.rating_key.as_str(), PosterModel::art(m)).hash(&mut h);
    h.finish()
}
