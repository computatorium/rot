use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use rot_ui::{Field, Finder, Ui};

use super::{Cached, Media, Page};
use crate::library::{Index, Scanned, Song};
use crate::models::{Group, SongsModel, group_by};

fn order(songs: &[Song], mut idx: Vec<usize>) -> Vec<usize> {
    idx.sort_by(|a, b| {
        let key = |i: &usize| {
            songs
                .get(*i)
                .map(|s| {
                    (
                        s.album.to_lowercase(),
                        s.disc,
                        s.track,
                        s.title.to_lowercase(),
                    )
                })
                .unwrap_or_default()
        };
        key(a).cmp(&key(b))
    });
    idx
}

fn group(songs: &[Song], name: &str, artist: &str, idx: &[usize]) -> Group {
    Group {
        name: name.to_string(),
        artist: artist.to_string(),
        songs: idx.len(),
        secs: idx
            .iter()
            .filter_map(|i| songs.get(*i))
            .map(|s| s.secs)
            .sum(),
    }
}

fn paths(songs: &[Song], idx: &[usize]) -> Vec<String> {
    idx.iter()
        .filter_map(|i| songs.get(*i))
        .map(|s| s.path.clone())
        .collect()
}

impl Media {
    pub(super) fn library_cached(&mut self, ui: &mut Ui, c: Cached) {
        if self.songs.is_empty() {
            self.set_library(ui, c.0);
        }
    }

    pub(super) fn library_scanned(&mut self, ui: &mut Ui, s: Scanned) {
        self.cover_images = Rc::new(RefCell::new(s.covers.images));
        self.cover_paths = s.covers.paths;
        self.set_library(ui, s.index);
        self.refresh_now(ui);
    }

    fn set_library(&mut self, ui: &mut Ui, index: Index) {
        self.songs = index.songs;
        self.rebuild_library(ui);
        let songs = self.song_index();
        if let Some(t) = ui.get_mut(self.ids.queue) {
            t.update(|m| m.songs = songs);
        }
    }

    pub(super) fn rebuild_library(&mut self, ui: &mut Ui) {
        let mut finder = Finder::new();
        for s in &self.songs {
            finder.add([
                (Field::Title, s.title.as_str()),
                (Field::Crumb, s.artist.as_str()),
                (Field::Description, s.album.as_str()),
                (Field::Keywords, s.genre.as_str()),
            ]);
        }
        let mut marks = HashMap::new();
        let mut shown: Vec<Song> = Vec::new();
        for f in finder.run(&self.filter) {
            if let Some(s) = self.songs.get(f.item) {
                if !f.marks.is_empty() {
                    marks.insert(s.path.clone(), f.marks);
                }
                shown.push(s.clone());
            }
        }
        let mut by_album: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
        for (i, s) in shown.iter().enumerate() {
            by_album
                .entry((s.artist.to_lowercase(), s.album.clone()))
                .or_default()
                .push(i);
        }
        let mut albums = Vec::new();
        let mut album_members = Vec::new();
        for ((_, name), idx) in by_album {
            let artist = idx
                .first()
                .and_then(|i| shown.get(*i))
                .map(|s| s.artist.clone())
                .unwrap_or_default();
            let name = if name.is_empty() {
                "Unknown album".to_string()
            } else {
                name
            };
            let idx = order(&shown, idx);
            albums.push(group(&shown, &name, &artist, &idx));
            album_members.push(paths(&shown, &idx));
        }
        let (artists, artist_members) = grouped(&shown, |s| &s.artist);
        let (genres, genre_members) = grouped(&shown, |s| &s.genre);
        self.members = [album_members, artist_members, genre_members];
        let covers = self.cover_images.clone();
        if let Some(g) = ui.get_mut(self.ids.albums) {
            g.update(|m| {
                m.groups = albums;
                m.covers = covers;
            });
        }
        if let Some(t) = ui.get_mut(self.ids.artists) {
            t.update(|m| m.groups = artists);
        }
        if let Some(t) = ui.get_mut(self.ids.genres) {
            t.update(|m| m.groups = genres);
        }
        let (column, dir) = self.sort;
        let mut model = SongsModel {
            songs: shown,
            marks,
        };
        model.sort(column, dir);
        let total = model.songs.len();
        if let Some(t) = ui.get_mut(self.ids.tracks) {
            t.update(|m| *m = model);
        }
        let text = if self.songs.is_empty() {
            "No music in the library folders".to_string()
        } else {
            rot_core::fmt::count(total, "track", "tracks")
        };
        ui.update(self.ids.status, |s| s.set_field("library", text));
    }

    pub(super) fn sort_tracks(&mut self, ui: &mut Ui, column: usize, dir: rot_ui::SortDir) {
        self.sort = (column, dir);
        ui.update(self.ids.tracks, |t| {
            t.update(|m| m.sort(column, dir));
            t.set_sort(Some((column, dir)))
        });
    }

    pub(super) fn selection(&self, ui: &Ui) -> Vec<String> {
        let rows = |keys: Vec<u64>, set: &[Vec<String>]| -> Vec<String> {
            keys.iter()
                .filter_map(|k| set.get(usize::try_from(*k).ok()?))
                .flatten()
                .cloned()
                .collect()
        };
        match self.page {
            Page::Now => Vec::new(),
            Page::Queue => ui.get(self.ids.queue).map_or_else(Vec::new, |t| {
                t.selected_keys()
                    .iter()
                    .filter_map(|k| t.model().entries.get(usize::try_from(*k).ok()?))
                    .map(|e| e.path.clone())
                    .collect()
            }),
            Page::Tracks => ui.get(self.ids.tracks).map_or_else(Vec::new, |t| {
                t.selected_keys()
                    .iter()
                    .filter_map(|k| t.model().songs.get(usize::try_from(*k).ok()?))
                    .map(|s| s.path.clone())
                    .collect()
            }),
            Page::Albums => ui
                .get(self.ids.albums)
                .map_or_else(Vec::new, |g| rows(g.selected_keys(), &self.members[0])),
            Page::Artists => ui
                .get(self.ids.artists)
                .map_or_else(Vec::new, |t| rows(t.selected_keys(), &self.members[1])),
            Page::Genres => ui
                .get(self.ids.genres)
                .map_or_else(Vec::new, |t| rows(t.selected_keys(), &self.members[2])),
        }
    }

    pub(super) fn select_all(&self, ui: &mut Ui) {
        let keys = |n: usize| (0..n as u64).collect::<Vec<u64>>();
        match self.page {
            Page::Now => {}
            Page::Queue => {
                let all = ui
                    .get(self.ids.queue)
                    .map(|t| keys(t.model().entries.len()));
                if let Some(all) = all {
                    ui.update(self.ids.queue, |t| t.select_keys(&all));
                }
            }
            Page::Tracks => {
                let all = ui.get(self.ids.tracks).map(|t| keys(t.model().songs.len()));
                if let Some(all) = all {
                    ui.update(self.ids.tracks, |t| t.select_keys(&all));
                }
            }
            Page::Albums => {
                let all = keys(self.members.first().map_or(0, Vec::len));
                ui.update(self.ids.albums, |g| g.select_keys(&all));
            }
            Page::Artists => {
                let all = keys(self.members.get(1).map_or(0, Vec::len));
                ui.update(self.ids.artists, |t| t.select_keys(&all));
            }
            Page::Genres => {
                let all = keys(self.members.get(2).map_or(0, Vec::len));
                ui.update(self.ids.genres, |t| t.select_keys(&all));
            }
        }
    }

    pub(super) fn row_paths(&self, ui: &Ui, page: Page, key: u64) -> Vec<String> {
        let Ok(k) = usize::try_from(key) else {
            return Vec::new();
        };
        match page {
            Page::Tracks => ui
                .get(self.ids.tracks)
                .and_then(|t| t.model().songs.get(k))
                .map(|s| vec![s.path.clone()])
                .unwrap_or_default(),
            Page::Albums => self
                .members
                .first()
                .and_then(|m| m.get(k))
                .cloned()
                .unwrap_or_default(),
            Page::Artists => self
                .members
                .get(1)
                .and_then(|m| m.get(k))
                .cloned()
                .unwrap_or_default(),
            Page::Genres => self
                .members
                .get(2)
                .and_then(|m| m.get(k))
                .cloned()
                .unwrap_or_default(),
            Page::Now | Page::Queue => Vec::new(),
        }
    }
}

fn grouped(shown: &[Song], field: fn(&Song) -> &str) -> (Vec<Group>, Vec<Vec<String>>) {
    let mut groups = Vec::new();
    let mut members = Vec::new();
    for (name, idx) in group_by(shown, field) {
        let idx = order(shown, idx);
        groups.push(group(shown, &name, "", &idx));
        members.push(paths(shown, &idx));
    }
    (groups, members)
}
