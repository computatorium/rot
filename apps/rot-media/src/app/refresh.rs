use crate::cmd::Command;
use std::time::Duration;

use rot_ui::StatusReport;
use rot_ui::{ToolItem, Ui};

use super::{HideControls, Media, PAGES, Page, SEEK_MAX, VideoFailed};
use crate::menus;
use crate::models::file_title;
use crate::video::Video;
use rot_core::fmt::clock;
use rot_playback::mpris::Snapshot;
use rot_playback::player::{Lists, Props};

impl Media {
    pub(super) fn show_page(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        for (p, id) in PAGES.iter().zip(self.ids.pages) {
            ui.set_hidden(id, *p != page);
        }
        match page {
            Page::Now => ui.update(self.ids.nav, |l| l.set_value(Some(0))),
            Page::Queue => ui.update(self.ids.nav, |l| l.set_value(Some(1))),
            Page::Plex => false,
        };
        let focus: Option<rot_ui::WidgetId> = match page {
            Page::Now => Some(self.ids.video.into()),
            Page::Queue => Some(self.ids.queue.into()),
            Page::Plex => Some(self.ids.plex.grid.into()),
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
            ToolItem::new(Command::Previous, "Previous")
                .icon("media-skip-backward")
                .enabled(queue > 1 || !p.idle),
            ToolItem::new(Command::PlayPause, play_label)
                .icon(play_icon)
                .enabled(queue > 0),
            ToolItem::new(Command::Stop, "Stop")
                .icon("media-playback-stop")
                .enabled(!p.idle),
            ToolItem::new(Command::Next, "Next")
                .icon("media-skip-forward")
                .enabled(at + 1 < queue || p.loop_playlist),
        ];
        let mute_icon = if p.mute {
            "audio-volume-muted"
        } else {
            "audio-volume-high"
        };
        let right = vec![
            ToolItem::new(Command::Repeat, "Repeat")
                .icon("media-playlist-repeat")
                .toggle(p.loop_file || p.loop_playlist),
            ToolItem::new(Command::Shuffle, "Shuffle")
                .icon("media-playlist-shuffle")
                .toggle(self.shuffle),
            ToolItem::new(Command::Mute, "Mute")
                .icon(mute_icon)
                .toggle(p.mute),
            ToolItem::new(Command::Fullscreen, "Fullscreen").icon("view-fullscreen"),
        ];
        ui.update(self.ids.left, |t| t.set_items(left));
        ui.update(self.ids.right, |t| t.set_items(right));
        let (one, all, shuffle) = (p.loop_file, p.loop_playlist, self.shuffle);
        ui.update(self.ids.bar, |b| {
            let a = b.set_checked(Command::RepeatOne.name(), one);
            let c = b.set_checked(Command::RepeatAll.name(), all);
            let d = b.set_checked(Command::Shuffle.name(), shuffle);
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
            self.sync_files(ui);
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
        if let Some(t) = ui.get_mut(self.ids.queue) {
            t.update(|m| {
                m.entries = entries;
                m.current = current;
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

    pub(super) fn refresh_now(&mut self, ui: &mut Ui) {
        let p = self.props.clone();
        let title = match (p.title.is_empty(), p.path.is_empty()) {
            (false, _) => p.title.clone(),
            (true, true) => String::new(),
            (true, false) => file_title(&p.path),
        };
        let (artist, album) = (p.artist.clone(), p.album.clone());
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
        let recent = &self.recent;
        ui.update(self.ids.bar, |b| rot_ui::set_recent(b, recent.iter()));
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
        let at = self.lists.current.unwrap_or(0);
        let snap = Snapshot {
            status: if p.idle {
                "Stopped"
            } else if p.pause {
                "Paused"
            } else {
                "Playing"
            },
            title: p.title.clone(),
            artist: p.artist.clone(),
            album: p.album.clone(),
            art_url: String::new(),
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
            track_id: self.lists.current.map_or(0, |c| c as u64 + 1),
            can_seek: !p.idle && p.duration > 0.0,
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

impl StatusReport for Media {
    fn status_bar(&self) -> rot_ui::Id<rot_ui::StatusBar> {
        self.ids.status
    }
}
