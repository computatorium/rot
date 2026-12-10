use std::time::Duration;

use rot_ui::{Tone, ToolItem, Ui};

use super::{HideControls, Media, PAGES, Page, SEEK_MAX, VideoFailed};
use crate::config::Config;
use crate::library::album_key;
use crate::menus;
use crate::models::file_title;
use crate::mpris::Snapshot;
use crate::player::{Lists, Props};
use crate::video::Video;
use rot_core::config::LayerTexts;
use rot_core::fmt::clock;
use rot_ui::standard::problem_line;

impl Media {
    pub(super) fn say(&mut self, ui: &mut Ui, note: impl Into<String>) {
        let t = note.into().split_whitespace().collect::<Vec<_>>().join(" ");
        ui.update(self.ids.status, |s| s.set_message(t, Tone::Normal));
    }

    pub(super) fn problem(&mut self, ui: &mut Ui, note: impl Into<String>) {
        let t = note.into();
        ui.update(self.ids.status, |s| s.set_message(t, Tone::Urgent));
    }

    pub(super) fn bind_keys(&mut self, ui: &mut Ui) {
        if let Some(msg) = problem_line(&self.component.bind(ui, &self.cfg.keys)) {
            self.problem(ui, msg);
        }
    }

    pub(super) fn preferences(&mut self, ui: &mut Ui, focus: Option<&str>) {
        if let Some(e) = self.component.open_preferences(ui, focus) {
            self.problem(ui, e);
        }
    }

    pub(super) fn reload_config(&mut self, ui: &mut Ui, texts: &LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let player_changed = loaded.value.player != self.cfg.player;
        let problem = problem_line(&loaded.problems);
        self.cfg = loaded.value;
        self.bind_keys(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        } else if player_changed {
            self.say(ui, "Player settings apply the next time Media starts.");
        }
    }

    pub(super) fn show_page(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        for (p, id) in PAGES.iter().zip(self.ids.pages) {
            ui.set_hidden(id, *p != page);
        }
        ui.set_hidden(self.ids.searchbar, !page.library() || self.fullscreen);
        ui.update(self.ids.nav, |l| l.set_value(Some(page.index())));
        let focus: Option<rot_ui::WidgetId> = match page {
            Page::Now => Some(self.ids.video.into()),
            Page::Queue => Some(self.ids.queue.into()),
            Page::Albums => Some(self.ids.albums.into()),
            Page::Artists => Some(self.ids.artists.into()),
            Page::Tracks => Some(self.ids.tracks.into()),
            Page::Genres => Some(self.ids.genres.into()),
        };
        ui.set_focus(focus);
    }

    pub(super) fn apply_fullscreen(&mut self, ui: &mut Ui, on: bool) {
        self.fullscreen = on;
        for id in [self.ids.bar.id(), self.ids.nav.id(), self.ids.status.id()] {
            ui.set_hidden(id, on);
        }
        if on {
            self.show_page(ui, Page::Now);
            self.reveal(ui);
        } else {
            ui.set_hidden(self.ids.transport, false);
            let page = self.page;
            self.show_page(ui, page);
        }
        self.update_inhibit(ui);
    }

    pub(super) fn reveal(&mut self, ui: &mut Ui) {
        if !self.fullscreen {
            return;
        }
        ui.set_hidden(self.ids.transport, false);
        self.hide_gen += 1;
        if let Some(w) = &self.waker {
            let delay = Duration::from_millis(u64::from(self.cfg.player.autohide_ms));
            w.send_after(delay, HideControls(self.hide_gen));
        }
    }

    pub(super) fn hide_controls(&mut self, ui: &mut Ui, generation: u64) {
        if self.fullscreen && generation == self.hide_gen {
            ui.set_hidden(self.ids.transport, true);
        }
    }

    pub(super) fn transport(&mut self, ui: &mut Ui) {
        let p = &self.props;
        let playing = !p.idle && !p.pause;
        let (play_label, play_icon) = if playing {
            ("Pause", "media-playback-pause")
        } else {
            ("Play", "media-playback-start")
        };
        let queue = self.lists.playlist.len();
        let at = self.lists.current.unwrap_or(0);
        let left = vec![
            ToolItem::new("previous", "Previous")
                .icon("media-skip-backward")
                .enabled(queue > 1 || !p.idle),
            ToolItem::new("play_pause", play_label)
                .icon(play_icon)
                .enabled(queue > 0),
            ToolItem::new("stop", "Stop")
                .icon("media-playback-stop")
                .enabled(!p.idle),
            ToolItem::new("next", "Next")
                .icon("media-skip-forward")
                .enabled(at + 1 < queue || p.loop_playlist),
        ];
        let mute_icon = if p.mute {
            "audio-volume-muted"
        } else {
            "audio-volume-high"
        };
        let right = vec![
            ToolItem::new("repeat", "Repeat")
                .icon("media-playlist-repeat")
                .toggle(p.loop_file || p.loop_playlist),
            ToolItem::new("shuffle", "Shuffle")
                .icon("media-playlist-shuffle")
                .toggle(self.shuffle),
            ToolItem::new("mute", "Mute").icon(mute_icon).toggle(p.mute),
            ToolItem::new("fullscreen", "Fullscreen").icon("view-fullscreen"),
        ];
        ui.update(self.ids.left, |t| t.set_items(left));
        ui.update(self.ids.right, |t| t.set_items(right));
        let (one, all, shuffle) = (p.loop_file, p.loop_playlist, self.shuffle);
        ui.update(self.ids.bar, |b| {
            let a = b.set_checked("repeat_one", one);
            let c = b.set_checked("repeat_all", all);
            let d = b.set_checked("shuffle", shuffle);
            a | c | d
        });
    }

    pub(super) fn on_props(&mut self, ui: &mut Ui, p: Props) {
        let old = std::mem::replace(&mut self.props, p.clone());
        if old.pause != p.pause
            || old.idle != p.idle
            || old.mute != p.mute
            || old.loop_file != p.loop_file
            || old.loop_playlist != p.loop_playlist
        {
            self.transport(ui);
            self.update_inhibit(ui);
        }
        if old.pos != p.pos || old.duration != p.duration {
            self.refresh_time(ui);
        }
        if old.duration != p.duration {
            self.refresh_marks(ui);
        }
        if old.volume != p.volume {
            let v = p.volume;
            ui.update(self.ids.volume, |s| s.set_value(v));
        }
        if old.title != p.title
            || old.artist != p.artist
            || old.album != p.album
            || old.path != p.path
        {
            self.refresh_now(ui);
        }
        if old.speed != p.speed {
            let text = if (p.speed - 1.0).abs() > 0.001 {
                menus::speed_label(p.speed)
            } else {
                String::new()
            };
            ui.update(self.ids.status, |s| s.set_field("speed", text));
        }
        if (old.ab_a, old.ab_b) != (p.ab_a, p.ab_b) {
            let text = match (p.ab_a, p.ab_b) {
                (Some(a), Some(b)) => format!("Loop {} to {}", clock(a), clock(b)),
                (Some(a), None) => format!("Loop from {}", clock(a)),
                _ => String::new(),
            };
            ui.update(self.ids.status, |s| s.set_field("loop", text));
        }
        if old.chapter != p.chapter || old.sub_visible != p.sub_visible {
            self.refresh_menus(ui);
        }
        self.publish();
    }

    pub(super) fn on_lists(&mut self, ui: &mut Ui, l: Lists) {
        self.lists = l;
        let (entries, current) = (self.lists.playlist.clone(), self.lists.current);
        let songs = self.song_index();
        if let Some(t) = ui.get_mut(self.ids.queue) {
            t.update(|m| {
                m.entries = entries;
                m.current = current;
                m.songs = songs;
            });
        }
        if let Some(key) = self.reselect.take() {
            ui.update(self.ids.queue, |t| t.select_keys(&[key]));
        }
        let video = self.lists.has_video();
        ui.set_hidden(self.ids.art, video);
        self.sync_video(ui);
        self.refresh_menus(ui);
        self.refresh_marks(ui);
        self.refresh_now(ui);
        self.transport(ui);
        self.update_inhibit(ui);
        let count = rot_core::fmt::count(self.lists.playlist.len(), "item", "items");
        ui.update(self.ids.status, |s| s.set_field("queue", count));
        self.publish();
    }

    pub(super) fn refresh_time(&mut self, ui: &mut Ui) {
        let p = &self.props;
        let (pos, dur) = (p.pos, p.duration);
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

    fn refresh_marks(&mut self, ui: &mut Ui) {
        let dur = self.props.duration;
        let marks = if dur > 0.0 {
            self.lists
                .chapters
                .iter()
                .skip(1)
                .map(|c| (c.time / dur).clamp(0.0, 1.0) * SEEK_MAX)
                .collect()
        } else {
            Vec::new()
        };
        ui.update(self.ids.seek, |s| s.set_marks(marks));
    }

    fn current_song(&self) -> Option<&crate::library::Song> {
        self.songs.iter().find(|s| s.path == self.props.path)
    }

    pub(super) fn song_index(&self) -> std::collections::HashMap<String, crate::library::Song> {
        self.songs
            .iter()
            .map(|s| (s.path.clone(), s.clone()))
            .collect()
    }

    pub(super) fn refresh_now(&mut self, ui: &mut Ui) {
        let p = self.props.clone();
        let song = self.current_song().cloned();
        let title = match (&song, p.title.is_empty()) {
            (Some(s), _) => s.title.clone(),
            (None, false) => p.title.clone(),
            (None, true) if p.path.is_empty() => String::new(),
            (None, true) => file_title(&p.path),
        };
        let artist = song.as_ref().map_or(p.artist.clone(), |s| s.artist.clone());
        let album = song.as_ref().map_or(p.album.clone(), |s| s.album.clone());
        let shown = if title.is_empty() {
            "Nothing playing".to_string()
        } else {
            title.clone()
        };
        ui.update(self.ids.title, |l| l.set_text(shown));
        ui.update(self.ids.artist, |l| l.set_text(artist.clone()));
        ui.update(self.ids.album, |l| l.set_text(album.clone()));
        ui.set_title(if title.is_empty() {
            "Media".to_string()
        } else {
            format!("{title} - Media")
        });
        let cover = self
            .cover_images
            .borrow_mut()
            .get(&album_key(&artist, &album))
            .cloned();
        ui.update(self.ids.cover, |i| match cover {
            Some(img) => i.set_image(img),
            None => i.set_name("audio-x-generic"),
        });
    }

    pub(super) fn refresh_menus(&mut self, ui: &mut Ui) {
        let audio = menus::audio(&self.lists);
        let subs = menus::subtitles(&self.lists, self.props.sub_visible);
        let video = menus::video(
            self.aspect,
            self.deinterlace,
            self.hwdec,
            &self.lists.chapters,
            self.props.chapter,
        );
        let playback =
            menus::playback(self.props.loop_file, self.props.loop_playlist, self.shuffle);
        ui.update(self.ids.bar, |b| {
            for (i, items) in [
                (menus::PLAYBACK, playback),
                (menus::AUDIO, audio),
                (menus::SUBTITLES, subs),
                (menus::VIDEO, video),
            ] {
                if let Some(m) = b.menu_mut(i) {
                    m.items = items;
                }
            }
            true
        });
    }

    pub(super) fn refresh_recent(&mut self, ui: &mut Ui) {
        let menu = menus::recent_menu(&self.recent);
        ui.update(self.ids.bar, |b| {
            if let Some(m) = b.menu_mut(0)
                && let Some(item) = m.items.iter_mut().find(|i| i.label == "Open &recent")
            {
                item.kind = rot_ui::ItemKind::Submenu(menu);
            }
            true
        });
    }

    pub(super) fn update_inhibit(&mut self, ui: &mut Ui) {
        let on = self.lists.has_video() && !self.props.pause && !self.props.idle;
        if on != self.inhibited {
            self.inhibited = on;
            ui.inhibit_idle(on);
        }
    }

    pub(super) fn publish(&self) {
        let p = &self.props;
        let song = self.current_song();
        let art_url = song
            .and_then(|s| self.cover_paths.get(&album_key(&s.artist, &s.album)))
            .map(|p| rot_core::uri::file_uri(p))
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
            title: song.map_or_else(|| p.title.clone(), |s| s.title.clone()),
            artist: song.map_or_else(|| p.artist.clone(), |s| s.artist.clone()),
            album: song.map_or_else(|| p.album.clone(), |s| s.album.clone()),
            art_url,
            length_us: (p.duration * 1e6) as i64,
            position_us: (p.pos * 1e6) as i64,
            volume: p.volume / 100.0,
            rate: p.speed,
            shuffle: self.shuffle,
            loop_status: if p.loop_file {
                "Track"
            } else if p.loop_playlist {
                "Playlist"
            } else {
                "None"
            },
            can_next: at + 1 < self.lists.playlist.len() || p.loop_playlist,
            can_prev: at > 0 || p.pos > 0.0,
            loaded: !p.idle,
        };
        if let Ok(mut g) = self.shared.lock() {
            *g = snap;
        }
    }

    pub(super) fn stop_video(&mut self) {
        if let Some(v) = self.video.take() {
            if let Some(p) = &self.player {
                let _ = p.set_video(false);
            }
            drop(v);
            rot_sys::mem::release_heap();
        }
    }

    pub(super) fn sync_video(&mut self, ui: &mut Ui) {
        if self.lists.has_video() {
            self.try_video(ui);
        } else {
            self.stop_video();
        }
    }

    fn try_video(&mut self, ui: &mut Ui) {
        if self.video.is_some() {
            return;
        }
        let (Some(native), Some(size), Some(player), Some(waker)) =
            (self.native, self.size, &self.player, &self.waker)
        else {
            return;
        };
        let w = waker.clone();
        let started = Video::start(player.handle(), native, size, move |e| {
            w.send(VideoFailed(e));
        })
        .and_then(|v| player.set_video(true).map(|()| v));
        match started {
            Ok(v) => self.video = Some(v),
            Err(e) => self.problem(ui, e),
        }
    }
}
