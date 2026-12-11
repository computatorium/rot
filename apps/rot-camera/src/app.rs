use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use rot_capture::deliver::{self, Action, Delivered};
use rot_core::config::{LayerTexts, Loaded};
use rot_desktop::abus;
use rot_desktop::session::{self, SessionEvent};
use rot_sys::cancel::CancelToken;
use rot_sys::poll;
use rot_sys::v4l2::{self, Info, Mode as CamMode};
use rot_ui::standard::{Component, Configured, Standard, problem_line};
use rot_ui::{
    Align, App, Button, ButtonStyle, ComboBox, Container, Empty, Event, IconGrid, Id, Image,
    ImageView, JobFailed, Label, Layout, MenuBar, MenuItem, MenuSpec, Message, SearchField,
    Separator, Slider, Space, StatusBar, StatusReport, Switch, Tone, Ui, Waker, WidgetId,
    standard_menu_bar,
};

use crate::camera::{Clip, Fault, Look, Recording, Report, Session, Signal};
use crate::config::{Config, Mode, Resolution};
use crate::filters::{FILTERS, Group, Raster};
use crate::glyphs::Typeface;
use crate::overlay::Overlay;
use crate::rail::{Swatch, Swatches};
use crate::shots::{self, Kind};

const ABOUT: rot_ui::About = rot_ui::about!("Camera", "camera-photo");
const FLASH: Duration = Duration::from_millis(140);
const BURST_GAP: Duration = Duration::from_millis(450);
const BURST_SHOTS: usize = 4;
const SECOND: Duration = Duration::from_secs(1);
const RESCAN: Duration = Duration::from_millis(500);
const PERSIST: Duration = Duration::from_millis(400);
const PLUG_WAIT: Duration = Duration::from_millis(500);
struct Cameras(v4l2::Listing);
struct Power(SessionEvent);
struct Acted {
    action: Action,
    key: u64,
    result: Result<(), String>,
}
struct Plugged;
struct Tick(u64);
struct FlashEnd;
struct Persist(u64);
struct Strip(Vec<(PathBuf, Kind, Option<Image>)>);
struct Saved(Result<(Delivered, Option<Image>), String>);

#[derive(Clone, Debug)]
enum Notice {
    NoCamera,
    Denied,
    Busy,
    Permission,
    Gone,
    Failed(String),
}

impl Notice {
    fn of(e: &v4l2::Error) -> Notice {
        match e {
            v4l2::Error::Busy => Notice::Busy,
            v4l2::Error::Permission => Notice::Permission,
            v4l2::Error::Missing | v4l2::Error::Gone => Notice::Gone,
            other => Notice::Failed(other.to_string()),
        }
    }

    fn empty(&self) -> Empty {
        let (title, hint) = match self {
            Notice::NoCamera => (
                "No camera found".to_string(),
                "Plug in a webcam. Rot Camera lists it as soon as the system does.".to_string(),
            ),
            Notice::Denied | Notice::Permission => (
                "Rot Camera may not use the camera".to_string(),
                "Cameras are given to whoever is at the keyboard of an active session. Check that this is a local login and not a remote or background one, and that no policy blocks the device."
                    .to_string(),
            ),
            Notice::Busy => (
                "The camera is busy".to_string(),
                "Another program is using it. Close that program, then press F5.".to_string(),
            ),
            Notice::Gone => (
                "The camera was unplugged".to_string(),
                "Plug it in again and it comes back by itself.".to_string(),
            ),
            Notice::Failed(why) => (
                "The camera could not start".to_string(),
                format!("{why}. Press F5 to try again."),
            ),
        };
        Empty::new(title).hint(hint).icon("camera-photo-symbolic")
    }
}

struct Entry {
    key: u64,
    path: PathBuf,
    kind: Kind,
}

enum Phase {
    Idle,
    Counting {
        left: u32,
        token: u64,
    },
    Burst {
        stills: Vec<Arc<Raster>>,
        token: u64,
    },
    Recording {
        since: Instant,
        token: u64,
    },
    Finishing,
}

pub struct CameraApp {
    cfg: Config,
    component: Component,
    menu: Id<MenuBar>,
    status: Id<StatusBar>,
    preview: Id<ImageView>,
    overlay: Id<Overlay>,
    rail: Id<Container>,
    search: Id<SearchField>,
    family: Id<ComboBox>,
    swatches: Id<IconGrid<Swatches>>,
    recent: Id<IconGrid<Swatches>>,
    cameras_box: Id<ComboBox>,
    sizes_box: Id<ComboBox>,
    mirror: Id<Switch>,
    strength: Id<Slider>,
    shutter: Id<Button>,
    mode_buttons: [Id<Button>; 3],
    filters_button: Id<Button>,
    waker: Option<Waker>,
    cameras: Vec<Info>,
    denied: bool,
    device: Option<PathBuf>,
    session: Option<Session>,
    session_id: u64,
    mode: Option<CamMode>,
    glyphs: Arc<Typeface>,
    notice: Option<Notice>,
    shown: bool,
    filters_open: bool,
    visible: bool,
    locked: bool,
    asleep: bool,
    phase: Phase,
    generation: u64,
    entries: Vec<Entry>,
    next_key: u64,
    target: Option<u64>,
    thumbs: Vec<Option<Image>>,
    family_pick: Option<Group>,
    plug: CancelToken,
    preferences: Option<Option<String>>,
}

impl CameraApp {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        preferences: Option<Option<String>>,
    ) -> CameraApp {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let m = ui.theme().metrics;
        let (style, ink) = {
            let t = ui.theme();
            (
                t.role_style(rot_ui::TextRole::Mono).clone(),
                t.tokens.colors.text,
            )
        };
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(root, menu_bar(), Layout::default());
        ui.add(root, Separator::horizontal(), Layout::default());
        let body = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let main = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let stage = ui.add(main, Container::new(), Layout::overlay().grow(1.0));
        let mut view = ImageView::new();
        view.set_empty(Some(Notice::NoCamera.empty()));
        let preview = ui.add(stage, view, Layout::default());
        let overlay = ui.add(stage, Overlay::default(), Layout::default());
        ui.add(main, Separator::horizontal(), Layout::default());
        let bar = ui.add(
            main,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let cameras_box = ui.add(
            bar,
            ComboBox::new(Vec::<String>::new(), None),
            Layout::default(),
        );
        let sizes_box = ui.add(
            bar,
            ComboBox::new(Resolution::PRESETS.iter().map(|s| s.1), None),
            Layout::default(),
        );
        let mirror = ui.add(
            bar,
            Switch::new("Mirror", cfg.camera.mirror),
            Layout::default(),
        );
        ui.add(bar, Container::new(), Layout::default().grow(1.0));
        let mode_buttons =
            Mode::ALL.map(|mode| ui.add(bar, Button::new(mode.label()), Layout::default()));
        let shutter = ui.add(
            bar,
            Button::new("Take photo").style(ButtonStyle::Primary),
            Layout::default()
                .min_w(m.sidebar_w * 0.75)
                .min_h(m.control_h * 1.5),
        );
        ui.add(bar, Container::new(), Layout::default().grow(1.0));
        let strength = ui.add(
            bar,
            Slider::new(0.0, 100.0, f64::from(cfg.camera.strength))
                .step(1.0)
                .unit("%"),
            Layout::default().width(m.search_w),
        );
        let filters_button = ui.add(bar, Button::new("Filters"), Layout::default());
        let rail = ui.add(
            body,
            Container::new(),
            Layout::row().align(Align::Stretch),
        );
        ui.add(rail, Separator::vertical(), Layout::default());
        let column = ui.add(
            rail,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Stretch)
                .width(m.form_control_w + m.scrollbar),
        );
        let search = ui.add(
            column,
            SearchField::new().placeholder("Search filters"),
            Layout::default(),
        );
        let family = ui.add(
            column,
            ComboBox::new(
                std::iter::once("All families").chain(Group::ALL.iter().map(|g| g.name())),
                Some(0),
            ),
            Layout::default(),
        );
        let swatches = ui.add(
            column,
            IconGrid::new(Swatches::default())
                .multi(false)
                .icon_size(m.icon_xl2),
            Layout::default().grow(1.0),
        );
        ui.add(column, Separator::horizontal(), Layout::default());
        ui.add(
            column,
            Label::new("Recent shots").tone(Tone::Muted),
            Layout::default(),
        );
        let recent = ui.add(
            column,
            IconGrid::new(Swatches::default())
                .multi(false)
                .icon_size(m.icon_lg),
            Layout::default().height(m.control_h * 4.0),
        );
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let mut app = CameraApp {
            cfg,
            component,
            menu,
            status,
            preview,
            overlay,
            rail,
            search,
            family,
            swatches,
            recent,
            cameras_box,
            sizes_box,
            mirror,
            strength,
            shutter,
            mode_buttons,
            filters_button,
            waker: None,
            cameras: Vec::new(),
            denied: false,
            device: None,
            session: None,
            session_id: 0,
            mode: None,
            glyphs: Arc::new(Typeface::new(style, ink)),
            notice: Some(Notice::NoCamera),
            shown: false,
            filters_open: true,
            visible: true,
            locked: false,
            asleep: false,
            phase: Phase::Idle,
            generation: 0,
            entries: Vec::new(),
            next_key: 0,
            target: None,
            thumbs: vec![None; FILTERS.len() + 1],
            family_pick: None,
            plug: CancelToken::new(),
            preferences,
        };
        app.fill_filters(ui);
        app.sync_controls(ui);
        if let Some(p) = problem {
            app.problem(ui, p);
        }
        app
    }

    fn look(&self) -> Look {
        Look {
            filter: self.cfg.camera.filter.0,
            strength: f32::from(self.cfg.camera.strength.min(100)) / 100.0,
            mirror: self.cfg.camera.mirror,
        }
    }

    fn filter_index(&self) -> usize {
        self.cfg
            .camera
            .filter
            .0
            .and_then(|f| FILTERS.iter().position(|x| x.id == f.id))
            .map_or(0, |i| i + 1)
    }

    fn wanted(&self) -> bool {
        self.visible && !self.locked && !self.asleep
    }

    fn absent(&self) -> Notice {
        if self.denied {
            Notice::Denied
        } else {
            Notice::NoCamera
        }
    }

    fn fill_filters(&mut self, ui: &mut Ui) {
        let query = ui
            .get(self.search)
            .map(|s| s.value().trim().to_lowercase())
            .unwrap_or_default();
        let swatch = |key: usize, name: &str| Swatch {
            key: key as u64,
            name: name.to_string(),
            image: self.thumbs.get(key).cloned().flatten(),
            icon: None,
        };
        let mut rows = Vec::new();
        if query.is_empty() && self.family_pick.is_none() {
            rows.push(swatch(0, "None"));
        }
        rows.extend(
            FILTERS
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    self.family_pick.is_none_or(|g| g == f.group)
                        && (query.is_empty() || f.name.to_lowercase().contains(&query))
                })
                .map(|(i, f)| swatch(i + 1, f.name)),
        );
        let at = self.filter_index() as u64;
        ui.update(self.swatches, |g| {
            let c = g.update(|m| m.set(rows));
            g.select_keys(&[at]);
            c
        });
    }

    fn sync_controls(&mut self, ui: &mut Ui) {
        let look = self.look();
        let mode = self.cfg.shot.mode;
        let shutter = self.shutter_label();
        let adjustable = look.filter.is_some_and(|f| f.adjustable);
        let at = self.filter_index() as u64;
        let size = Resolution::PRESETS
            .iter()
            .position(|s| s.2 == self.cfg.camera.resolution)
            .unwrap_or(0);
        ui.update(self.mirror, |s| s.set_value(look.mirror));
        ui.update(self.sizes_box, |c| c.set_value(Some(size)));
        ui.update(self.strength, |s| {
            s.set_value(f64::from(self.cfg.camera.strength))
        });
        ui.set_hidden(self.strength, !adjustable);
        ui.update(self.swatches, |g| g.select_keys(&[at]));
        ui.set_hidden(self.rail, !self.filters_open);
        for (id, m) in self.mode_buttons.iter().zip(Mode::ALL) {
            let style = if m == mode {
                ButtonStyle::Primary
            } else {
                ButtonStyle::Standard
            };
            ui.update(*id, |b| b.set_style(style));
        }
        ui.update(self.shutter, |b| b.set_label(shutter));
        ui.update(self.filters_button, |b| {
            b.set_style(if self.filters_open {
                ButtonStyle::Primary
            } else {
                ButtonStyle::Standard
            })
        });
        ui.update(self.menu, |m| {
            m.set_checked("mirror", look.mirror) | m.set_checked("filters", self.filters_open)
        });
        if let Some(s) = &self.session {
            s.set_look(look);
        }
    }

    fn shutter_label(&self) -> &'static str {
        match self.phase {
            Phase::Counting { .. } => "Cancel",
            Phase::Burst { .. } => "Cancel",
            Phase::Recording { .. } => "Stop",
            Phase::Finishing => "Saving",
            Phase::Idle => match self.cfg.shot.mode {
                Mode::Photo => "Take photo",
                Mode::Burst => "Take burst",
                Mode::Video => "Record",
            },
        }
    }

    fn persist(&self, ui: &mut Ui, path: &str, value: &str) {
        if let Err(e) = self.component.set(path, value) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn scan(&self) {
        if let Some(w) = &self.waker {
            let _ = w.spawn_job("camera-scan", || Cameras(v4l2::list()));
        }
    }

    fn load_strip(&self) {
        let (photos, videos) = (self.cfg.shot.dir(), self.cfg.video.dir());
        if let Some(w) = &self.waker {
            let _ = w.spawn_job("camera-strip", move || {
                Strip(
                    shots::recent(&photos, &videos)
                        .into_iter()
                        .map(|(p, kind)| {
                            let t = (kind == Kind::Photo)
                                .then(|| shots::thumbnail(&p))
                                .flatten();
                            (p, kind, t)
                        })
                        .collect(),
                )
            });
        }
    }

    fn watch_power(&self, waker: &Waker) {
        let waker = waker.clone();
        let _ = std::thread::Builder::new()
            .name("camera-session".into())
            .spawn(move || {
                async_io::block_on(abus::supervise_bus(
                    "rot-camera",
                    "login session",
                    true,
                    Ok,
                    |_| true,
                    move |conn| {
                        let waker = waker.clone();
                        async move {
                            let mut events =
                                session::events(&conn).await.map_err(|e| e.to_string())?;
                            while let Some(event) = events.next().await {
                                if !waker.send(Power(event)) {
                                    return Ok(());
                                }
                            }
                            Err("the login session signal stream ended".to_string())
                        }
                    },
                ));
            });
    }

    fn watch_plug(&self, waker: &Waker) {
        let (token, w) = (self.plug.clone(), waker.clone());
        let _ = std::thread::Builder::new()
            .name("camera-plug".into())
            .spawn(move || {
                let Ok(plug) = v4l2::Plug::new() else { return };
                while !token.is_cancelled() {
                    let mut entries = [poll::Entry::new(plug.fd(), poll::Interest::Readable)];
                    if poll::wait(&mut entries, Some(PLUG_WAIT)).unwrap_or(0) > 0 && plug.changed()
                    {
                        w.send(Plugged);
                    }
                }
            });
    }

    fn show_notice(&mut self, ui: &mut Ui, notice: Notice) {
        self.session = None;
        self.mode = None;
        self.shown = false;
        self.phase = Phase::Idle;
        self.next_token();
        ui.update(self.overlay, |o| {
            o.set_count(None) | o.set_timer(None)
        });
        let empty = notice.empty();
        self.notice = Some(notice);
        ui.update(self.preview, |v| {
            let a = v.set_image(None);
            v.set_empty(Some(empty)) | a
        });
        ui.update(self.status, |s| s.set_field("camera", ""));
    }

    fn open(&mut self, ui: &mut Ui) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        self.session = None;
        let Some(device) = self.device.clone() else {
            let notice = self.absent();
            self.show_notice(ui, notice);
            return;
        };
        self.session_id += 1;
        self.session = Some(Session::start(
            self.session_id,
            device,
            self.cfg.camera.resolution.want(),
            self.look(),
            self.glyphs.clone(),
            &waker,
        ));
        if let Some(s) = &self.session {
            s.set_tiles(self.filters_open);
        }
    }

    fn choose_device(&mut self, ui: &mut Ui) {
        let wanted = self.cfg.camera.device.as_str();
        let chosen = self
            .cameras
            .iter()
            .find(|c| !wanted.is_empty() && c.path.to_string_lossy() == wanted)
            .or_else(|| self.cameras.first())
            .map(|c| c.path.clone());
        let at = self
            .cameras
            .iter()
            .position(|c| Some(&c.path) == chosen.as_ref());
        let names: Vec<String> = self.cameras.iter().map(|c| c.name.clone()).collect();
        ui.update(self.cameras_box, |c| {
            let a = c.set_items(names);
            c.set_value(at) | a
        });
        if chosen != self.device || (self.session.is_none() && chosen.is_some()) {
            self.device = chosen;
            self.open(ui);
        } else if self.device.is_none() {
            let notice = self.absent();
            self.show_notice(ui, notice);
        }
    }

    fn signal(&mut self, ui: &mut Ui, signal: Signal) {
        if signal.session != self.session_id {
            return;
        }
        match signal.report {
            Report::Opened(r) => self.opened(ui, r),
            Report::Preview(img) => self.frame(ui, img),
            Report::Tiles(batch) => self.thumbnails(ui, batch),
            Report::Lost(Fault::Camera(e)) => self.show_notice(ui, Notice::of(&e)),
            Report::Lost(Fault::Decode(why)) => self.show_notice(ui, Notice::Failed(why)),
            Report::Recorded(r) => self.recorded(ui, r),
        }
    }

    fn thumbnails(&mut self, ui: &mut Ui, batch: Vec<(usize, Image)>) {
        for (i, img) in &batch {
            if let Some(slot) = self.thumbs.get_mut(*i) {
                *slot = Some(img.clone());
            }
        }
        ui.update(self.swatches, |g| {
            g.update(|m| {
                for row in m.rows_mut() {
                    if let Some((_, img)) = batch.iter().find(|(i, _)| *i as u64 == row.key) {
                        row.image = Some(img.clone());
                    }
                }
            })
        });
    }

    fn settle(&mut self, ui: &mut Ui) {
        if self.wanted() {
            if self.session.is_none() && self.device.is_some() {
                self.open(ui);
            }
            return;
        }
        match self.phase {
            Phase::Recording { .. } => {
                self.phase = Phase::Finishing;
                if let Some(s) = &self.session {
                    s.stop_recording();
                }
                self.sync_controls(ui);
            }
            Phase::Finishing => {}
            _ => self.release(ui),
        }
    }

    fn release(&mut self, ui: &mut Ui) {
        self.session = None;
        self.shown = false;
        self.phase = Phase::Idle;
        self.next_token();
        ui.update(self.overlay, |o| {
            o.set_count(None) | o.set_timer(None)
        });
        self.sync_controls(ui);
    }

    fn power(&mut self, ui: &mut Ui, event: SessionEvent) {
        match event {
            SessionEvent::Sleep(on) => self.asleep = on,
            SessionEvent::Lock => self.locked = true,
            SessionEvent::Unlock => self.locked = false,
            SessionEvent::LockedHint(on) => self.locked = on,
        }
        self.settle(ui);
    }

    fn opened(&mut self, ui: &mut Ui, r: Result<CamMode, v4l2::Error>) {
        match r {
            Ok(mode) => {
                self.mode = Some(mode);
                self.notice = None;
                let info = format!("{} \u{d7} {}, {} fps", mode.width, mode.height, mode.fps);
                ui.update(self.status, |s| s.set_field("camera", info));
            }
            Err(e) => self.show_notice(ui, Notice::of(&e)),
        }
    }

    fn frame(&mut self, ui: &mut Ui, img: Image) {
        if !self.shown {
            self.shown = true;
            ui.update(self.preview, |v| {
                let a = v.set_empty(None);
                v.set_image(Some(img.clone())) | a
            });
        } else {
            ui.update(self.preview, |v| v.set_frame(img));
        }
    }

    fn next_token(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn after(&self, delay: Duration, msg: impl std::any::Any + Send) {
        if let Some(w) = &self.waker {
            w.send_after(delay, msg);
        }
    }

    fn shutter_pressed(&mut self, ui: &mut Ui) {
        match self.phase {
            Phase::Recording { .. } => {
                self.phase = Phase::Finishing;
                if let Some(s) = &self.session {
                    s.stop_recording();
                }
            }
            Phase::Counting { .. } | Phase::Burst { .. } => {
                self.next_token();
                self.phase = Phase::Idle;
                ui.update(self.overlay, |o| o.set_count(None));
            }
            Phase::Finishing => {}
            Phase::Idle => {
                if self.session.is_none() || !self.shown {
                    self.problem(ui, "There is no picture from a camera to take yet.");
                    return;
                }
                let n = self.cfg.shot.countdown;
                if n == 0 {
                    self.fire(ui);
                } else {
                    let token = self.next_token();
                    self.phase = Phase::Counting { left: n, token };
                    ui.update(self.overlay, |o| o.set_count(Some(n)));
                    self.after(SECOND, Tick(token));
                }
            }
        }
        self.sync_controls(ui);
    }

    fn flash(&mut self, ui: &mut Ui) {
        if self.cfg.shot.flash {
            ui.update(self.overlay, |o| o.set_flash(true));
            self.after(FLASH, FlashEnd);
        }
    }

    fn fire(&mut self, ui: &mut Ui) {
        ui.update(self.overlay, |o| o.set_count(None));
        match self.cfg.shot.mode {
            Mode::Photo => {
                self.phase = Phase::Idle;
                self.flash(ui);
                self.take_photo(ui);
            }
            Mode::Burst => {
                let token = self.next_token();
                self.phase = Phase::Burst {
                    stills: Vec::new(),
                    token,
                };
                self.burst_step(ui, token);
            }
            Mode::Video => self.start_video(ui),
        }
    }

    fn take_photo(&mut self, ui: &mut Ui) {
        let Some(session) = &self.session else { return };
        let Some(still) = session.still() else {
            self.problem(ui, "The camera has not sent a picture yet.");
            return;
        };
        let (look, shot, glyphs) = (self.look(), self.cfg.shot.clone(), session.glyphs());
        if let Some(w) = &self.waker {
            let _ = w.spawn_job("camera-photo", move || {
                let developed = shots::develop(&still, &look, glyphs.as_ref());
                Saved(save(developed, &shot))
            });
        }
    }

    fn burst_step(&mut self, ui: &mut Ui, token: u64) {
        let still = self.session.as_ref().and_then(Session::still);
        let Phase::Burst {
            stills,
            token: current,
        } = &mut self.phase
        else {
            return;
        };
        if *current != token {
            return;
        }
        stills.extend(still);
        let done = stills.len() >= BURST_SHOTS;
        let taken = std::mem::take(stills);
        if !done {
            *stills = taken;
            self.flash(ui);
            self.after(BURST_GAP, Tick(token));
            return;
        }
        self.phase = Phase::Idle;
        self.flash(ui);
        let (look, shot) = (self.look(), self.cfg.shot.clone());
        let glyphs = self.glyphs.clone();
        if let Some(w) = &self.waker {
            let _ = w.spawn_job("camera-burst", move || {
                let r = shots::burst(&taken, &look, glyphs.as_ref())
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|sheet| save(sheet, &shot));
                Saved(r)
            });
        }
        self.sync_controls(ui);
    }

    fn start_video(&mut self, ui: &mut Ui) {
        let (Some(session), Some(mode)) = (&self.session, self.mode) else {
            return;
        };
        let started = shots::video_plan(&self.cfg.video, mode.fps)
            .and_then(|plan| Ok((plan, shots::clip_name(&self.cfg.video)?)));
        match started {
            Ok((plan, path)) => {
                session.record(Recording { plan, path });
                let token = self.next_token();
                self.phase = Phase::Recording {
                    since: Instant::now(),
                    token,
                };
                let text = self.recording_text(0);
                ui.update(self.overlay, |o| o.set_timer(Some(text)));
                self.after(SECOND, Tick(token));
            }
            Err(e) => {
                self.phase = Phase::Idle;
                self.problem(ui, format!("{e:#}"));
            }
        }
    }

    fn recording_text(&self, seconds: u64) -> String {
        let time = rot_core::fmt::hms(seconds);
        if self.cfg.video.microphone {
            format!("{time}  \u{b7}  Microphone on")
        } else {
            time
        }
    }

    fn tick(&mut self, ui: &mut Ui, token: u64) {
        match &mut self.phase {
            Phase::Counting { left, token: t } if *t == token => {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    self.fire(ui);
                } else {
                    let n = *left;
                    ui.update(self.overlay, |o| o.set_count(Some(n)));
                    self.after(SECOND, Tick(token));
                }
            }
            Phase::Burst { token: t, .. } if *t == token => self.burst_step(ui, token),
            Phase::Recording { since, token: t } if *t == token => {
                let secs = since.elapsed().as_secs();
                let text = self.recording_text(secs);
                ui.update(self.overlay, |o| o.set_timer(Some(text)));
                self.after(SECOND, Tick(token));
            }
            _ => {}
        }
        self.sync_controls(ui);
    }

    fn saved(&mut self, ui: &mut Ui, r: Result<(Delivered, Option<Image>), String>) {
        match r {
            Ok((done, thumb)) => {
                if let Some(path) = done.path {
                    let name = file_name(&path);
                    self.push_entry(ui, path, Kind::Photo, thumb);
                    self.say(ui, format!("Saved {name}"));
                }
            }
            Err(e) => self.problem(ui, e),
        }
    }

    fn recorded(&mut self, ui: &mut Ui, r: Result<Clip, String>) {
        self.phase = Phase::Idle;
        ui.update(self.overlay, |o| o.set_timer(None));
        match r {
            Ok(clip) => {
                let name = file_name(&clip.path);
                self.say(
                    ui,
                    format!(
                        "Saved {name}, {}, {}",
                        rot_core::fmt::hms(clip.seconds),
                        rot_core::fmt::bytes(clip.size_bytes)
                    ),
                );
                self.push_entry(ui, clip.path, Kind::Video, None);
            }
            Err(e) => self.problem(ui, e),
        }
        if self.wanted() {
            self.sync_controls(ui);
        } else {
            self.release(ui);
        }
    }

    fn push_entry(&mut self, ui: &mut Ui, path: PathBuf, kind: Kind, image: Option<Image>) {
        let key = self.fresh_key();
        let row = swatch_of(key, &path, kind, image);
        self.entries.insert(0, Entry { key, path, kind });
        self.entries.truncate(shots::STRIP_LEN);
        ui.update(self.recent, |g| {
            g.update(|m| {
                m.rows_mut().insert(0, row);
                m.rows_mut().truncate(shots::STRIP_LEN);
            })
        });
    }

    fn fresh_key(&mut self) -> u64 {
        self.next_key += 1;
        self.next_key
    }

    fn strip_loaded(&mut self, ui: &mut Ui, items: Vec<(PathBuf, Kind, Option<Image>)>) {
        self.entries.clear();
        let mut rows = Vec::new();
        for (path, kind, image) in items {
            let key = self.fresh_key();
            rows.push(swatch_of(key, &path, kind, image));
            self.entries.push(Entry { key, path, kind });
        }
        ui.update(self.recent, |g| g.update(|m| m.set(rows)));
    }

    fn act(&mut self, ui: &mut Ui, action: Action, key: Option<u64>) {
        let Some(entry) = key.and_then(|k| self.entries.iter().find(|e| e.key == k)) else {
            return;
        };
        if entry.kind == Kind::Video && action == Action::Edit {
            self.problem(ui, "Image edits pictures, not videos.");
            return;
        }
        let (path, key) = (entry.path.clone(), entry.key);
        if let Some(w) = &self.waker {
            let _ = w.spawn_job("camera-act", move || Acted {
                action,
                key,
                result: deliver::act(action, &path).map_err(|e| format!("{e:#}")),
            });
        }
    }

    fn acted(&mut self, ui: &mut Ui, done: Acted) {
        match (done.result, done.action) {
            (Ok(()), Action::Delete) => {
                self.entries.retain(|e| e.key != done.key);
                ui.update(self.recent, |g| {
                    g.update(|m| m.rows_mut().retain(|r| r.key != done.key))
                });
                self.say(ui, "Moved to the Trash");
            }
            (Ok(()), Action::Copy) => self.say(ui, "Copied"),
            (Ok(()), _) => {}
            (Err(e), _) => self.problem(ui, e),
        }
    }

    fn set_filter(&mut self, ui: &mut Ui, index: usize) {
        let total = FILTERS.len() + 1;
        let index = index.min(total - 1);
        let pick = index.checked_sub(1).and_then(|i| FILTERS.get(i));
        self.cfg.camera.filter = crate::config::Pick(pick);
        self.persist(ui, "camera.filter", pick.map_or("none", |f| f.id));
        self.sync_controls(ui);
        let text = pick.map_or("No filter".to_string(), |f| {
            format!("{} ({})", f.name, f.group.name())
        });
        self.say(ui, text);
    }

    fn step_filter(&mut self, ui: &mut Ui, forward: bool) {
        let total = FILTERS.len() + 1;
        let at = self.filter_index();
        let next = if forward {
            (at + 1) % total
        } else {
            (at + total - 1) % total
        };
        self.set_filter(ui, next);
    }

    fn set_mode(&mut self, ui: &mut Ui, mode: Mode) {
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        self.cfg.shot.mode = mode;
        self.persist(ui, "shot.mode", mode.key());
        self.sync_controls(ui);
    }

    fn toggle_mirror(&mut self, ui: &mut Ui) {
        self.cfg.camera.mirror = !self.cfg.camera.mirror;
        let text = self.cfg.camera.mirror.to_string();
        self.persist(ui, "camera.mirror", &text);
        self.sync_controls(ui);
    }

    fn toggle_filters(&mut self, ui: &mut Ui) {
        self.filters_open = !self.filters_open;
        if let Some(s) = &self.session {
            s.set_tiles(self.filters_open);
        }
        self.sync_controls(ui);
    }

    fn back(&mut self, ui: &mut Ui) {
        if matches!(self.phase, Phase::Counting { .. } | Phase::Burst { .. }) {
            self.shutter_pressed(ui);
        } else if self.filters_open {
            self.toggle_filters(ui);
        }
    }

    fn next_camera(&mut self, ui: &mut Ui) {
        if self.cameras.len() < 2 || !matches!(self.phase, Phase::Idle) {
            return;
        }
        let at = self
            .cameras
            .iter()
            .position(|c| Some(&c.path) == self.device.as_ref())
            .map_or(0, |i| (i + 1) % self.cameras.len());
        self.pick_camera(ui, at);
    }

    fn pick_camera(&mut self, ui: &mut Ui, at: usize) {
        let Some(cam) = self.cameras.get(at) else {
            return;
        };
        let path = cam.path.to_string_lossy().into_owned();
        self.cfg.camera.device = path.clone();
        self.persist(ui, "camera.device", &path);
        self.choose_device(ui);
    }

    fn pick_size(&mut self, ui: &mut Ui, at: usize) {
        let Some((key, _, size)) = Resolution::PRESETS.get(at) else {
            return;
        };
        self.cfg.camera.resolution = *size;
        self.persist(ui, "camera.resolution", key);
        if matches!(self.phase, Phase::Idle) {
            self.open(ui);
        }
    }

    fn set_visible(&mut self, ui: &mut Ui, visible: bool) {
        self.visible = visible;
        self.settle(ui);
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" | "close" => ui.quit(),
            c if self.handle_standard(ui, c) => {}
            "shutter" => self.shutter_pressed(ui),
            "mode_photo" => self.set_mode(ui, Mode::Photo),
            "mode_burst" => self.set_mode(ui, Mode::Burst),
            "mode_video" => self.set_mode(ui, Mode::Video),
            "filters" => self.toggle_filters(ui),
            "filter_next" => self.step_filter(ui, true),
            "filter_prev" => self.step_filter(ui, false),
            "filter_none" => self.set_filter(ui, 0),
            "mirror" => self.toggle_mirror(ui),
            "back" => self.back(ui),
            "next_camera" => self.next_camera(ui),
            "refresh" => self.scan(),
            "strip_open" => self.act(ui, Action::Open, self.target),
            "strip_reveal" => self.act(ui, Action::Reveal, self.target),
            "strip_copy" => self.act(ui, Action::Copy, self.target),
            "strip_edit" => self.act(ui, Action::Edit, self.target),
            "strip_delete" => self.act(ui, Action::Delete, self.target),
            _ => {}
        }
    }

    fn strip_menu(&self, key: u64) -> rot_ui::Menu {
        let video = self
            .entries
            .iter()
            .any(|e| e.key == key && e.kind == Kind::Video);
        let mut items = vec![
            MenuItem::new("Open", "strip_open"),
            MenuItem::new("Show in folder", "strip_reveal"),
        ];
        if !video {
            items.push(MenuItem::new("Copy", "strip_copy"));
            items.push(MenuItem::new("Edit in Image", "strip_edit"));
        }
        items.push(MenuItem::separator());
        items.push(MenuItem::new("Move to Trash", "strip_delete"));
        rot_ui::Menu::new(items)
    }

    fn clicked(&mut self, ui: &mut Ui, w: WidgetId) {
        if w == self.shutter.id() {
            self.shutter_pressed(ui);
        } else if w == self.filters_button.id() {
            self.toggle_filters(ui);
        } else if let Some(m) = self
            .mode_buttons
            .iter()
            .zip(Mode::ALL)
            .find(|(b, _)| b.id() == w)
            .map(|(_, m)| m)
        {
            self.set_mode(ui, m);
        }
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn swatch_of(key: u64, path: &std::path::Path, kind: Kind, image: Option<Image>) -> Swatch {
    Swatch {
        key,
        name: path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        image,
        icon: (kind == Kind::Video).then_some("video-x-generic-symbolic"),
    }
}

fn save(
    developed: Raster,
    shot: &crate::config::Shot,
) -> Result<(Delivered, Option<Image>), String> {
    let thumb_src = developed.fit(shots::STRIP_THUMB as usize);
    let done = shots::save(developed, shot, shots::folder(shot)).map_err(|e| format!("{e:#}"))?;
    let thumb = Image::from_rgba(thumb_src.w as u32, thumb_src.h as u32, thumb_src.px).ok();
    Ok((done, thumb))
}

fn menu_bar() -> MenuBar {
    let item = |label: &str, command: &str| MenuItem::new(label, command);
    standard_menu_bar(MenuSpec {
        file: vec![
            item("Take the shot", "shutter"),
            item("Next camera", "next_camera"),
        ],
        view: vec![
            item("Filters", "filters").checkable(true),
            item("Mirror", "mirror").checkable(true),
            MenuItem::separator(),
            item("Next filter", "filter_next"),
            item("Previous filter", "filter_prev"),
            item("No filter", "filter_none"),
        ],
        menus: vec![(
            "Mode".to_string(),
            vec![
                item("Photo", "mode_photo"),
                item("Burst of four", "mode_burst"),
                item("Video", "mode_video"),
            ],
        )],
        ..MenuSpec::default()
    })
}

impl App for CameraApp {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.watch_plug(&waker);
        self.watch_power(&waker);
        self.waker = Some(waker);
        self.bind_keys(ui);
        self.scan();
        self.load_strip();
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Signal>() {
            Ok(sig) => return self.signal(ui, *sig),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Cameras>() {
            Ok(c) => {
                self.denied = c.0.cameras.is_empty() && !c.0.denied.is_empty();
                self.cameras = c.0.cameras;
                return self.choose_device(ui);
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Plugged>() {
            Ok(_) => return self.after(RESCAN, Rescan),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Rescan>() {
            Ok(_) => return self.scan(),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Power>() {
            Ok(p) => return self.power(ui, p.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Tick>() {
            Ok(t) => return self.tick(ui, t.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<FlashEnd>() {
            Ok(_) => {
                ui.update(self.overlay, |o| o.set_flash(false));
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Persist>() {
            Ok(p) => {
                if p.0 == self.generation {
                    let text = self.cfg.camera.strength.to_string();
                    self.persist(ui, "camera.strength", &text);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Strip>() {
            Ok(s) => return self.strip_loaded(ui, s.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Saved>() {
            Ok(s) => return self.saved(ui, s.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Acted>() {
            Ok(a) => return self.acted(ui, *a),
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.command(ui, "quit"),
            Event::Command(c) => self.command(ui, &c),
            Event::Visible(v) => self.set_visible(ui, v),
            Event::Clicked(w) => self.clicked(ui, w),
            Event::Toggled(w, _) if w == self.mirror.id() => self.toggle_mirror(ui),
            Event::SelectionChanged(w, at) if w == self.cameras_box.id() => {
                self.pick_camera(ui, at)
            }
            Event::SelectionChanged(w, at) if w == self.sizes_box.id() => self.pick_size(ui, at),
            Event::SelectionChanged(w, at) if w == self.family.id() => {
                self.family_pick = at.checked_sub(1).and_then(|i| Group::ALL.get(i).copied());
                self.fill_filters(ui);
            }
            Event::Changed(w) if w == self.search.id() => self.fill_filters(ui),
            Event::RowSelected(w, Some(key)) | Event::RowActivated(w, key)
                if w == self.swatches.id() =>
            {
                if key as usize != self.filter_index() {
                    self.set_filter(ui, key as usize);
                }
            }
            Event::RowActivated(w, key) if w == self.recent.id() => {
                self.act(ui, Action::Open, Some(key))
            }
            Event::RowContext(w, Some(key), at) if w == self.recent.id() => {
                self.target = Some(key);
                ui.open_menu_at(at, self.strip_menu(key), false);
            }
            Event::Changed(w) if w == self.strength.id() => {
                if let Some(v) = ui.get(self.strength).map(Slider::value) {
                    self.cfg.camera.strength = v.clamp(0.0, 100.0) as u8;
                    let token = self.next_token();
                    self.after(PERSIST, Persist(token));
                    if let Some(s) = &self.session {
                        s.set_look(self.look());
                    }
                }
            }
            _ => {}
        }
    }
}

struct Rescan;

impl StatusReport for CameraApp {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl Configured for CameraApp {
    fn standard(&self) -> Standard<'_> {
        Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: ABOUT,
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let before = self.cfg.clone();
        self.cfg = loaded.value;
        self.bind_keys(ui);
        self.fill_filters(ui);
        self.sync_controls(ui);
        let moved = before.camera.device != self.cfg.camera.device
            || before.camera.resolution != self.cfg.camera.resolution;
        if moved && matches!(self.phase, Phase::Idle) {
            self.choose_device(ui);
        }
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}

impl Drop for CameraApp {
    fn drop(&mut self) {
        self.plug.cancel();
    }
}
