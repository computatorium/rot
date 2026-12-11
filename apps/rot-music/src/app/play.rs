use rot_ui::StatusReport as _;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Duration;

use rot_core::fmt::clock;
use rot_playback::mpris::{self, Control, Snapshot};
use rot_playback::player::{Add, ListsChanged, PlayFailed, Player, PropsChanged};
use rot_ui::{Image, ToolItem, Ui, Waker};

use super::{COVER_CACHE_BYTES, FILL_LIMIT, Music, Page, Place, SEEK_MAX};
use crate::art;
use crate::cmd::Command;
use crate::library::TrackId;
use crate::models::QueueItem;
use crate::msg::{CoverReady, TimelineTick};
use crate::source::{ArtRef, Origin};

const IDENTITY: mpris::Identity = mpris::Identity {
    bus_name: "rot_music",
    program: "rot-music",
    identity: "Rot Music",
    desktop_entry: "org.rot.Music",
    track_path: "/org/rot/music/track",
    rate_control: false,
    mime_types: &[
        "audio/mpeg",
        "audio/flac",
        "audio/ogg",
        "audio/mp4",
        "audio/x-wav",
        "audio/x-aiff",
        "audio/opus",
        "audio/x-ape",
        "audio/x-wavpack",
    ],
};
const FIRST_SECONDS: f64 = 3.0;
const VOLUME_STEP: f64 = 5.0;
const TIMELINE_EVERY: Duration = Duration::from_secs(10);
const COVER_EDGE_FACTOR: u32 = 2;

pub struct Staged {
    pub item: QueueItem,
    pub options: Vec<(&'static str, String)>,
}

pub fn session_token() -> String {
    format!("rot-music-{}-{}", std::process::id(), rot_core::fmt::now())
}

pub fn bare_item(target: &str, title: &str, artist: &str) -> Staged {
    let stem = Path::new(target)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Staged {
        item: QueueItem {
            title: if title.is_empty() {
                stem
            } else {
                title.to_owned()
            },
            artist: artist.to_owned(),
            album: String::new(),
            secs: 0,
            target: target.to_owned(),
            origin: Origin::Local,
            art: None,
            art_key: 0,
            corpus: 0,
            track: None,
        },
        options: Vec::new(),
    }
}

impl Music {
    pub(super) fn start_player(&mut self, ui: &mut Ui, waker: &Waker) {
        match self
            .cfg
            .player_options()
            .and_then(|o| Player::new(&o, waker.clone()))
        {
            Ok((p, warnings)) => {
                self.player = Some(p);
                for w in warnings {
                    self.problem(ui, w);
                }
            }
            Err(e) => self.problem(ui, e),
        }
        if let Err(e) = mpris::spawn(IDENTITY, waker.clone(), self.shared.clone()) {
            self.problem(ui, format!("Cannot start the media key service: {e}"));
        }
    }

    pub(super) fn apply_player_config(&mut self, ui: &mut Ui, old: &crate::config::Config) {
        let (o, n) = (&old.playback, self.cfg.playback.clone());
        let mut failed: Option<String> = None;
        if let Some(p) = &self.player {
            let mut run = |r: Result<(), String>| {
                if let Err(e) = r {
                    failed.get_or_insert(e);
                }
            };
            if n.replaygain != o.replaygain {
                run(p.set_replaygain(n.replaygain.engine()));
            }
            if n.preamp != o.preamp {
                run(p.set_option_text("replaygain-preamp", &n.preamp.to_string()));
            }
            if n.gapless != o.gapless {
                run(p.set_option_text("gapless-audio", n.gapless.engine().mpv()));
            }
            for (k, v) in &n.mpv {
                if o.mpv.get(k) != Some(v) {
                    run(p.set_option_text(k, v));
                }
            }
        }
        if let Some(e) = failed {
            self.problem(ui, e);
        }
    }

    pub(super) fn act(
        &mut self,
        ui: &mut Ui,
        f: impl FnOnce(&Player) -> Result<(), String>,
    ) -> bool {
        let r = match &self.player {
            Some(p) => f(p),
            None => Err("The player is not running.".to_owned()),
        };
        match r {
            Ok(()) => true,
            Err(e) => {
                self.problem(ui, e);
                false
            }
        }
    }

    pub(super) fn stage(&self, corpus: usize, id: u32) -> Option<Staged> {
        let c = self.corpora.get(corpus)?;
        let t = c.lib.track(TrackId(id))?;
        let p = c.source.playable(&c.lib, TrackId(id))?;
        let art = c.source.art(&c.lib, TrackId(id));
        let art_key = art::key(&[t.album_artist(), t.album(), t.text(t.rec.art_ref)]);
        Some(Staged {
            item: QueueItem {
                title: t.title().to_owned(),
                artist: crate::library::display(t.artist()).into_owned(),
                album: t.album().to_owned(),
                secs: t.rec.duration_ms / 1000,
                target: p.target,
                origin: p.origin,
                art,
                art_key,
                corpus,
                track: Some(id),
            },
            options: p.options,
        })
    }

    pub(super) fn enqueue(&mut self, ui: &mut Ui, staged: Vec<Staged>, place: Place) {
        if staged.is_empty() {
            self.say(ui, "Nothing to play there.");
            return;
        }
        let idle = self.props.idle || self.queue.is_empty();
        let current = self.lists.current;
        let at = match place {
            Place::Next if !idle => current
                .map_or(self.queue.len(), |c| c + 1)
                .min(self.queue.len()),
            _ => self.queue.len(),
        };
        let place = if idle && place == Place::Next {
            Place::Append
        } else {
            place
        };
        let ok = self.act(ui, |p| {
            for (n, s) in staged.iter().enumerate() {
                match place {
                    Place::Replace => {
                        let how = if n == 0 { Add::Replace } else { Add::Append };
                        p.load_with(&s.item.target, how, &s.options)?;
                    }
                    Place::Append => {
                        let how = if n == 0 && idle {
                            Add::AppendPlay
                        } else {
                            Add::Append
                        };
                        p.load_with(&s.item.target, how, &s.options)?;
                    }
                    Place::Next => p.insert_at(&s.item.target, at + n, &s.options)?,
                }
            }
            if place == Place::Replace {
                p.set_pause(false)?;
            }
            Ok(())
        });
        if !ok {
            return;
        }
        let items: Vec<QueueItem> = staged.into_iter().map(|s| s.item).collect();
        match place {
            Place::Replace => self.queue = items,
            Place::Append => self.queue.extend(items),
            Place::Next => {
                let tail = self.queue.split_off(at);
                self.queue.extend(items);
                self.queue.extend(tail);
            }
        }
        self.sync_queue_model(ui);
    }

    pub(super) fn play_ids(&mut self, ui: &mut Ui, corpus: usize, ids: &[u32], place: Place) {
        let staged: Vec<Staged> = ids
            .iter()
            .filter_map(|id| self.stage(corpus, *id))
            .collect();
        self.enqueue(ui, staged, place);
    }

    pub(super) fn play_selection(&mut self, ui: &mut Ui, place: Place) {
        if self.page == Page::Queue {
            if let Some(r) = self.queue_rows(ui).first().copied() {
                self.act(ui, |p| p.play_index(r));
            }
            return;
        }
        let ids = self.selected_ids(ui);
        let corpus = self.browse.corpus;
        self.play_ids(ui, corpus, &ids, place);
    }

    pub(super) fn play_album(&mut self, ui: &mut Ui, key: u64) {
        let Some(ids) = usize::try_from(key).ok().and_then(|row| {
            ui.get(self.ids.artwork)
                .map(|g| g.model().members(row).to_vec())
        }) else {
            return;
        };
        let corpus = self.browse.corpus;
        self.play_ids(ui, corpus, &ids, Place::Replace);
    }

    pub(super) fn play_from(&mut self, ui: &mut Ui, key: u64) {
        let rows = self.visible_ids(ui);
        let Ok(id) = u32::try_from(key) else { return };
        let Some(at) = rows.iter().position(|r| *r == id) else {
            return;
        };
        let end = (at + FILL_LIMIT).min(rows.len());
        let slice: Vec<u32> = rows.get(at..end).unwrap_or(&[]).to_vec();
        let corpus = self.browse.corpus;
        self.play_ids(ui, corpus, &slice, Place::Replace);
    }

    pub(super) fn queue_rows(&self, ui: &Ui) -> Vec<usize> {
        let mut v: Vec<usize> = ui
            .get(self.ids.queue)
            .map(|t| {
                t.selected_keys()
                    .iter()
                    .filter_map(|k| usize::try_from(*k).ok())
                    .collect()
            })
            .unwrap_or_default();
        v.sort_unstable();
        v
    }

    pub(super) fn sync_queue_model(&mut self, ui: &mut Ui) {
        let items = self.queue.clone();
        let current = self.lists.current;
        ui.update(self.ids.queue, |t| {
            t.update(|m| {
                m.items = items;
                m.current = current;
            })
        });
        self.rebuild_nav(ui);
        self.transport(ui);
        self.update_selection_status(ui);
    }

    pub(super) fn open_queue_item(&mut self, ui: &mut Ui, row: usize) {
        self.act(ui, |p| p.play_index(row));
    }

    pub(super) fn remove_selected(&mut self, ui: &mut Ui) {
        let rows = self.queue_rows(ui);
        let ok = self.act(ui, |p| {
            for r in rows.iter().rev() {
                p.remove(*r)?;
            }
            Ok(())
        });
        if ok {
            for r in rows.iter().rev() {
                if *r < self.queue.len() {
                    self.queue.remove(*r);
                }
            }
            self.sync_queue_model(ui);
        }
    }

    pub(super) fn move_selected(&mut self, ui: &mut Ui, down: bool) {
        let rows = self.queue_rows(ui);
        let [row] = rows[..] else { return };
        let len = self.queue.len();
        let to = if down {
            if row + 1 >= len {
                return;
            }
            row + 2
        } else {
            let Some(t) = row.checked_sub(1) else { return };
            t
        };
        if self.act(ui, |p| p.move_entry(row, to)) {
            let target = if down { row + 1 } else { row - 1 };
            let item = self.queue.remove(row);
            self.queue.insert(target, item);
            self.sync_queue_model(ui);
            ui.update(self.ids.queue, |t| t.select_keys(&[target as u64]));
        }
    }

    pub(super) fn clear_queue(&mut self, ui: &mut Ui) {
        if self.act(ui, Player::clear) {
            self.queue.clear();
            self.sync_queue_model(ui);
        }
    }

    pub(super) fn transport(&mut self, ui: &mut Ui) {
        let p = &self.props;
        let playing = !p.idle && !p.pause;
        let (label, icon) = if playing {
            ("Pause", "media-playback-pause")
        } else {
            ("Play", "media-playback-start")
        };
        let queued = self.queue.len();
        let at = self.lists.current.unwrap_or(0);
        let left = vec![
            ToolItem::new(Command::Previous.name(), "Previous")
                .icon("media-skip-backward")
                .enabled(queued > 1 || !p.idle),
            ToolItem::new(Command::PlayPause.name(), label)
                .icon(icon)
                .enabled(queued > 0),
            ToolItem::new(Command::Stop.name(), "Stop")
                .icon("media-playback-stop")
                .enabled(!p.idle),
            ToolItem::new(Command::Next.name(), "Next")
                .icon("media-skip-forward")
                .enabled(at + 1 < queued || p.loop_playlist),
        ];
        let mute_icon = if p.mute {
            "audio-volume-muted"
        } else {
            "audio-volume-high"
        };
        let right = vec![
            ToolItem::new(Command::Repeat.name(), "Repeat")
                .icon("media-playlist-repeat")
                .toggle(p.loop_file || p.loop_playlist),
            ToolItem::new(Command::Shuffle.name(), "Shuffle")
                .icon("media-playlist-shuffle")
                .toggle(self.shuffle),
            ToolItem::new(Command::Mute.name(), "Mute")
                .icon(mute_icon)
                .toggle(p.mute),
        ];
        ui.update(self.ids.left, |t| t.set_items(left));
        ui.update(self.ids.right, |t| t.set_items(right));
    }

    pub(super) fn on_props(&mut self, ui: &mut Ui, p: rot_playback::player::Props) {
        let old = std::mem::replace(&mut self.props, p.clone());
        if old.pause != p.pause
            || old.idle != p.idle
            || old.mute != p.mute
            || old.loop_file != p.loop_file
            || old.loop_playlist != p.loop_playlist
        {
            self.transport(ui);
            self.refresh_menus(ui);
            self.report(ui, false);
        }
        if old.pos != p.pos || old.duration != p.duration {
            self.refresh_time(ui);
            self.count_if_due();
        }
        if old.volume != p.volume {
            let v = p.volume;
            ui.update(self.ids.volume, |s| s.set_value(v));
        }
        self.publish();
    }

    pub(super) fn on_lists(&mut self, ui: &mut Ui, l: rot_playback::player::Lists) {
        let changed = l.current != self.lists.current;
        self.lists = l;
        self.resync_queue();
        if changed {
            self.report(ui, true);
            self.counted = None;
            self.refresh_now(ui);
        }
        self.sync_queue_model(ui);
        let count = rot_core::fmt::count(self.queue.len(), "track", "tracks");
        ui.update(self.ids.status, |s| {
            s.set_field("queue", format!("Queue: {count}"))
        });
        self.publish();
    }

    fn resync_queue(&mut self) {
        let wanted: Vec<&str> = self
            .lists
            .playlist
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        let have: Vec<&str> = self.queue.iter().map(|q| q.target.as_str()).collect();
        if wanted == have {
            return;
        }
        let mut pool: HashMap<String, VecDeque<QueueItem>> = HashMap::new();
        for q in std::mem::take(&mut self.queue) {
            pool.entry(q.target.clone()).or_default().push_back(q);
        }
        self.queue = self
            .lists
            .playlist
            .iter()
            .map(|e| {
                pool.get_mut(&e.path)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or_else(|| bare_item(&e.path, &e.title, "").item)
            })
            .collect();
    }

    pub(super) fn refresh_time(&mut self, ui: &mut Ui) {
        let (pos, dur) = (self.props.pos, self.props.duration);
        ui.update(self.ids.elapsed, |l| l.set_text(clock(pos)));
        let rest = if dur > 0.0 {
            format!("-{}", clock((dur - pos).max(0.0)))
        } else {
            String::new()
        };
        ui.update(self.ids.remaining, |l| l.set_text(rest));
        if !self.dragging {
            let v = if dur > 0.0 {
                (pos / dur).clamp(0.0, 1.0) * SEEK_MAX
            } else {
                0.0
            };
            ui.update(self.ids.seek, |s| s.set_value(v));
        }
    }

    pub(super) fn current_item(&self) -> Option<&QueueItem> {
        self.queue.get(self.lists.current?)
    }

    pub(super) fn refresh_now(&mut self, ui: &mut Ui) {
        let item = self.current_item().cloned();
        let (title, artist) = match &item {
            Some(i) if !self.props.idle => (i.title.clone(), i.artist.clone()),
            _ => ("Nothing playing".to_owned(), String::new()),
        };
        let window = if item.is_some() && !self.props.idle {
            format!("{title} - Music")
        } else {
            "Music".to_owned()
        };
        ui.update(self.ids.title, |l| l.set_text(title));
        ui.update(self.ids.artist, |l| l.set_text(artist));
        ui.set_title(window);
        let image = item
            .as_ref()
            .and_then(|i| self.covers.borrow_mut().get(&i.art_key).cloned());
        match (
            image,
            item.as_ref()
                .and_then(|i| i.art.clone().map(|a| (a, i.art_key, i.corpus))),
        ) {
            (Some(img), _) => {
                ui.update(self.ids.cover, |i| i.set_image(img));
            }
            (None, Some((a, key, corpus))) => {
                ui.update(self.ids.cover, |i| i.set_name("audio-x-generic"));
                self.request_cover(a, key, corpus);
            }
            (None, None) => {
                ui.update(self.ids.cover, |i| i.set_name("audio-x-generic"));
            }
        }
    }

    fn request_cover(&mut self, art: ArtRef, key: u64, corpus: usize) {
        let Some(w) = self.waker.clone() else { return };
        let session = self
            .corpora
            .get(corpus)
            .and_then(|c| c.source.session())
            .cloned();
        let edge = self.cover_px * COVER_EDGE_FACTOR;
        let _ = w.spawn_job("cover", move || {
            let path = art::locate(&art, key, edge, session.as_ref());
            let frame = path
                .as_ref()
                .and_then(|p| rot_codec::thumbnail(p, edge).ok());
            CoverReady { key, frame, path }
        });
    }

    pub(super) fn on_cover(&mut self, ui: &mut Ui, c: CoverReady) {
        if let Some(p) = c.path {
            self.cover_files.insert(c.key, p);
        }
        let Some(f) = c.frame else { return };
        let bytes_len = f.w as usize * f.h as usize * 4;
        if let Ok(img) = Image::from_rgba(f.w, f.h, f.rgba) {
            self.covers
                .borrow_mut()
                .insert(c.key, img, bytes_len.min(COVER_CACHE_BYTES));
        }
        self.refresh_now(ui);
        self.publish();
    }

    pub(super) fn publish(&self) {
        let p = &self.props;
        let item = self.current_item();
        let art_url = item
            .and_then(|i| self.cover_files.get(&i.art_key))
            .map(|f| rot_core::uri::file_uri(f))
            .unwrap_or_default();
        let at = self.lists.current.unwrap_or(0);
        let snap = Snapshot {
            status: if p.idle {
                "Stopped"
            } else if p.pause {
                "Paused"
            } else {
                "Playing"
            },
            title: item.map_or_else(|| p.title.clone(), |i| i.title.clone()),
            artist: item.map_or_else(|| p.artist.clone(), |i| i.artist.clone()),
            album: item.map_or_else(|| p.album.clone(), |i| i.album.clone()),
            art_url,
            length_us: (p.duration * 1e6) as i64,
            position_us: (p.pos * 1e6) as i64,
            volume: p.volume / 100.0,
            rate: 1.0,
            shuffle: self.shuffle,
            loop_status: if p.loop_file {
                "Track"
            } else if p.loop_playlist {
                "Playlist"
            } else {
                "None"
            },
            can_next: at + 1 < self.queue.len() || p.loop_playlist,
            can_prev: at > 0 || p.pos > 0.0,
            loaded: !p.idle,
            track_id: self.lists.current.map_or(0, |c| c as u64 + 1),
            can_seek: !p.idle && p.duration > 0.0,
        };
        if let Ok(mut g) = self.shared.lock() {
            *g = snap;
        }
    }

    pub(super) fn control(&mut self, ui: &mut Ui, c: Control) {
        let dur = self.props.duration;
        match c {
            Control::Play => {
                self.act(ui, |p| p.set_pause(false));
            }
            Control::Pause => {
                self.act(ui, |p| p.set_pause(true));
            }
            Control::PlayPause => self.command(ui, Command::PlayPause),
            Control::Stop => self.command(ui, Command::Stop),
            Control::Next => self.command(ui, Command::Next),
            Control::Previous => self.command(ui, Command::Previous),
            Control::SeekBy(us) => {
                self.act(ui, |p| p.seek_by(us as f64 / 1e6));
            }
            Control::SeekTo(us) => {
                self.act(ui, |p| p.seek_to((us as f64 / 1e6).min(dur), true));
            }
            Control::Volume(v) => {
                self.act(ui, |p| p.set_volume(v * 100.0));
            }
            Control::Rate(_) => {}
            Control::Shuffle(on) => {
                self.shuffle = on;
                self.act(ui, |p| p.shuffle(on));
                self.transport(ui);
            }
            Control::Loop(mode) => {
                let (file, list) = (mode == "Track", mode == "Playlist");
                self.act(ui, |p| {
                    p.set_loop_file(file)?;
                    p.set_loop_playlist(list)
                });
            }
            Control::Open(uri) => {
                let target = rot_core::uri::file_uri_path(&uri)
                    .map_or(uri, |p| p.to_string_lossy().into_owned());
                self.open_paths(ui, &[target], Place::Replace);
            }
            Control::Quit => self.shutdown(ui),
        }
    }

    pub(super) fn transport_command(&mut self, ui: &mut Ui, c: Command) -> bool {
        let step = f64::from(self.cfg.playback.seek_step);
        let (props, volume) = (self.props.clone(), self.props.volume);
        match c {
            Command::PlayPause => {
                if props.idle && !self.queue.is_empty() {
                    let at = self.lists.current.unwrap_or(0);
                    self.act(ui, |p| p.play_index(at));
                } else {
                    self.act(ui, |p| p.set_pause(!props.pause));
                }
            }
            Command::Stop => {
                self.report(ui, true);
                self.act(ui, Player::stop);
            }
            Command::Next => {
                self.act(ui, Player::next);
            }
            Command::Previous => {
                if props.pos > FIRST_SECONDS {
                    self.act(ui, |p| p.seek_to(0.0, true));
                } else {
                    self.act(ui, Player::previous);
                }
            }
            Command::SeekForward => {
                self.act(ui, |p| p.seek_by(step));
            }
            Command::SeekBack => {
                self.act(ui, |p| p.seek_by(-step));
            }
            Command::SeekForwardLarge => {
                self.act(ui, |p| p.seek_by(step * 6.0));
            }
            Command::SeekBackLarge => {
                self.act(ui, |p| p.seek_by(-step * 6.0));
            }
            Command::VolumeUp => {
                self.act(ui, |p| p.set_volume(volume + VOLUME_STEP));
            }
            Command::VolumeDown => {
                self.act(ui, |p| p.set_volume(volume - VOLUME_STEP));
            }
            Command::Mute => {
                self.act(ui, |p| p.set_mute(!props.mute));
            }
            Command::Shuffle => {
                self.shuffle = !self.shuffle;
                let on = self.shuffle;
                self.act(ui, |p| p.shuffle(on));
                self.transport(ui);
                self.refresh_menus(ui);
            }
            Command::Repeat => {
                let (file, list) = match (props.loop_file, props.loop_playlist) {
                    (false, false) => (false, true),
                    (false, true) => (true, false),
                    _ => (false, false),
                };
                self.act(ui, |p| {
                    p.set_loop_file(file)?;
                    p.set_loop_playlist(list)
                });
            }
            _ => return false,
        }
        true
    }

    pub(super) fn seek(&mut self, ui: &mut Ui, exact: bool) {
        let frac = ui.get(self.ids.seek).map_or(0.0, rot_ui::Slider::value) / SEEK_MAX;
        self.dragging = !exact;
        let at = frac * self.props.duration;
        if self.props.duration > 0.0 {
            self.act(ui, |p| p.seek_to(at, exact));
        }
    }

    pub(super) fn deliver_engine(
        &mut self,
        ui: &mut Ui,
        msg: rot_ui::Message,
    ) -> Option<rot_ui::Message> {
        let msg = match msg.downcast::<PropsChanged>() {
            Ok(p) => {
                self.on_props(ui, p.0);
                return None;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<ListsChanged>() {
            Ok(l) => {
                self.on_lists(ui, l.0);
                return None;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<PlayFailed>() {
            Ok(f) => {
                let name = self
                    .queue
                    .iter()
                    .find(|q| q.target == f.path)
                    .map_or_else(|| "the track".to_owned(), |q| q.title.clone());
                self.problem(ui, format!("Could not play {name}: {}", f.reason));
                return None;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Control>() {
            Ok(c) => {
                self.control(ui, *c);
                return None;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<TimelineTick>() {
            Ok(t) => {
                if t.0 == self.timeline_generation {
                    self.report(ui, false);
                    self.arm_timeline();
                }
                return None;
            }
            Err(m) => m,
        };
        Some(msg)
    }

    pub(super) fn arm_timeline(&mut self) {
        self.timeline_generation += 1;
        if let Some(w) = &self.waker {
            w.send_after(TIMELINE_EVERY, TimelineTick(self.timeline_generation));
        }
    }

    pub(super) fn shutdown(&mut self, ui: &mut Ui) {
        self.report(ui, true);
        self.cancel.cancel();
        if let Err(e) = self.user.save() {
            eprintln!("rot-music: cannot save ratings and play counts: {e:#}");
        }
        ui.quit();
    }
}
