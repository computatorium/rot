use crate::cmd::Command;
use rot_ui::standard::Configured;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use rot_ui::StatusReport;
use rot_ui::{
    Align, ButtonRole, Container, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec,
    DialogWidth, Event, FILE_OK, FileDialog, FileOutcome, JobFailed, Label, Layout, Message,
    Slider, Space, Ui,
};

use super::{
    AppsLoaded, EQUALIZER, EqChanged, HideControls, Media, Page, Pending, SEEK_MAX, Saved, Sliders,
    URL_OK, VideoFailed,
};
use crate::menus;
use crate::models::file_title;
use crate::open::{self, Item};
use crate::properties::{self, Live};
use rot_playback::mpris::Control;
use rot_playback::player::{Add, ListsChanged, Loaded, PlayFailed, Player, PropsChanged};

const FIRST_SECONDS: f64 = 3.0;
const FINE: f64 = 0.1;
const VOLUME_STEP: f64 = 5.0;

impl Media {
    fn act(&mut self, ui: &mut Ui, f: impl FnOnce(&Player) -> Result<(), String>) {
        self.attempt(ui, f);
    }

    pub(super) fn apply_player_config(&mut self, ui: &mut Ui, old: &crate::config::Config) {
        let (o, n) = (&old.player, self.cfg.player.clone());
        if n.hwdec != o.hwdec {
            self.hwdec = n.hwdec != "no";
            let value = n.hwdec.clone();
            self.act(ui, |p| p.set_option_text("hwdec", &value));
            self.refresh_menus(ui);
        }
        if n.resume != o.resume {
            let value = if n.resume { "yes" } else { "no" };
            self.act(ui, |p| {
                p.set_option_text("save-position-on-quit", value)?;
                p.set_option_text("resume-playback", value)
            });
        }
        if n.screenshot_dir != o.screenshot_dir {
            let dir = self.cfg.screenshot_dir().to_string_lossy().into_owned();
            self.act(ui, |p| p.set_option_text("screenshot-directory", &dir));
        }
        for (name, value) in &n.mpv {
            if o.mpv.get(name) != Some(value) {
                self.act(ui, |p| p.set_option_text(name, value));
            }
        }
    }

    pub(super) fn attempt(
        &mut self,
        ui: &mut Ui,
        f: impl FnOnce(&Player) -> Result<(), String>,
    ) -> bool {
        let r = match &self.player {
            Some(p) => f(p),
            None => Err("The player is not running.".to_string()),
        };
        match r {
            Ok(()) => true,
            Err(e) => {
                self.problem(ui, e);
                false
            }
        }
    }

    pub(super) fn shutdown(&mut self, ui: &mut Ui) {
        self.stop_video();
        ui.quit();
    }

    pub(super) fn open_items(&mut self, ui: &mut Ui, items: Vec<Item>, replace: bool) {
        if items.is_empty() {
            self.say(ui, "Nothing to play there.");
            return;
        }
        self.plex_detach();
        let idle = self.props.idle;
        let first = items.first().map(|i| i.target.clone());
        self.act(ui, |p| {
            for (n, it) in items.iter().enumerate() {
                let how = match (n, replace, idle) {
                    (0, true, _) => Add::Replace,
                    (0, false, true) => Add::AppendPlay,
                    _ => Add::Append,
                };
                if it.list {
                    p.load_playlist(&it.target, how)?;
                } else {
                    p.load(&it.target, how)?;
                }
            }
            Ok(())
        });
        if replace && let Some(t) = first {
            self.recent.push(t);
            self.recent.save("media");
            self.refresh_recent(ui);
        }
    }

    fn open_paths(&mut self, ui: &mut Ui, paths: &[String], replace: bool) {
        let items = open::expand(paths);
        self.open_items(ui, items, replace);
    }

    fn pending(&mut self, ui: &mut Ui, spec: DialogSpec, tag: Pending) {
        let id = ui.open_dialog(spec);
        self.tags.push((id, tag));
    }

    fn open_dialogs(&mut self, ui: &mut Ui, c: Command) {
        match c {
            Command::Open => {
                let patterns = open::media_patterns();
                let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
                let d = FileDialog::open()
                    .multiple(true)
                    .title("Open media")
                    .filter("Media", &refs)
                    .filter("All files", &["*"]);
                let id = ui.open_file_dialog(d);
                self.tag(ui, id, Pending::Open);
            }
            Command::OpenFolder => {
                let id = ui.open_file_dialog(FileDialog::folder().title("Open folder"));
                self.tag(ui, id, Pending::Folder);
            }
            Command::OpenUrl => {
                let spec = DialogSpec::new(
                    "Open URL",
                    DialogBody::Text("Address of a stream, video page or playlist.".into()),
                )
                .text_field("url", "Address", "")
                .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
                .button(DialogButton::new(URL_OK, "Open", ButtonRole::Primary));
                self.pending(ui, spec, Pending::Url);
            }
            Command::AddSubtitle => {
                let d = FileDialog::open()
                    .title("Load subtitles")
                    .filter("Subtitles", &["*.srt", "*.ass", "*.ssa", "*.vtt", "*.sub"]);
                let id = ui.open_file_dialog(d);
                self.tag(ui, id, Pending::Subtitle);
            }
            Command::SaveQueue => {
                let id = ui.open_file_dialog(FileDialog::save("queue.m3u8").title("Save queue"));
                self.tag(ui, id, Pending::SaveQueue);
            }
            Command::Equalizer => self.equalizer(ui),
            Command::PlexSignIn => self.plex_sign_in(ui),
            Command::PlexSignOut => self.plex_sign_out(ui),
            _ => {}
        }
    }

    fn tag(&mut self, _ui: &mut Ui, id: DialogId, tag: Pending) {
        self.tags.push((id, tag));
    }

    fn equalizer(&mut self, ui: &mut Ui) {
        let current: Vec<(&'static str, f64)> = EQUALIZER
            .iter()
            .map(|(k, _)| {
                (
                    *k,
                    self.player
                        .as_ref()
                        .and_then(|p| p.property_f64(k))
                        .unwrap_or(0.0),
                )
            })
            .collect();
        let sliders: Sliders = Rc::new(RefCell::new(Vec::new()));
        let held = sliders.clone();
        let spec = DialogSpec::new(
            "Video equalizer",
            DialogBody::Custom(Box::new(move |ui, body| {
                let m = ui.theme().metrics;
                let grid = ui.add(
                    body,
                    Container::new(),
                    Layout::grid(2).gap(Space::Sm).align(Align::Center),
                );
                for ((key, label), (_, value)) in EQUALIZER.iter().zip(&current) {
                    ui.add(
                        grid,
                        Label::new(*label),
                        Layout::default().width(m.form_label_w),
                    );
                    let s = ui.add(
                        grid,
                        Slider::new(-100.0, 100.0, *value)
                            .step(1.0)
                            .show_value(true),
                        Layout::default().width(m.form_control_w),
                    );
                    held.borrow_mut().push((*key, s));
                }
            })),
        )
        .modal(false)
        .width(DialogWidth::Normal)
        .button(DialogButton::new(0, "Close", ButtonRole::Cancel));
        self.pending(ui, spec, Pending::Equalizer(sliders));
    }

    pub(super) fn dialog_event(&mut self, ui: &mut Ui, id: DialogId, e: Event) {
        let sliders = match self.tags.iter().find(|(d, _)| *d == id) {
            Some((_, Pending::Equalizer(s))) => s.clone(),
            _ => return,
        };
        let Event::Changed(w) = e else { return };
        let Some((property, slider)) = sliders.borrow().iter().find(|(_, s)| w == *s).copied()
        else {
            return;
        };
        let Some(waker) = self.waker.clone() else {
            return;
        };
        ui.update_dialog(id, move |dui| {
            if let Some(s) = dui.get(slider) {
                waker.send(EqChanged {
                    property,
                    value: s.value(),
                });
            }
        });
    }

    pub(super) fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        if self.plex_dialog_closed(id, &r) {
            return;
        }
        if let Some(out) = self.files.dialog_closed(ui, id, &r) {
            return self.file_outcome(ui, out);
        }
        let Some(at) = self.tags.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, tag) = self.tags.swap_remove(at);
        match tag {
            Pending::Open if r.is(FILE_OK) => {
                let paths: Vec<String> = r
                    .paths()
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                self.open_paths(ui, &paths, true);
            }
            Pending::Folder if r.is(FILE_OK) => {
                let paths: Vec<String> = r
                    .paths()
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                self.open_paths(ui, &paths, true);
            }
            Pending::Url if r.is(URL_OK) => {
                let url = r.text("url").unwrap_or_default().trim().to_string();
                if !url.is_empty() {
                    self.open_paths(ui, &[url], true);
                }
            }
            Pending::Subtitle if r.is(FILE_OK) => {
                if let Some(p) = r.paths().first().cloned() {
                    self.act(ui, |pl| pl.add_subtitle(&p));
                }
            }
            Pending::SaveQueue if r.is(FILE_OK) => {
                if let Some(p) = r.paths().first().cloned() {
                    self.save_queue(ui, p);
                }
            }
            _ => {}
        }
    }

    fn file_outcome(&mut self, ui: &mut Ui, out: FileOutcome) {
        match out {
            FileOutcome::Idle => {}
            FileOutcome::Said(t) => self.say(ui, t),
            FileOutcome::Problem(t) => self.problem(ui, t),
            FileOutcome::Renamed { .. } | FileOutcome::Trashed(_) => self.sync_files(ui),
        }
    }

    pub(super) fn selection(&self, ui: &Ui) -> Vec<String> {
        match self.page {
            Page::Queue => ui.get(self.ids.queue).map_or_else(Vec::new, |t| {
                t.selected_keys()
                    .iter()
                    .filter_map(|k| t.model().entries.get(usize::try_from(*k).ok()?))
                    .map(|e| e.path.clone())
                    .collect()
            }),
            Page::Now | Page::Plex => Vec::new(),
        }
    }

    pub(super) fn file_target(&self, ui: &Ui) -> Option<PathBuf> {
        self.selection(ui)
            .into_iter()
            .chain(Some(self.props.path.clone()))
            .map(PathBuf::from)
            .find(|p| p.is_file())
    }

    pub(super) fn sync_files(&mut self, ui: &mut Ui) {
        let target = self.file_target(ui);
        let apps = self.apps.clone();
        self.files.set_target(
            ui,
            self.ids.bar,
            &self.db,
            apps.as_deref().map(Vec::as_slice),
            target.as_deref(),
        );
        ui.update(self.ids.bar, |b| {
            b.set_enabled(Command::Properties.name(), target.is_some())
        });
    }

    fn properties(&mut self, ui: &mut Ui) {
        let Some(path) = self.file_target(ui) else {
            return self.say(ui, "Select a file or play one first.");
        };
        let live = (path.to_string_lossy() == self.props.path).then_some(Live {
            duration: self.props.duration,
            lists: &self.lists,
        });
        let lines = properties::lines(&path, live);
        let spec = DialogSpec::new("Properties", DialogBody::Text(lines.join("\n")))
            .button(DialogButton::new(0, "Close", ButtonRole::Primary));
        ui.open_dialog(spec);
    }

    fn save_queue(&mut self, ui: &mut Ui, path: PathBuf) {
        let paths: Vec<String> = self.lists.playlist.iter().map(|e| e.path.clone()).collect();
        let text = open::m3u(&paths);
        let Some(w) = self.waker.clone() else { return };
        let job = move || {
            rot_sys::fsutil::atomic_write(&path, text.as_bytes(), 0o644)
                .map(|()| path.to_string_lossy().into_owned())
                .map_err(|e| format!("{e:#}"))
        };
        if w.spawn_job("save-queue", move || Saved(job())).is_err() {
            self.problem(ui, "Cannot save the queue.");
        }
    }

    pub(super) fn deliver(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<PropsChanged>() {
            Ok(p) => return self.on_props(ui, p.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<ListsChanged>() {
            Ok(l) => return self.on_lists(ui, l.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<PlayFailed>() {
            Ok(f) => {
                let name = if f.path.is_empty() {
                    "the file".to_string()
                } else {
                    file_title(&f.path)
                };
                return self.problem(ui, format!("Could not play {name}: {}", f.reason));
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Loaded>() {
            Ok(_) => {
                if self.lists.has_video() && self.page != Page::Now && !self.fullscreen {
                    self.show_page(ui, Page::Now);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<AppsLoaded>() {
            Ok(a) => {
                self.apps = Some(a.0);
                return self.sync_files(ui);
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<VideoFailed>() {
            Ok(e) => {
                self.stop_video();
                return self.problem(ui, format!("Video output failed: {}", e.0));
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<HideControls>() {
            Ok(h) => return self.hide_controls(ui, h.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<EqChanged>() {
            Ok(e) => {
                let v = e.value as i64;
                return self.act(ui, |p| p.set_i64(e.property, v));
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Saved>() {
            Ok(s) => {
                return match s.0 {
                    Ok(p) => self.say(ui, format!("Saved the queue to {p}.")),
                    Err(e) => self.problem(ui, format!("Cannot save the queue: {e}")),
                };
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Control>() {
            Ok(c) => return self.control(ui, *c),
            Err(m) => m,
        };
        let Some(msg) = self.plex_message(ui, msg) else {
            return;
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn control(&mut self, ui: &mut Ui, c: Control) {
        let dur = self.props.duration;
        match c {
            Control::Play => self.act(ui, |p| p.set_pause(false)),
            Control::Pause => self.act(ui, |p| p.set_pause(true)),
            Control::PlayPause => self.run(ui, Command::PlayPause),
            Control::Stop => self.act(ui, Player::stop),
            Control::Next => self.act(ui, Player::next),
            Control::Previous => self.run(ui, Command::Previous),
            Control::SeekBy(us) => self.act(ui, |p| p.seek_by(us as f64 / 1e6)),
            Control::SeekTo(us) => self.act(ui, |p| p.seek_to((us as f64 / 1e6).min(dur), true)),
            Control::Volume(v) => self.act(ui, |p| p.set_volume(v * 100.0)),
            Control::Rate(r) => self.act(ui, |p| p.set_speed(r)),
            Control::Shuffle(on) => {
                self.shuffle = on;
                self.act(ui, |p| p.shuffle(on));
                self.transport(ui);
                self.publish();
            }
            Control::Loop(mode) => {
                let (file, list) = (mode == "Track", mode == "Playlist");
                self.act(ui, |p| {
                    p.set_loop_file(file)?;
                    p.set_loop_playlist(list)
                });
            }
            Control::Open(uri) => self.open_paths(ui, &[uri], true),
            Control::Quit => self.shutdown(ui),
        }
    }

    fn step_speed(&mut self, ui: &mut Ui, up: bool) {
        let cur = self.props.speed;
        let next = if up {
            menus::SPEEDS.iter().copied().find(|s| *s > cur + 0.001)
        } else {
            menus::SPEEDS
                .iter()
                .rev()
                .copied()
                .find(|s| *s < cur - 0.001)
        };
        if let Some(s) = next {
            self.act(ui, |p| p.set_speed(s));
        }
    }

    fn select_all(&self, ui: &mut Ui) {
        if self.page != Page::Queue {
            return;
        }
        let all: Vec<u64> = ui
            .get(self.ids.queue)
            .map(|t| (0..t.model().entries.len() as u64).collect())
            .unwrap_or_default();
        ui.update(self.ids.queue, |t| t.select_keys(&all));
    }

    fn selected_rows(&self, ui: &Ui) -> Vec<usize> {
        ui.get(self.ids.queue)
            .map(|t| {
                let mut v: Vec<usize> = t
                    .selected_keys()
                    .iter()
                    .filter_map(|k| usize::try_from(*k).ok())
                    .collect();
                v.sort_unstable();
                v
            })
            .unwrap_or_default()
    }

    fn move_selected(&mut self, ui: &mut Ui, down: bool) {
        let rows = self.selected_rows(ui);
        let [row] = rows[..] else { return };
        let len = self.lists.playlist.len();
        let to = if down {
            if row + 1 >= len {
                return;
            }
            row + 2
        } else {
            let Some(t) = row.checked_sub(1) else { return };
            t
        };
        self.reselect = Some(if down { row + 1 } else { row - 1 } as u64);
        self.act(ui, |p| p.move_entry(row, to));
    }

    fn remove_selected(&mut self, ui: &mut Ui) {
        let rows = self.selected_rows(ui);
        self.act(ui, |p| {
            for r in rows.iter().rev() {
                p.remove(*r)?;
            }
            Ok(())
        });
    }

    fn screenshot(&mut self, ui: &mut Ui, subs: bool) {
        let dir = self.cfg.screenshot_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.problem(ui, format!("Cannot create {}: {e}", dir.display()));
        }
        if self.attempt(ui, |p| p.screenshot(subs)) {
            self.say(ui, format!("Screenshot saved to {}.", dir.display()));
        }
    }

    fn ab_loop(&mut self, ui: &mut Ui) {
        self.act(ui, Player::ab_loop);
    }

    pub(super) fn command(&mut self, ui: &mut Ui, c: &str) {
        if let Some(out) = self
            .files
            .command(ui, c, self.file_target(ui).as_deref(), true)
        {
            return self.file_outcome(ui, out);
        }
        if let Some(choice) = rot_ui::recent_choice(c) {
            match choice {
                rot_ui::RecentChoice::Clear => {
                    self.recent.clear();
                    self.recent.save("media");
                    self.refresh_recent(ui);
                }
                rot_ui::RecentChoice::Open(i) => {
                    if let Some(t) = self.recent.get(i).map(str::to_owned) {
                        self.open_paths(ui, &[t], true);
                    }
                }
            }
            return;
        }
        if let Some(n) = c.strip_prefix("speed.") {
            if let Some(s) = n.parse::<usize>().ok().and_then(|i| menus::SPEEDS.get(i)) {
                let s = *s;
                self.act(ui, |p| p.set_speed(s));
            }
            return;
        }
        if let Some(n) = c.strip_prefix("audio.") {
            if let Ok(id) = n.parse::<i64>() {
                self.act(ui, |p| p.set_aid(Some(id)));
            }
            return;
        }
        if let Some(n) = c.strip_prefix("sub.") {
            let id = n.parse::<i64>().ok();
            self.act(ui, |p| p.set_sid(id));
            return;
        }
        if let Some(n) = c.strip_prefix("chapter.") {
            if let Ok(i) = n.parse::<usize>() {
                self.act(ui, |p| p.set_chapter(i));
            }
            return;
        }
        if let Some(n) = c.strip_prefix("aspect.") {
            if let Some((_, v)) = n.parse::<usize>().ok().and_then(|i| menus::ASPECTS.get(i)) {
                self.aspect = n.parse().unwrap_or(0);
                self.act(ui, |p| p.set_option_text("video-aspect-override", v));
                self.refresh_menus(ui);
            }
            return;
        }
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        let step = f64::from(self.cfg.player.seek_step);
        let large = f64::from(self.cfg.player.seek_step_large);
        let (props, volume) = (self.props.clone(), self.props.volume);
        match cmd {
            Command::Quit | Command::Close => self.shutdown(ui),
            Command::Open
            | Command::OpenFolder
            | Command::OpenUrl
            | Command::AddSubtitle
            | Command::SaveQueue
            | Command::Equalizer
            | Command::PlexSignIn
            | Command::PlexSignOut => self.open_dialogs(ui, cmd),
            Command::PageNow => self.show_page(ui, Page::Now),
            Command::PageQueue => self.show_page(ui, Page::Queue),
            Command::Properties => self.properties(ui),
            Command::SelectAll => self.select_all(ui),
            Command::Copy => {
                let paths = self.selection(ui);
                if paths.is_empty() {
                    self.say(ui, "Select something to copy its location.");
                } else {
                    ui.set_clipboard(rot_ui::ClipData::text(paths.join("\n")));
                    self.say(ui, "Copied the location.");
                }
            }
            Command::PlayPause => {
                if props.idle && !self.lists.playlist.is_empty() {
                    self.act(ui, |p| p.play_index(0));
                } else {
                    self.act(ui, |p| p.set_pause(!props.pause));
                }
            }
            Command::Stop => self.act(ui, Player::stop),
            Command::Next => self.act(ui, Player::next),
            Command::Previous => {
                if props.pos > FIRST_SECONDS {
                    self.act(ui, |p| p.seek_to(0.0, true));
                } else {
                    self.act(ui, Player::previous);
                }
            }
            Command::SeekForward => self.act(ui, |p| p.seek_by(step)),
            Command::SeekBack => self.act(ui, |p| p.seek_by(-step)),
            Command::SeekForwardLarge => self.act(ui, |p| p.seek_by(large)),
            Command::SeekBackLarge => self.act(ui, |p| p.seek_by(-large)),
            Command::Fullscreen => ui.set_fullscreen(!self.fullscreen),
            Command::Pip => {
                std::thread::spawn(|| {
                    if let Err(e) = rot_desktop::wm::action("pip toggle") {
                        eprintln!("rot-media: picture in picture: {e}");
                    }
                });
            }
            Command::Mute => self.act(ui, |p| p.set_mute(!props.mute)),
            Command::VolumeUp => self.act(ui, |p| p.set_volume(volume + VOLUME_STEP)),
            Command::VolumeDown => self.act(ui, |p| p.set_volume(volume - VOLUME_STEP)),
            Command::FrameStep => self.act(ui, |p| p.frame_step(true)),
            Command::FrameBack => self.act(ui, |p| p.frame_step(false)),
            Command::SpeedUp => self.step_speed(ui, true),
            Command::SpeedDown => self.step_speed(ui, false),
            Command::SpeedReset => self.act(ui, |p| p.set_speed(1.0)),
            Command::SubtitleNext => self.act(ui, |p| p.cycle("sub")),
            Command::AudioNext => self.act(ui, |p| p.cycle("audio")),
            Command::AbLoop => self.ab_loop(ui),
            Command::Screenshot => self.screenshot(ui, false),
            Command::ScreenshotSubs => self.screenshot(ui, true),
            Command::Shuffle => {
                self.shuffle = !self.shuffle;
                let on = self.shuffle;
                self.act(ui, |p| p.shuffle(on));
                self.transport(ui);
                self.publish();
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
            Command::RepeatOne => self.act(ui, |p| p.set_loop_file(!props.loop_file)),
            Command::RepeatAll => self.act(ui, |p| p.set_loop_playlist(!props.loop_playlist)),
            Command::ClearQueue => self.act(ui, Player::clear),
            Command::Remove => self.remove_selected(ui),
            Command::MoveUp => self.move_selected(ui, false),
            Command::MoveDown => self.move_selected(ui, true),
            Command::QueuePlay => {
                if let Some(r) = self.selected_rows(ui).first().copied() {
                    self.act(ui, |p| p.play_index(r));
                }
            }
            Command::AudioDelayUp => self.act(ui, |p| p.nudge("audio-delay", FINE)),
            Command::AudioDelayDown => self.act(ui, |p| p.nudge("audio-delay", -FINE)),
            Command::SubDelayUp => self.act(ui, |p| p.nudge("sub-delay", FINE)),
            Command::SubDelayDown => self.act(ui, |p| p.nudge("sub-delay", -FINE)),
            Command::SubLarger => self.act(ui, |p| p.nudge("sub-scale", FINE)),
            Command::SubSmaller => self.act(ui, |p| p.nudge("sub-scale", -FINE)),
            Command::SubVisible => self.act(ui, |p| p.set_sub_visible(!props.sub_visible)),
            Command::Deinterlace => {
                self.deinterlace = !self.deinterlace;
                let on = self.deinterlace;
                self.act(ui, |p| {
                    p.set_option_text("deinterlace", if on { "yes" } else { "no" })
                });
                self.refresh_menus(ui);
            }
            Command::Rotate => self.act(ui, |p| {
                p.cycle_values("video-rotate", &["90", "180", "270", "0"])
            }),
            Command::Hwdec => {
                self.hwdec = !self.hwdec;
                let value = if self.hwdec {
                    self.cfg.player.hwdec.clone()
                } else {
                    "no".to_string()
                };
                self.act(ui, |p| p.set_option_text("hwdec", &value));
                self.refresh_menus(ui);
            }
            Command::ChapterNext => self.act(ui, |p| p.nudge("chapter", 1.0)),
            Command::ChapterPrev => self.act(ui, |p| p.nudge("chapter", -1.0)),
        }
    }

    pub(super) fn handle(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.shutdown(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::Dialog(id, inner) => self.dialog_event(ui, id, *inner),
            Event::WindowState { fullscreen, .. } => {
                if fullscreen != self.fullscreen {
                    self.apply_fullscreen(ui, fullscreen);
                }
            }
            e if self.plex_event(ui, &e) => {}
            Event::RowSelected(..) => self.sync_files(ui),
            Event::Changed(w) if w == self.ids.seek => self.seek(ui, false),
            Event::Submitted(w) if w == self.ids.seek => self.seek(ui, true),
            Event::Changed(w) if w == self.ids.volume => {
                let v = ui.get(self.ids.volume).map_or(0.0, Slider::value);
                self.act(ui, |p| p.set_volume(v));
            }
            Event::RowActivated(w, key) => self.activated(ui, w, key),
            Event::Pointer(w, _, rot_ui::PointerEvent::Move { .. }) if w == self.ids.video.id() => {
                self.reveal(ui);
            }
            Event::Activated(w, _) if w == self.ids.video => {
                ui.set_fullscreen(!self.fullscreen);
            }
            Event::SurfaceReady(w, native) if w == self.ids.video => {
                self.stop_video();
                self.native = Some(native);
                self.sync_video(ui);
            }
            Event::SurfaceLost(w) if w == self.ids.video => {
                self.stop_video();
                self.native = None;
            }
            Event::SurfaceResized(w, size, _) if w == self.ids.video => {
                self.size = Some(size);
                match &self.video {
                    Some(v) => v.resize(size),
                    None => self.sync_video(ui),
                }
            }
            Event::Dropped(_, data, _) => {
                let bytes = data.produce("text/uri-list").unwrap_or_default();
                let paths: Vec<String> = rot_ui::uri_list_paths(&bytes)
                    .iter()
                    .map(|p: &PathBuf| p.to_string_lossy().into_owned())
                    .collect();
                self.open_paths(ui, &paths, true);
            }
            _ => {}
        }
    }

    fn seek(&mut self, ui: &mut Ui, exact: bool) {
        let frac = ui.get(self.ids.seek).map_or(0.0, Slider::value) / SEEK_MAX;
        self.dragging = !exact;
        let at = frac * self.props.duration;
        if self.props.duration > 0.0 {
            self.act(ui, |p| p.seek_to(at, exact));
        }
    }

    fn activated(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, key: u64) {
        if w == self.ids.queue
            && let Ok(i) = usize::try_from(key)
        {
            self.act(ui, |p| p.play_index(i));
        }
    }
}
