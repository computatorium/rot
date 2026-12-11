use rot_ui::StatusReport as _;
use rot_ui::standard::Configured as _;
use std::path::PathBuf;
use std::time::Duration;

use rot_ui::{Event, Message, ProgressState, Ui, Waker};

use super::{Entry, Music, Page, Place};
use crate::cmd::{Command, Param};
use crate::library::{self, user::Stats};
use crate::msg::{
    Computed, CoverReady, LibraryLoaded, LibraryScanned, Said, ScanProgress, WatchBatch,
};
use crate::view::base_ranks;

const RESCAN_EVERY: Duration = Duration::from_secs(600);
const USER_SAVE_DELAY: Duration = Duration::from_secs(3);

impl Music {
    pub(super) fn start_library(&mut self, ui: &mut Ui, waker: &Waker) {
        let spawned = waker.spawn_job("library-load", move || {
            let (user, note) = library::user::UserData::load();
            let mut lib = library::load("library");
            user.apply(&mut lib);
            let ranks = base_ranks(&lib);
            crate::art::prune();
            LibraryLoaded {
                user,
                note,
                lib,
                ranks,
            }
        });
        if spawned.is_err() {
            self.problem(ui, "Cannot load the library.");
        }
    }

    pub(super) fn rescan(&mut self, ui: &mut Ui) {
        let Some(w) = self.waker.clone() else { return };
        if self.scanning {
            self.rescan_due = true;
            return;
        }
        self.scanning = true;
        let folders = self.cfg.library_folders();
        let previous = self
            .corpora
            .first()
            .map(|c| c.lib.clone())
            .unwrap_or_default();
        let user = self.user.clone();
        let progress = w.clone();
        let spawned = w.spawn_job("library-scan", move || {
            let report = move |p| {
                progress.send_latest("music.scan", ScanProgress(p));
            };
            let mut s = library::scan::scan(&folders, &previous, rot_core::fmt::now(), &report);
            let saved = library::save("library", &mut s.library);
            user.apply(&mut s.library);
            let stamps = user.unstamped(&s.library);
            let ranks = base_ranks(&s.library);
            LibraryScanned {
                stamps,
                lib: s.library,
                ranks,
                dirs: s.dirs,
                changed: s.changed,
                removed: s.removed,
                offline: s.offline,
                truncated: s.truncated,
                save_error: saved
                    .err()
                    .map(|e| format!("Cannot save the library index: {e:#}")),
            }
        });
        if spawned.is_err() {
            self.scanning = false;
            self.problem(ui, "Cannot start the scan.");
        } else {
            ui.update(self.ids.status, |s| {
                s.set_progress(Some(ProgressState::new("Scanning the library", None)))
            });
        }
    }

    fn library_loaded(&mut self, ui: &mut Ui, l: LibraryLoaded) {
        self.user = l.user;
        if let Some(n) = l.note {
            self.problem(ui, n);
        }
        if let Some(c) = self.corpora.first_mut() {
            c.lib = std::sync::Arc::new(l.lib);
            c.ranks = std::sync::Arc::new(l.ranks);
        }
        self.rebuild_nav(ui);
        self.refresh_view(ui);
        self.rescan(ui);
    }

    fn library_scanned(&mut self, ui: &mut Ui, mut s: LibraryScanned) {
        self.scanning = false;
        if !s.stamps.is_empty() {
            self.user.stamp(std::mem::take(&mut s.stamps));
            self.touch_user();
        }
        ui.update(self.ids.status, |st| st.set_progress(None));
        if let Some(e) = s.save_error.clone() {
            self.problem(ui, e);
        }
        if let Some(c) = self.corpora.first_mut() {
            c.lib = std::sync::Arc::new(s.lib);
            c.ranks = std::sync::Arc::new(s.ranks);
        }
        self.rebuild_nav(ui);
        if self.browse.corpus == 0 {
            self.refresh_view(ui);
        }
        if s.changed > 0 || s.removed > 0 {
            self.say(
                ui,
                format!(
                    "Library updated: {} changed, {} removed.",
                    s.changed, s.removed
                ),
            );
        }
        if !s.offline.is_empty() {
            let names: Vec<String> = s.offline.iter().map(|p| p.display().to_string()).collect();
            self.problem(
                ui,
                format!("Not available, kept as last seen: {}.", names.join(", ")),
            );
        }
        if s.truncated {
            self.say(
                ui,
                "Too many folders to watch; the library is rescanned every few minutes instead.",
            );
            if let Some(w) = &self.waker {
                w.send_after(RESCAN_EVERY, WatchBatch);
            }
        }
        self.arm_watch(ui, s.dirs);
        if std::mem::take(&mut self.rescan_due) {
            self.rescan(ui);
        }
    }

    fn arm_watch(&mut self, ui: &mut Ui, dirs: Vec<PathBuf>) {
        if !self.cfg.library.watch || dirs.is_empty() {
            self.watch = None;
            return;
        }
        let Some(w) = self.waker.clone() else { return };
        match rot_core::watch::watch_batched("music-watch", &dirs, move |_| w.send(WatchBatch)) {
            Ok(g) => self.watch = Some(g),
            Err(e) => {
                self.watch = None;
                self.problem(ui, format!("Cannot watch the music folders: {e}"));
            }
        }
    }

    pub(super) fn deliver(&mut self, ui: &mut Ui, msg: Message) {
        let Some(msg) = self.deliver_engine(ui, msg) else {
            return;
        };
        let msg = match msg.downcast::<rot_ui::ThumbReady>() {
            Ok(r) => {
                self.thumbs.store(*r);
                ui.update(self.ids.artwork, |_| rot_ui::Change::Paint);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Computed>() {
            Ok(c) => return self.on_computed(ui, *c),
            Err(m) => m,
        };
        let msg = match msg.downcast::<LibraryLoaded>() {
            Ok(l) => return self.library_loaded(ui, *l),
            Err(m) => m,
        };
        let msg = match msg.downcast::<LibraryScanned>() {
            Ok(s) => return self.library_scanned(ui, *s),
            Err(m) => m,
        };
        let msg = match msg.downcast::<ScanProgress>() {
            Ok(p) => {
                let frac = if p.0.total > 0 {
                    Some(p.0.done as f32 / p.0.total as f32)
                } else {
                    None
                };
                ui.update(self.ids.status, |s| {
                    s.set_progress(Some(ProgressState::new("Reading tags", frac)))
                });
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<crate::msg::UserSave>() {
            Ok(s) => return self.on_user_save(ui, *s),
            Err(m) => m,
        };
        let msg = match msg.downcast::<WatchBatch>() {
            Ok(_) => return self.rescan(ui),
            Err(m) => m,
        };
        let msg = match msg.downcast::<CoverReady>() {
            Ok(c) => return self.on_cover(ui, *c),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Said>() {
            Ok(s) => {
                return match s.0 {
                    Ok(t) if t.is_empty() => {}
                    Ok(t) => self.say(ui, t),
                    Err(e) => self.problem(ui, e),
                };
            }
            Err(m) => m,
        };
        let Some(msg) = self.deliver_plex(ui, msg) else {
            return;
        };
        if let Ok(f) = msg.downcast::<rot_ui::JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    pub(super) fn handle(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.shutdown(ui),
            Event::Command(c) => self.command_name(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::SelectionChanged(w, i) if w == self.ids.nav => self.select_entry(ui, i),
            Event::Changed(w) if w == self.ids.search => self.search_changed(ui),
            Event::Changed(w) if w == self.ids.seek => self.seek(ui, false),
            Event::Submitted(w) if w == self.ids.seek => self.seek(ui, true),
            Event::Changed(w) if w == self.ids.volume => {
                let v = ui.get(self.ids.volume).map_or(0.0, rot_ui::Slider::value);
                self.act(ui, |p| p.set_volume(v));
            }
            Event::RowSelected(w, _) if w == self.ids.tracks => self.update_selection_status(ui),
            Event::RowSelected(w, _) => {
                if let Some(slot) = self.ids.facets.iter().position(|f| w == f.1) {
                    self.facet_selected(ui, slot);
                }
            }
            Event::RowActivated(w, key) if w == self.ids.tracks => self.play_from(ui, key),
            Event::RowActivated(w, key) if w == self.ids.artwork => self.play_album(ui, key),
            Event::RowActivated(w, key) if w == self.ids.queue => {
                if let Ok(i) = usize::try_from(key) {
                    self.open_queue_item(ui, i);
                }
            }
            Event::SortRequested(w, column, dir) if w == self.ids.tracks => {
                self.sort_requested(ui, column, dir);
            }
            Event::SortRequested(..) => {}
            Event::HeaderContext(w, at) if w == self.ids.tracks => {
                let menu = crate::menus::columns(&self.columns);
                ui.open_menu_at(at, menu, false);
            }
            Event::ColumnsChanged(w) if w == self.ids.tracks => self.read_columns(ui),
            Event::Dropped(_, data, _) => {
                let bytes = data.produce("text/uri-list").unwrap_or_default();
                let paths: Vec<String> = rot_ui::uri_list_paths(&bytes)
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                self.open_paths(ui, &paths, Place::Replace);
            }
            _ => {}
        }
    }

    pub(super) fn command_name(&mut self, ui: &mut Ui, name: &str) {
        if self.handle_standard(ui, name) {
            return;
        }
        if let Some(c) = Command::parse(name) {
            self.command(ui, c);
        } else if let Some(p) = Param::parse(name) {
            self.param(ui, p);
        }
    }

    fn param(&mut self, ui: &mut Ui, p: Param) {
        match p {
            Param::AddTo(i) => self.add_to_playlist(ui, i),
            Param::Column(f) => self.toggle_column(ui, f),
            Param::Quality(i) => self.set_quality(ui, i),
        }
    }

    pub(super) fn command(&mut self, ui: &mut Ui, c: Command) {
        if self.transport_command(ui, c) {
            return;
        }
        match c {
            Command::PlayNow => self.play_selection(ui, Place::Replace),
            Command::Enqueue => self.play_selection(ui, Place::Append),
            Command::PlayNext => self.play_selection(ui, Place::Next),
            Command::ClearQueue => self.clear_queue(ui),
            Command::Remove => self.remove_selected(ui),
            Command::MoveUp => self.move_selected(ui, false),
            Command::MoveDown => self.move_selected(ui, true),
            Command::Rate0 => self.rate_selection(ui, 0),
            Command::Rate1 => self.rate_selection(ui, 1),
            Command::Rate2 => self.rate_selection(ui, 2),
            Command::Rate3 => self.rate_selection(ui, 3),
            Command::Rate4 => self.rate_selection(ui, 4),
            Command::Rate5 => self.rate_selection(ui, 5),
            Command::Quit | Command::Close => self.shutdown(ui),
            Command::Preferences => self.preferences(ui, None),
            Command::Find => ui.set_focus(Some(self.ids.search.id())),
            Command::Palette => self.open_palette(ui),
            Command::JumpTo => self.open_jump(ui),
            Command::OutputDevice => self.open_devices(ui),
            Command::Refresh => self.rescan(ui),
            Command::SelectAll => self.select_all(ui),
            Command::Copy => self.copy_locations(ui),
            Command::ShowLibrary => self.show_page(ui, Page::Library),
            Command::ShowQueue => self.show_page(ui, Page::Queue),
            Command::ToggleSidebar => self.toggle_sidebar(ui),
            Command::ToggleFacets => self.toggle_facets(ui),
            Command::ToggleArtwork => self.toggle_artwork(ui),
            Command::ToggleMini => self.toggle_mini(ui),
            Command::Duplicates => self.jump(ui, super::Builtin::Duplicates),
            Command::MissingArt => self.jump(ui, super::Builtin::MissingArt),
            Command::MissingTags => self.jump(ui, super::Builtin::MissingTags),
            other => self.dialog_command(ui, other),
        }
    }

    fn jump(&mut self, ui: &mut Ui, b: super::Builtin) {
        if let Some(i) = self.entries.iter().position(|e| *e == Entry::Builtin(b)) {
            ui.update(self.ids.nav, |l| l.set_value(Some(i)));
            self.select_entry(ui, i);
        }
    }

    fn select_all(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Library => {
                let keys: Vec<u64> = self.visible_ids(ui).into_iter().map(u64::from).collect();
                ui.update(self.ids.tracks, |t| t.select_keys(&keys));
                self.update_selection_status(ui);
            }
            Page::Queue => {
                let keys: Vec<u64> = (0..self.queue.len() as u64).collect();
                ui.update(self.ids.queue, |t| t.select_keys(&keys));
            }
        }
    }

    fn copy_locations(&mut self, ui: &mut Ui) {
        let text = match self.page {
            Page::Library => {
                let ids = self.selected_ids(ui);
                self.corpora
                    .get(self.browse.corpus)
                    .map(|c| {
                        ids.iter()
                            .filter_map(|i| c.lib.track(library::TrackId(*i)))
                            .map(|t| t.location().to_owned())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            }
            Page::Queue => self
                .queue_rows(ui)
                .iter()
                .filter_map(|r| self.queue.get(*r))
                .map(|q| q.target.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if text.is_empty() {
            self.say(ui, "Select something to copy its location.");
        } else {
            ui.set_clipboard(rot_ui::ClipData::text(text));
            self.say(ui, "Copied the location.");
        }
    }

    fn toggle_sidebar(&mut self, ui: &mut Ui) {
        let on = !self.cfg.view.sidebar_shown;
        self.cfg.view.sidebar_shown = on;
        ui.update(self.ids.body, |b| b.set_collapsed(!on));
        let _ = self
            .component
            .set_value("view.sidebar_shown", toml::Value::Boolean(on));
        self.refresh_menus(ui);
    }

    fn toggle_artwork(&mut self, ui: &mut Ui) {
        let on = !self.cfg.view.artwork;
        self.cfg.view.artwork = on;
        if on {
            let rows = ui
                .get(self.ids.tracks)
                .map(|t| t.model().rows.clone())
                .unwrap_or_default();
            self.rebuild_artwork(ui, &rows);
        }
        let page = self.page;
        self.show_page(ui, page);
        let _ = self
            .component
            .set_value("view.artwork", toml::Value::Boolean(on));
        self.refresh_menus(ui);
    }

    fn toggle_facets(&mut self, ui: &mut Ui) {
        let on = !self.cfg.view.facets_shown;
        self.cfg.view.facets_shown = on;
        let page = self.page;
        self.show_page(ui, page);
        let _ = self
            .component
            .set_value("view.facets_shown", toml::Value::Boolean(on));
        self.refresh_menus(ui);
    }

    fn toggle_mini(&mut self, ui: &mut Ui) {
        self.mini = !self.mini;
        let mini = self.mini;
        ui.update(self.ids.body, |b| {
            b.set_collapsed(mini || !self.cfg.view.sidebar_shown)
        });
        ui.set_hidden(self.ids.library_page, mini);
        ui.set_hidden(self.ids.queue_page, mini);
        ui.set_hidden(self.ids.bar, mini);
        ui.set_hidden(self.ids.status, mini);
        if !mini {
            let page = self.page;
            self.show_page(ui, page);
        } else {
            ui.set_hidden(self.ids.searchbar, true);
            ui.set_hidden(self.ids.facets_row, true);
        }
        if let Some(w) = self.waker.clone() {
            let _ = w.spawn_job("pip", || {
                Said(
                    rot_desktop::wm::action("pip toggle")
                        .map(|_| String::new())
                        .map_err(|e| format!("Picture in picture: {e}")),
                )
            });
        }
        self.refresh_menus(ui);
    }

    fn set_quality(&mut self, ui: &mut Ui, i: usize) {
        let Some((q, _)) = rot_plex::AUDIO_QUALITIES.get(i) else {
            return;
        };
        let value = match q {
            rot_plex::Quality::Original => "original".to_owned(),
            rot_plex::Quality::Capped(k) => k.to_string(),
        };
        if let Err(e) = self
            .component
            .set_value("plex.quality", toml::Value::String(value))
        {
            self.problem(ui, format!("Cannot save the quality: {e:#}"));
        }
        self.quality_index = i;
        self.apply_quality();
        self.refresh_menus(ui);
    }

    pub(super) fn rate_selection(&mut self, ui: &mut Ui, stars: u8) {
        let ids = match self.page {
            Page::Library => self.selected_ids(ui),
            Page::Queue => Vec::new(),
        };
        let ids = if ids.is_empty() {
            self.current_item()
                .and_then(|q| q.track.filter(|_| q.corpus == self.browse.corpus))
                .into_iter()
                .collect()
        } else {
            ids
        };
        if ids.is_empty() {
            return self.say(ui, "Select a track to rate.");
        }
        let corpus = self.browse.corpus;
        self.apply_rating(ui, corpus, &ids, u32::from(stars) * 2);
    }

    pub(super) fn apply_rating(&mut self, ui: &mut Ui, corpus: usize, ids: &[u32], rating: u32) {
        let Some(c) = self.corpora.get_mut(corpus) else {
            return;
        };
        let lib = &c.lib;
        let mut paths: Vec<(String, String)> = Vec::new();
        for id in ids {
            if let Some(r) = lib.recs.get(*id as usize) {
                r.rating.set(rating);
                let (loc, remote) = (r.location, r.remote);
                paths.push((
                    lib.strings.get(loc).to_owned(),
                    lib.strings.get(remote).to_owned(),
                ));
            }
        }
        let shared = c.lib.clone();
        let remote = c.source.rate(
            paths
                .iter()
                .map(|p| rot_plex::RatingKey(p.1.clone()))
                .collect(),
            rating,
        );
        ui.update(self.ids.tracks, |t| {
            t.update(|m| {
                let rows = std::mem::take(&mut m.rows);
                m.set(shared, rows);
            })
        });
        if let Some(job) = remote {
            self.run_remote("plex-rate", job);
        } else {
            for (loc, _) in &paths {
                let mut s: Stats = self.user.get(loc);
                s.rating = rating;
                self.user.set(loc, s);
            }
            self.touch_user();
            if self.cfg.library.write_ratings {
                self.write_rating_tags(ui, paths.into_iter().map(|p| p.0).collect(), rating);
            }
        }
        self.say(
            ui,
            if rating == 0 {
                "Cleared the rating.".to_owned()
            } else {
                format!("Rated {} stars.", rating / 2)
            },
        );
    }

    pub(super) fn count_if_due(&mut self) {
        let (pos, dur) = (self.props.pos, self.props.duration);
        let Some(cur) = self.lists.current else {
            return;
        };
        if self.counted == Some(cur) || dur <= 0.0 {
            return;
        }
        let due = f64::from(self.cfg.playback.count_after.max(1)) / 100.0;
        if pos / dur < due {
            return;
        }
        self.counted = Some(cur);
        let Some(item) = self.queue.get(cur).cloned() else {
            return;
        };
        let Some(id) = item.track else { return };
        let now = rot_core::fmt::now();
        let Some(c) = self.corpora.get_mut(item.corpus) else {
            return;
        };
        let lib = &c.lib;
        let Some(r) = lib.recs.get(id as usize) else {
            return;
        };
        r.plays.set(r.plays.get() + 1);
        r.last_played.set(now);
        let (plays, last, loc) = (r.plays.get(), r.last_played.get(), r.location);
        let location = lib.strings.get(loc).to_owned();
        if let Some(job) = c.source.scrobble(&item.origin) {
            self.run_remote("plex-scrobble", job);
        } else {
            let mut s = self.user.get(&location);
            s.plays = plays;
            s.last_played = last;
            self.user.set(&location, s);
            self.touch_user();
        }
    }

    pub(super) fn touch_user(&mut self) {
        self.user_gen += 1;
        if let Some(w) = &self.waker {
            w.send_after(USER_SAVE_DELAY, crate::msg::UserSave(self.user_gen));
        }
    }

    fn on_user_save(&mut self, ui: &mut Ui, s: crate::msg::UserSave) {
        if s.0 != self.user_gen {
            return;
        }
        let (Some(w), user) = (self.waker.clone(), self.user.clone()) else {
            return;
        };
        if w.spawn_job("user-save", move || {
            Said(
                user.save()
                    .map(|()| String::new())
                    .map_err(|e| format!("Cannot save ratings and play counts: {e:#}")),
            )
        })
        .is_err()
        {
            self.problem(ui, "Cannot save ratings and play counts.");
        }
    }
}
