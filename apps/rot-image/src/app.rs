use crate::cmd::Command;
use std::cell::RefCell;
use std::collections::HashSet;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rot_base::Lru;
use rot_codec::Frame;
use rot_core::fmt;
use rot_core::watch::{self, Batch, Guard};
use rot_desktop::Entry as AppEntry;
use rot_desktop::mime::MimeDb;
use rot_desktop::thumbs::{self, Size};
use rot_ui::StatusReport;
use rot_ui::marks::{Mark, Tool};
use rot_ui::standard::Configured;
use rot_ui::{
    ACTIVATE_DOUBLE, ACTIVATE_MARKS, ACTIVATE_NEXT, ACTIVATE_PREVIOUS, ACTIVATE_TEXT, Align, App,
    Backdrop, ButtonRole, Cell, Change, ClipData, Column, ColumnWidth, Container, DialogBody,
    DialogButton, DialogId, DialogResult, DialogSpec, Empty, Event, FILE_OK, FileActions,
    FileDialog, FileOutcome, Fit, IconGrid, Id, Image, ImageView, JobFailed, KeyPress, Label,
    Layout, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, MenuSpec, Message, MessageDialog, Separator,
    Space, StatusBar, Table, TableModel, ThumbReady, Thumbs, Tone, ToolItem, Toolbar, Ui, Waker,
    WidgetId,
};

use crate::Start;
use crate::adjust::{self, Control};
use crate::config::Config;
use crate::edit::{self, Effect, Op, Session, State};
use crate::folder::{Entry, Folder, Sort, Source, scan};
use crate::load::{self, Loaded};
use crate::markup;
use crate::strip::Strip;
use rot_core::config::{LayerTexts, Loaded as ConfigLoaded};
use rot_core::recent::Recent;
use rot_core::schema::Ty;
use rot_ui::standard::{Component, problem_line};

const MAX_INFLIGHT: usize = 3;
const SELF_IDS: &[&str] = &["org.rot.Image.desktop", "org.rot.Image"];
const CANCEL: u32 = 0;
const OK: u32 = 1;
const WIDTH: &str = "width";
const HEIGHT: &str = "height";
const UNIT: &str = "unit";
const UNIT_PX: &str = "px";
const UNIT_PERCENT: &str = "%";
const MAX_SIDE: f64 = 100_000.0;
const KEEP: &str = "keep";
const TEXT: &str = "text";
const ANGLE: &str = "angle";
const ANGLE_MAX: f64 = 45.0;
const NUDGE: f32 = 1.0;

const RATIOS: [(&str, Option<(u32, u32)>); 8] = [
    ("Free", None),
    ("1:1", Some((1, 1))),
    ("4:3", Some((4, 3))),
    ("3:2", Some((3, 2))),
    ("16:9", Some((16, 9))),
    ("3:4", Some((3, 4))),
    ("2:3", Some((2, 3))),
    ("9:16", Some((9, 16))),
];

#[derive(Clone, Debug)]
enum Then {
    Nothing,
    Goto(usize),
    Open(Vec<PathBuf>),
    Quit,
}

#[derive(Clone, Debug)]
enum Step {
    Do(Op),
    Undo,
    Redo,
}

enum Msg {
    Scanned {
        rev: u64,
        entries: Vec<Entry>,
        initial: Option<PathBuf>,
    },
    Loaded {
        path: PathBuf,
        key: u64,
        result: Result<Loaded, String>,
    },
    Changes {
        rev: u64,
        batch: Batch,
    },
    Tick(u64),
    Slide(u64),
    Edited {
        epoch: u64,
        step: Step,
        result: Result<(State, Image), String>,
    },
    Preview {
        epoch: u64,
        result: Result<Image, String>,
    },
    Saved {
        path: PathBuf,
        then: Then,
        result: Result<(), String>,
    },
    Apps(Arc<Vec<AppEntry>>),
    Opened(Vec<String>),
}

enum Tag {
    Delete(PathBuf),
    Resize,
    Straighten,
    Text,
    Print(PathBuf),
    Save(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Open,
    Folder,
    SaveAs,
}

struct Shown {
    entry: Entry,
    loaded: Arc<Loaded>,
    frame: usize,
}

#[derive(Clone)]
struct GridModel {
    folder: Rc<RefCell<Folder>>,
    thumbs: Rc<Thumbs>,
}

impl TableModel for GridModel {
    fn len(&self) -> usize {
        self.folder.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        self.folder.borrow().get(row).map_or(0, Entry::key)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.folder.borrow().row_of_key(key)
    }
    fn thumbnail(&self, row: usize) -> Option<Image> {
        let f = self.folder.borrow();
        let e = f.get(row)?;
        self.thumbs.get(e.key(), e.mtime, &e.path)
    }
    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        Cell::text(
            self.folder
                .borrow()
                .get(row)
                .map_or_else(String::new, |e| e.name.clone()),
        )
    }
}

#[derive(Clone)]
struct InfoModel {
    rows: Rc<RefCell<Vec<(String, String)>>>,
}

impl TableModel for InfoModel {
    fn len(&self) -> usize {
        self.rows.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        row as u64
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let rows = self.rows.borrow();
        let Some((k, v)) = rows.get(row) else {
            return Cell::text("");
        };
        if column == 0 {
            Cell::text(k.clone()).muted()
        } else {
            Cell::text(v.clone())
        }
    }
}

pub struct Viewer {
    cfg: Config,
    component: Component,
    recent: Recent,
    files: FileActions,
    db: Arc<MimeDb>,
    waker: Option<Waker>,
    start: Option<Start>,
    thumbs: Rc<Thumbs>,
    apps: Option<Arc<Vec<AppEntry>>>,

    menu: Id<MenuBar>,
    tools_row: Id<Container>,
    toolbar_view: rot_ui::ToolbarView,
    tools: Id<Toolbar>,
    chrome: Vec<WidgetId>,
    main: Id<Container>,
    view: Id<ImageView>,
    notice: Id<Label>,
    caption_box: Id<Container>,
    caption: Id<Label>,
    strip: Id<Strip>,
    grid: Id<IconGrid<GridModel>>,
    info: Id<Table<InfoModel>>,
    info_sep: Id<Separator>,
    adjust: adjust::Panel,
    markup: markup::Bar,
    info_rows: Rc<RefCell<Vec<(String, String)>>>,
    status: Id<StatusBar>,

    folder: Rc<RefCell<Folder>>,
    idx: Option<usize>,
    shown: Option<Shown>,
    want: Option<PathBuf>,
    cache: Lru<u64, Arc<Loaded>>,
    inflight: HashSet<u64>,
    rev: u64,
    watcher: Option<Guard>,

    anim_token: u64,
    paused: bool,
    slide_token: u64,
    slideshow: bool,
    slide_fullscreen: bool,
    fullscreen: bool,
    browser: bool,
    strip_on: bool,
    info_on: bool,

    session: Option<Session>,
    unsaved: rot_ui::DirtyGuard<Then>,
    edit_gen: u64,
    preview_gen: u64,
    edit_busy: bool,
    ratio: usize,
    cropping: bool,

    file_dialog: Option<(DialogId, FileKind)>,
}

fn random_below(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    (RandomState::new().build_hasher().finish() % n as u64) as usize
}

fn gps(rows: &[(String, String)]) -> Option<(f64, f64)> {
    let field = |name: &str| {
        rows.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let dms = |v: &str| {
        let nums: Vec<f64> = v
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        let d = *nums.first()?;
        Some(
            d + nums.get(1).copied().unwrap_or(0.0) / 60.0
                + nums.get(2).copied().unwrap_or(0.0) / 3600.0,
        )
    };
    let lat = dms(field("GPSLatitude")?)?;
    let lon = dms(field("GPSLongitude")?)?;
    let south = field("GPSLatitudeRef").is_some_and(|r| r.contains('S'));
    let west = field("GPSLongitudeRef").is_some_and(|r| r.contains('W'));
    Some((
        if south { -lat } else { lat },
        if west { -lon } else { lon },
    ))
}

fn percent(zoom: f32) -> String {
    format!("{}%", (zoom * 100.0 + 0.5) as u32)
}

fn dims(w: u32, h: u32) -> String {
    format!("{w}\u{d7}{h}")
}

fn size_in(value: Option<f64>, percent: bool, of: u32) -> Option<u32> {
    let v = value.filter(|v| *v >= 1.0)?;
    let px = if percent {
        f64::from(of) * v / 100.0
    } else {
        v
    };
    Some((rot_base::round_step(px, 1.0) as u32).max(1))
}

struct Wallpaper(Result<(), String>);

fn apply_wallpaper(path: &std::path::Path) -> Result<(), String> {
    let done = rot_sys::process::Cmd::tool("rot")
        .map_err(|e| format!("{e:#}"))?
        .args(["config", "--component", "wm", "set", "background.image"])
        .arg(path)
        .capture(&rot_sys::cancel::CancelToken::new())
        .map_err(|e| format!("{e:#}"))?;
    if done.success() {
        Ok(())
    } else {
        Err(done.describe_failure("Setting the desktop picture"))
    }
}

impl Viewer {
    pub fn build(
        ui: &mut Ui,
        loaded: ConfigLoaded<Config>,
        component: Component,
        start: Start,
    ) -> Viewer {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let folder = Rc::new(RefCell::new(Folder::new(
            Source::Files,
            Sort::parse(&cfg.image.sort),
            cfg.image.sort_desc,
        )));
        let thumbs = Rc::new(Thumbs::new(|p| {
            let f = thumbs::fetch(p, Size::Normal)?;
            Image::from_rgba(f.w, f.h, f.rgba).ok()
        }));
        let recent = Recent::load("image");
        let info_rows = Rc::new(RefCell::new(Vec::new()));
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let toolbar_view = rot_ui::ToolbarView::load("image");
        let menu = ui.add(
            root,
            menu_bar(&cfg, &recent, toolbar_view.shown()),
            Layout::default(),
        );
        let bar = ui.add(
            root,
            Container::new(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let tools = ui.add(bar, toolbar(&cfg), Layout::default());
        let markup = markup::Bar::build(ui, root);
        let sep = ui.add(root, Separator::horizontal(), Layout::default());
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
        let view = ui.add(
            stage,
            ImageView::new().backdrop(cfg.backdrop()),
            Layout::default(),
        );
        ui.update(view, |v| {
            v.set_empty(Some(
                Empty::new("No image open.").hint("Open one with File, Open."),
            ))
        });
        let notice = ui.add(
            stage,
            Label::new("").tone(Tone::Muted).wrap(true),
            Layout::anchor(Align::Center, Align::Center),
        );
        ui.set_hidden(notice, true);
        let caption_box = ui.add(
            stage,
            Container::with_background(),
            Layout::anchor(Align::End, Align::End).pad(Space::Sm),
        );
        let caption = ui.add(caption_box, Label::new(""), Layout::default());
        ui.set_hidden(caption_box, true);
        let provider_folder = folder.clone();
        let provider_thumbs = thumbs.clone();
        let strip = ui.add(
            main,
            Strip::new(Box::new(move |i| {
                let f = provider_folder.borrow();
                let e = f.get(i)?;
                provider_thumbs.get(e.key(), e.mtime, &e.path)
            })),
            Layout::default(),
        );
        let m = ui.theme().metrics;
        let grid = ui.add(
            body,
            IconGrid::new(GridModel {
                folder: folder.clone(),
                thumbs: thumbs.clone(),
            })
            .multi(false)
            .icon_size(m.icon_xl2),
            Layout::default().grow(1.0),
        );
        ui.update(grid, |g| {
            g.set_empty(Some(Empty::new("This folder has no images.")))
        });
        ui.set_hidden(grid, true);
        let info_sep = ui.add(body, Separator::vertical(), Layout::default());
        let info = ui.add(
            body,
            Table::new(
                vec![
                    Column::new("Property").chars(16.0),
                    Column::new("Value").width(ColumnWidth::Fr(1.0)),
                ],
                InfoModel {
                    rows: info_rows.clone(),
                },
            ),
            Layout::default().width(m.dialog_normal * 1.5),
        );
        let adjust = adjust::Panel::build(ui, body.id());
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.accept_drops(root, &["text/uri-list"]);
        let strip_on = cfg.image.filmstrip;
        let info_on = cfg.image.info;
        let mut v = Viewer {
            files: FileActions::new(SELF_IDS),
            db: Arc::new(MimeDb::load_system()),
            waker: None,
            start: Some(start),
            thumbs,
            apps: None,
            menu,
            tools_row: bar,
            toolbar_view,
            tools,
            chrome: vec![menu.id(), bar.id(), sep.id(), status.id()],
            main,
            view,
            notice,
            caption_box,
            caption,
            strip,
            grid,
            info,
            info_sep,
            adjust,
            markup,
            info_rows,
            status,
            folder,
            idx: None,
            shown: None,
            want: None,
            cache: Lru::new(cfg.cache_bytes()),
            inflight: HashSet::new(),
            rev: 0,
            watcher: None,
            anim_token: 0,
            paused: false,
            slide_token: 0,
            slideshow: false,
            slide_fullscreen: false,
            fullscreen: false,
            browser: false,
            strip_on,
            info_on,
            session: None,
            edit_gen: 0,
            preview_gen: 0,
            edit_busy: false,
            ratio: 0,
            cropping: false,
            unsaved: rot_ui::DirtyGuard::new(),
            file_dialog: None,
            cfg,
            component,
            recent,
        };
        v.apply_view_config(ui);
        v.bind_keys(ui);
        if let Some(p) = problem {
            v.problem(ui, p);
        }
        ui.set_focus(Some(v.view.id()));
        v.sync_layout(ui);
        v.sync_menu(ui);
        v.sync_info(ui);
        v.sync_status(ui);
        v
    }

    fn apply_view_config(&mut self, ui: &mut Ui) {
        let (fit, backdrop, smooth, wheel) = (
            self.cfg.fit(),
            self.cfg.backdrop(),
            self.cfg.image.smooth_zoom,
            self.cfg.wheel(),
        );
        ui.update(self.view, |v| {
            let a = v.set_backdrop(backdrop);
            let b = v.set_smooth(smooth);
            let c = v.set_wheel(wheel);
            let d = v.set_fit(fit);
            a | b | c | d
        });
    }

    fn spawn<F>(&mut self, ui: &mut Ui, name: &str, job: F) -> bool
    where
        F: FnOnce() -> Msg + Send + 'static,
    {
        let Some(w) = self.waker.clone() else {
            return false;
        };
        match w.spawn_job(name, job) {
            Ok(()) => true,
            Err(e) => {
                self.problem(ui, format!("Cannot start the {name} worker: {e}."));
                false
            }
        }
    }

    fn entry_at(&self, i: usize) -> Option<Entry> {
        self.folder.borrow().get(i).cloned()
    }

    fn current(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    fn target(&self, ui: &Ui) -> Option<Entry> {
        if self.browser {
            let key = ui.get(self.grid)?.cursor_key()?;
            let f = self.folder.borrow();
            return f.row_of_key(key).and_then(|r| f.get(r)).cloned();
        }
        self.current().map(|s| s.entry.clone())
    }

    fn open_paths(&mut self, ui: &mut Ui, paths: Vec<PathBuf>) {
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|p| {
                std::fs::canonicalize(&p)
                    .or_else(|_| std::path::absolute(&p))
                    .unwrap_or(p)
            })
            .collect();
        self.rev += 1;
        self.watcher = None;
        self.end_session(ui);
        self.cache.clear();
        self.thumbs.clear();
        self.inflight.clear();
        let rev = self.rev;
        let (sort, desc) = self.folder.borrow().sort_by();
        let mut initial = None;
        let source = match paths.as_slice() {
            [] => Source::Files,
            [one] if one.is_dir() => Source::Dir(one.clone()),
            [one] => {
                initial = Some(one.clone());
                match one.parent().filter(|p| !p.as_os_str().is_empty()) {
                    Some(p) => Source::Dir(p.to_path_buf()),
                    None => Source::Dir(PathBuf::from(".")),
                }
            }
            _ => {
                initial = paths.first().cloned();
                Source::Files
            }
        };
        *self.folder.borrow_mut() = Folder::new(source.clone(), sort, desc);
        self.idx = None;
        self.shown = None;
        self.want = initial.clone();
        self.refresh_views(ui);
        if paths.is_empty() {
            self.clear_view(
                ui,
                "Open a picture with Ctrl+O, or drop files onto the window.",
            );
            return;
        }
        match source {
            Source::Dir(dir) => {
                if let Some(w) = self.waker.clone() {
                    let sink = w.clone();
                    self.watcher = watch::watch_batched(
                        "rot-image-watch",
                        std::slice::from_ref(&dir),
                        move |batch| sink.send(Msg::Changes { rev, batch }),
                    )
                    .ok();
                }
                if let Some(first) = initial.as_ref()
                    && let Some(e) = Entry::probe(first)
                {
                    self.folder.borrow_mut().upsert(e.clone());
                    self.show_entry(ui, &e);
                }
                let init = initial.clone();
                self.spawn(ui, "scan", move || Msg::Scanned {
                    rev,
                    entries: scan(&dir),
                    initial: init,
                });
            }
            Source::Files => {
                let list = paths;
                let init = initial.clone();
                self.spawn(ui, "scan", move || {
                    let mut entries = Vec::new();
                    for p in list {
                        if p.is_dir() {
                            entries.extend(scan(&p));
                        } else if let Some(e) = Entry::probe(&p) {
                            entries.push(e);
                        }
                    }
                    Msg::Scanned {
                        rev,
                        entries,
                        initial: init,
                    }
                });
            }
        }
        self.sync_all(ui);
    }

    fn rescan(&mut self, ui: &mut Ui) {
        let source = self.folder.borrow().source.clone();
        if let Source::Dir(dir) = source {
            let rev = self.rev;
            self.spawn(ui, "scan", move || Msg::Scanned {
                rev,
                entries: scan(&dir),
                initial: None,
            });
        }
    }

    fn scanned(&mut self, ui: &mut Ui, entries: Vec<Entry>, initial: Option<PathBuf>) {
        let keep = self.shown.as_ref().map(|s| s.entry.path.clone());
        self.folder.borrow_mut().replace(entries);
        if let Some(p) = initial.or(keep) {
            if self.folder.borrow().position(&p).is_none()
                && let Some(e) = Entry::probe(&p)
            {
                self.folder.borrow_mut().upsert(e);
            }
            self.want = Some(p);
        }
        self.after_folder_change(ui);
    }

    fn after_folder_change(&mut self, ui: &mut Ui) {
        let len = self.folder.borrow().len();
        let cur = self
            .want
            .clone()
            .or_else(|| self.shown.as_ref().map(|s| s.entry.path.clone()));
        let pos = cur.as_ref().and_then(|p| self.folder.borrow().position(p));
        self.refresh_views(ui);
        match (pos, len) {
            (_, 0) => self.clear_view(
                ui,
                "No pictures here. Open one with Ctrl+O or drop files onto the window.",
            ),
            (Some(i), _) => {
                self.idx = Some(i);
                let shown_now = self
                    .shown
                    .as_ref()
                    .is_some_and(|s| Some(&s.entry.path) == cur.as_ref());
                if !shown_now || self.entry_changed(i) {
                    self.show(ui, i);
                } else {
                    self.sync_all(ui);
                }
            }
            (None, _) => {
                let i = self.idx.unwrap_or(0).min(len.saturating_sub(1));
                self.show(ui, i);
            }
        }
    }

    fn entry_changed(&self, i: usize) -> bool {
        match (self.folder.borrow().get(i), self.shown.as_ref()) {
            (Some(e), Some(s)) => e.mtime != s.entry.mtime || e.size != s.entry.size,
            _ => false,
        }
    }

    fn refresh_views(&mut self, ui: &mut Ui) {
        if let Some(g) = ui.get_mut(self.grid) {
            g.update(|_| ());
        }
        let (len, cur) = (self.folder.borrow().len(), self.idx.unwrap_or(0));
        ui.update(self.strip, |s| s.set(len, cur));
    }

    fn clear_view(&mut self, ui: &mut Ui, text: &str) {
        self.shown = None;
        self.idx = None;
        self.anim_token += 1;
        ui.update(self.view, |v| v.set_image(None));
        let t = text.to_string();
        ui.update(self.notice, |l| l.set_text(t));
        ui.set_hidden(self.notice, false);
        self.sync_all(ui);
    }

    fn show(&mut self, ui: &mut Ui, i: usize) {
        if self.adjust.is_open() {
            self.adjust_close(ui);
        }
        if let Some(e) = self.entry_at(i) {
            self.idx = Some(i);
            self.show_entry(ui, &e);
        }
    }

    fn show_entry(&mut self, ui: &mut Ui, e: &Entry) {
        self.end_session(ui);
        self.set_crop(ui, false);
        self.want = Some(e.path.clone());
        let cached = self.cache.get(&e.cache_key()).cloned();
        match cached {
            Some(l) => self.display(ui, e.clone(), l),
            None => {
                self.request(ui, e);
                let name = e.name.clone();
                self.say(ui, format!("Loading {name}\u{2026}"));
            }
        }
        self.prefetch(ui);
        self.sync_all(ui);
    }

    fn request(&mut self, ui: &mut Ui, e: &Entry) {
        let key = e.cache_key();
        if self.inflight.contains(&key) || self.cache.contains(&key) {
            return;
        }
        let path = e.path.clone();
        let max = self.cfg.max_pixels();
        self.inflight.insert(key);
        if !self.spawn(ui, "load", move || {
            let result = load::load(&path, max).map_err(|e| format!("{e:#}"));
            Msg::Loaded { path, key, result }
        }) {
            self.inflight.remove(&key);
        }
    }

    fn neighbours(&self) -> Vec<usize> {
        let (Some(i), n) = (self.idx, self.folder.borrow().len()) else {
            return Vec::new();
        };
        if n < 2 {
            return Vec::new();
        }
        let wrap = self.cfg.image.wrap;
        let mut out = Vec::new();
        for d in [1isize, -1] {
            let j = i as isize + d;
            if (0..n as isize).contains(&j) {
                out.push(j as usize);
            } else if wrap {
                out.push(j.rem_euclid(n as isize) as usize);
            }
        }
        out
    }

    fn prefetch(&mut self, ui: &mut Ui) {
        for j in self.neighbours() {
            if self.inflight.len() >= MAX_INFLIGHT {
                break;
            }
            if let Some(e) = self.entry_at(j) {
                self.request(ui, &e);
            }
        }
    }

    fn display(&mut self, ui: &mut Ui, entry: Entry, loaded: Arc<Loaded>) {
        let Some(first) = loaded.images.first().cloned() else {
            return;
        };
        let keep = self.cfg.image.keep_zoom;
        let fit = self.cfg.fit();
        ui.set_hidden(self.notice, true);
        self.clear_status(ui);
        ui.update(self.view, |v| {
            let a = if keep { false } else { v.set_fit(fit) };
            let b = v.set_image(Some(first));
            a | b
        });
        self.anim_token += 1;
        self.paused = false;
        let animated = loaded.animated();
        let delay = loaded.delays.first().copied();
        self.shown = Some(Shown {
            entry,
            loaded,
            frame: 0,
        });
        if animated && let Some(d) = delay {
            self.schedule_tick(d);
        }
        self.sync_info(ui);
        self.sync_status(ui);
    }

    fn schedule_tick(&mut self, delay: Duration) {
        if let Some(w) = &self.waker {
            w.send_after(delay, Msg::Tick(self.anim_token));
        }
    }

    fn tick(&mut self, ui: &mut Ui, token: u64) {
        if token != self.anim_token || self.paused {
            return;
        }
        if let Some((img, delay)) = self.advance_frame(1) {
            ui.update(self.view, |v| v.set_frame(img));
            self.schedule_tick(delay);
        }
    }

    fn advance_frame(&mut self, by: usize) -> Option<(Image, Duration)> {
        let s = self.shown.as_mut()?;
        let n = s.loaded.images.len();
        if n < 2 {
            return None;
        }
        s.frame = (s.frame + by) % n;
        let img = s.loaded.images.get(s.frame)?.clone();
        let delay = s.loaded.delays.get(s.frame).copied()?;
        Some((img, delay))
    }

    fn anim_toggle(&mut self, ui: &mut Ui) {
        let animated = self.shown.as_ref().is_some_and(|s| s.loaded.animated());
        if !animated || self.session.is_some() {
            return;
        }
        self.paused = !self.paused;
        if !self.paused {
            self.anim_token += 1;
            self.tick(ui, self.anim_token);
        }
        let msg = if self.paused {
            "Animation paused."
        } else {
            "Animation playing."
        };
        self.say(ui, msg);
    }

    fn anim_step(&mut self, ui: &mut Ui) {
        let animated = self.shown.as_ref().is_some_and(|s| s.loaded.animated());
        if !animated || self.session.is_some() {
            return;
        }
        self.paused = true;
        if let Some((img, _)) = self.advance_frame(1) {
            ui.update(self.view, |v| v.set_frame(img));
            let (f, n) = self
                .shown
                .as_ref()
                .map_or((0, 0), |s| (s.frame + 1, s.loaded.images.len()));
            self.say(ui, format!("Frame {f} of {n}."));
        }
    }

    fn loaded(&mut self, ui: &mut Ui, path: PathBuf, key: u64, result: Result<Loaded, String>) {
        self.inflight.remove(&key);
        let wanted = self.want.as_ref() == Some(&path);
        match result {
            Ok(l) => {
                let l = Arc::new(l);
                let cost = l.cost();
                self.cache.insert(key, l.clone(), cost);
                let entry = self.folder.borrow().entry_for(&path);
                if wanted && let Some(e) = entry.filter(|e| e.cache_key() == key) {
                    self.display(ui, e, l);
                    self.sync_all(ui);
                }
            }
            Err(why) => {
                if wanted {
                    let name = path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    self.shown = None;
                    self.anim_token += 1;
                    ui.update(self.view, |v| v.set_image(None));
                    let text = format!("Cannot show {name}: {why}");
                    ui.update(self.notice, |l| l.set_text(text.clone()));
                    ui.set_hidden(self.notice, false);
                    self.problem(ui, text);
                    self.sync_info(ui);
                    self.sync_chrome_text(ui);
                }
            }
        }
        self.prefetch(ui);
    }

    fn step(&mut self, ui: &mut Ui, by: isize) {
        let n = self.folder.borrow().len();
        let Some(i) = self.idx else { return };
        if n == 0 {
            return;
        }
        let j = i as isize + by;
        let target = if (0..n as isize).contains(&j) {
            j as usize
        } else if self.cfg.image.wrap {
            j.rem_euclid(n as isize) as usize
        } else {
            let msg = if by > 0 {
                "This is the last picture."
            } else {
                "This is the first picture."
            };
            self.say(ui, msg);
            return;
        };
        if target != i {
            self.goto(ui, target);
        }
    }

    fn goto(&mut self, ui: &mut Ui, i: usize) {
        if self.guard(ui, Then::Goto(i)) {
            self.show(ui, i);
            self.restart_slide();
        }
    }

    fn run_then(&mut self, ui: &mut Ui, then: Then) {
        match then {
            Then::Nothing => {}
            Then::Goto(i) => {
                self.end_session(ui);
                let i = i.min(self.folder.borrow().len().saturating_sub(1));
                self.show(ui, i);
            }
            Then::Open(paths) => self.open_paths(ui, paths),
            Then::Quit => ui.quit(),
        }
    }

    fn dirty(&self) -> bool {
        self.session.as_ref().is_some_and(Session::dirty)
    }

    fn guard(&mut self, ui: &mut Ui, then: Then) -> bool {
        if !self.dirty() {
            return true;
        }
        let name = self
            .session
            .as_ref()
            .and_then(|s| s.path.file_name())
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let edits = self
            .session
            .as_ref()
            .map(Session::summary)
            .unwrap_or_default();
        self.unsaved.ask(ui, &[format!("{name} ({edits})")], then);
        false
    }

    fn sync_all(&mut self, ui: &mut Ui) {
        self.refresh_views(ui);
        self.sync_layout(ui);
        self.sync_menu(ui);
        self.sync_status(ui);
        self.sync_chrome_text(ui);
        self.select_in_grid(ui);
    }

    fn select_in_grid(&mut self, ui: &mut Ui) {
        let key = self
            .idx
            .and_then(|i| self.folder.borrow().get(i).map(Entry::key));
        if let Some(k) = key
            && !self.browser
        {
            ui.update(self.grid, |g| g.select_keys(&[k]));
        }
    }

    fn sync_layout(&mut self, ui: &mut Ui) {
        let (fs, br) = (self.fullscreen, self.browser);
        for id in &self.chrome {
            ui.set_hidden(*id, fs);
        }
        if !fs {
            self.toolbar_view.apply(ui, self.tools_row);
        }
        ui.set_hidden(self.main, br);
        ui.set_hidden(self.grid, !br);
        let many = self.folder.borrow().len() > 1;
        ui.set_hidden(self.strip, !(self.strip_on && !fs && !br && many));
        let info = self.info_on && !fs;
        ui.set_hidden(self.info, !info);
        ui.set_hidden(self.info_sep, !info);
        ui.set_hidden(self.caption_box, !fs);
    }

    fn check(&self, ui: &mut Ui, cmd: &str, on: bool) {
        ui.update(self.menu, |m| m.set_checked(cmd, on));
        ui.update(self.tools, |t| t.set_checked(cmd, on));
    }

    fn enable(&self, ui: &mut Ui, cmd: &str, on: bool) {
        ui.update(self.menu, |m| m.set_enabled(cmd, on));
        ui.update(self.tools, |t| t.set_enabled(cmd, on));
    }

    fn sync_menu(&mut self, ui: &mut Ui) {
        let fit = ui.get(self.view).map(ImageView::fit);
        for (cmd, f) in [
            ("zoom_fit", Fit::Window),
            ("zoom_width", Fit::Width),
            ("zoom_height", Fit::Height),
            ("zoom_fill", Fit::Fill),
            ("zoom_actual", Fit::Actual),
        ] {
            self.check(ui, cmd, fit == Some(f));
        }
        self.check(ui, "fullscreen", self.fullscreen);
        self.check(ui, "slideshow", self.slideshow);
        self.check(ui, "browse", self.browser);
        self.check(ui, "filmstrip", self.strip_on);
        self.check(ui, "info", self.info_on);
        self.check(ui, "crop", self.cropping);
        let annotating = self.annotating(ui);
        self.check(ui, "annotate", annotating);
        self.check(ui, "smooth", self.cfg.image.smooth_zoom);
        let (sort, desc) = self.folder.borrow().sort_by();
        for (cmd, s) in [
            ("sort.name", Sort::Name),
            ("sort.modified", Sort::Modified),
            ("sort.size", Sort::Size),
        ] {
            self.check(ui, cmd, sort == s);
        }
        self.check(ui, "sort.desc", desc);
        for (cmd, b) in [
            ("bg.theme", Backdrop::Plain),
            ("bg.sunken", Backdrop::Sunken),
            ("bg.checker", Backdrop::Checker),
        ] {
            self.check(ui, cmd, self.cfg.backdrop() == b);
        }
        for (i, _) in RATIOS.iter().enumerate() {
            self.check(ui, &format!("ratio.{i}"), self.ratio == i);
        }
        let have = self.shown.is_some();
        let animated = self.shown.as_ref().is_some_and(|s| s.loaded.animated());
        let editable = have && !animated;
        for cmd in [
            "rotate_left",
            "rotate_right",
            "rotate_180",
            "flip_h",
            "flip_v",
            "crop",
            "annotate",
            "straighten",
            "resize",
            "adjust",
            "grayscale",
            "sepia",
            "invert",
        ] {
            self.enable(ui, cmd, editable);
        }
        self.enable(
            ui,
            "undo",
            self.session.as_ref().is_some_and(|s| s.history.can_undo()),
        );
        self.enable(
            ui,
            "redo",
            self.session.as_ref().is_some_and(|s| s.history.can_redo()),
        );
        self.enable(ui, "save", self.dirty());
        self.enable(ui, "save_as", editable);
        self.enable(ui, "anim_toggle", animated);
        self.enable(ui, "anim_step", animated);
        let located = self
            .shown
            .as_ref()
            .is_some_and(|s| gps(&s.loaded.exif).is_some());
        self.enable(ui, "open_map", located);
        for cmd in ["copy", "delete"] {
            self.enable(ui, cmd, have || self.browser);
        }
        let target = self.target(ui).map(|e| e.path);
        let apps = self.apps.clone();
        self.files.set_target(
            ui,
            self.menu,
            &self.db,
            apps.as_deref().map(Vec::as_slice),
            target.as_deref(),
        );
    }

    fn sync_info(&mut self, ui: &mut Ui) {
        let mut rows: Vec<(String, String)> = Vec::new();
        if let Some(s) = &self.shown {
            let e = &s.entry;
            let mime = self.db.type_of_path(&e.path, false);
            rows.push(("Name".into(), e.name.clone()));
            rows.push((
                "Folder".into(),
                e.path
                    .parent()
                    .map_or_else(String::new, |p| p.display().to_string()),
            ));
            rows.push(("Type".into(), self.db.describe(&mime).to_string()));
            rows.push(("File size".into(), fmt::bytes(e.size)));
            let (w, h) = self
                .session
                .as_ref()
                .map_or((s.loaded.width, s.loaded.height), |x| {
                    (x.current.w, x.current.h)
                });
            let mut d = dims(w, h);
            if s.loaded.reduced() && self.session.is_none() {
                d.push_str(&format!(
                    " (shown reduced from {})",
                    dims(s.loaded.original.0, s.loaded.original.1)
                ));
            }
            rows.push(("Dimensions".into(), d));
            if s.loaded.animated() {
                rows.push(("Frames".into(), s.loaded.images.len().to_string()));
            }
            rows.push(("Modified".into(), fmt::datetime(e.mtime)));
            rows.extend(s.loaded.exif.iter().cloned());
            if let Some((lat, lon)) = gps(&s.loaded.exif) {
                rows.push(("Location".into(), format!("{lat:.5}, {lon:.5}")));
            }
        }
        *self.info_rows.borrow_mut() = rows;
        if let Some(t) = ui.get_mut(self.info) {
            t.update(|_| ());
        }
    }

    fn sync_status(&mut self, ui: &mut Ui) {
        let n = self.folder.borrow().len();
        let index = match self.idx {
            Some(i) if n > 0 => format!("{} / {n}", i + 1),
            _ => String::new(),
        };
        let size = match (&self.shown, &self.session) {
            (_, Some(s)) => dims(s.current.w, s.current.h),
            (Some(s), None) => format!(
                "{} \u{b7} {}",
                dims(s.loaded.width, s.loaded.height),
                fmt::bytes(s.entry.size)
            ),
            _ => String::new(),
        };
        let zoom = if self.shown.is_some() {
            ui.get(self.view)
                .map(|v| percent(v.zoom()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        ui.update(self.status, |s| {
            let a = s.set_field("index", index.clone());
            let b = s.set_field("size", size.clone());
            let c = s.set_field("zoom", zoom.clone());
            a | b | c
        });
        let cap = format!(
            "{}  {}  {}",
            self.shown.as_ref().map_or("", |s| s.entry.name.as_str()),
            index,
            zoom
        );
        ui.update(self.caption, |l| l.set_text(cap));
    }

    fn sync_chrome_text(&mut self, ui: &mut Ui) {
        let title = match &self.shown {
            Some(s) => format!(
                "{}{} \u{2013} Image",
                if self.dirty() { "*" } else { "" },
                s.entry.name
            ),
            None => "Image".to_string(),
        };
        ui.set_title(title);
    }

    fn set_fit(&mut self, ui: &mut Ui, fit: Fit) {
        ui.update(self.view, |v| v.set_fit(fit));
        self.sync_status(ui);
        self.sync_menu(ui);
    }

    fn zoom_step(&mut self, ui: &mut Ui, dir: i32) {
        ui.update(self.view, |v| {
            v.zoom_step(dir, None);
            true
        });
        self.sync_status(ui);
        self.sync_menu(ui);
    }

    fn set_fullscreen(&mut self, ui: &mut Ui, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        ui.set_fullscreen(on);
        self.sync_layout(ui);
        self.sync_menu(ui);
    }

    fn set_browser(&mut self, ui: &mut Ui, on: bool) {
        if self.browser == on || (on && self.folder.borrow().is_empty()) {
            return;
        }
        if on {
            self.set_crop(ui, false);
            self.slide_stop(ui);
        }
        self.browser = on;
        self.sync_layout(ui);
        let key = self
            .idx
            .and_then(|i| self.folder.borrow().get(i).map(Entry::key));
        if on {
            if let Some(k) = key {
                ui.update(self.grid, |g| g.select_keys(&[k]));
            }
            ui.set_focus(Some(self.grid.id()));
        } else {
            ui.set_focus(Some(self.view.id()));
        }
        self.sync_menu(ui);
        self.sync_chrome_text(ui);
    }

    fn slide_start(&mut self, ui: &mut Ui) {
        if self.shown.is_none() || self.folder.borrow().len() < 2 {
            self.say(ui, "A slideshow needs at least two pictures.");
            return;
        }
        self.set_browser(ui, false);
        self.slideshow = true;
        ui.inhibit_idle(true);
        if !self.fullscreen {
            self.slide_fullscreen = true;
            self.set_fullscreen(ui, true);
        }
        self.restart_slide();
        self.sync_menu(ui);
    }

    fn slide_stop(&mut self, ui: &mut Ui) {
        if !self.slideshow {
            return;
        }
        self.slideshow = false;
        self.slide_token += 1;
        ui.inhibit_idle(false);
        if self.slide_fullscreen {
            self.slide_fullscreen = false;
            self.set_fullscreen(ui, false);
        }
        self.sync_menu(ui);
    }

    fn restart_slide(&mut self) {
        if !self.slideshow {
            return;
        }
        self.slide_token += 1;
        if let Some(w) = &self.waker {
            w.send_after(
                Duration::from_secs(u64::from(self.cfg.image.slideshow_secs)),
                Msg::Slide(self.slide_token),
            );
        }
    }

    fn slide_tick(&mut self, ui: &mut Ui, token: u64) {
        if !self.slideshow || token != self.slide_token {
            return;
        }
        let n = self.folder.borrow().len();
        let at_end = self.idx.is_some_and(|i| i + 1 >= n);
        if at_end && !self.cfg.image.wrap {
            self.slide_stop(ui);
            return;
        }
        self.step(ui, 1);
        self.restart_slide();
    }

    fn set_crop(&mut self, ui: &mut Ui, on: bool) {
        if self.cropping == on {
            return;
        }
        self.cropping = on;
        let ratio = RATIOS.get(self.ratio).and_then(|r| r.1);
        ui.update(self.view, |v| v.set_crop(on, ratio));
        if on {
            self.say(
                ui,
                "Drag to select. Enter applies the crop, Escape cancels.",
            );
        }
        self.sync_menu(ui);
    }

    fn apply_crop(&mut self, ui: &mut Ui) {
        let rect = ui.get(self.view).and_then(ImageView::crop);
        let Some(r) = rect else {
            self.say(ui, "Select an area to crop first.");
            return;
        };
        let op = Op::Crop {
            x: r.x.max(0) as u32,
            y: r.y.max(0) as u32,
            w: r.w.max(0) as u32,
            h: r.h.max(0) as u32,
        };
        self.set_crop(ui, false);
        self.edit(ui, Step::Do(op));
    }

    fn can_edit(&mut self, ui: &mut Ui) -> bool {
        match &self.shown {
            None => {
                self.say(ui, "There is no picture to edit.");
                false
            }
            Some(s) if s.loaded.animated() => {
                self.problem(ui, "Animated pictures cannot be edited.");
                false
            }
            Some(_) => true,
        }
    }

    fn edit(&mut self, ui: &mut Ui, step: Step) {
        if self.edit_busy {
            self.say(ui, "Still working on the previous edit.");
            return;
        }
        if matches!(step, Step::Do(_)) {
            if !self.can_edit(ui) {
                return;
            }
            if self.session.is_none() {
                let (Some(s), Some(img)) = (
                    &self.shown,
                    ui.get(self.view).and_then(|v| v.image().cloned()),
                ) else {
                    return;
                };
                let Some(frame) = Frame::new(img.width(), img.height(), img.to_straight_rgba())
                else {
                    return;
                };
                self.session = Some(Session::new(s.entry.path.clone(), frame));
            }
        }
        let Some(session) = &self.session else {
            self.say(ui, "There is nothing to undo or redo.");
            return;
        };
        let ops = session.history.done().to_vec();
        let redo = session.history.next_redo().cloned();
        if matches!(step, Step::Undo) && ops.is_empty()
            || matches!(step, Step::Redo) && redo.is_none()
        {
            self.say(ui, "There is nothing to undo or redo.");
            return;
        }
        let overlay_only = match &step {
            Step::Do(op) => matches!(op, Op::Annotate(_)),
            Step::Undo => matches!(ops.last(), Some(Op::Annotate(_))),
            Step::Redo => matches!(redo, Some(Op::Annotate(_))),
        };
        if overlay_only {
            self.edit_overlay(ui, step);
            return;
        }
        let (state, orig) = (session.state(), session.original.clone());
        self.edit_gen += 1;
        let epoch = self.edit_gen;
        self.edit_busy = true;
        let job_step = step.clone();
        let work = move || -> Result<(State, Image), String> {
            let next = match job_step {
                Step::Do(op) => state.step(&op),
                Step::Undo => {
                    edit::replay(&orig, ops.get(..ops.len().saturating_sub(1)).unwrap_or(&[]))
                }
                Step::Redo => match redo {
                    Some(op) => state.step(&op),
                    None => Err(anyhow::anyhow!("nothing to redo")),
                },
            }
            .map_err(|e| format!("{e:#}"))?;
            let f = &next.frame;
            let img = Image::from_rgba(f.w, f.h, f.rgba.clone()).map_err(|e| format!("{e:#}"))?;
            Ok((next, img))
        };
        if !self.spawn(ui, "edit", move || Msg::Edited {
            epoch,
            step,
            result: work(),
        }) {
            self.edit_busy = false;
        }
    }

    fn edit_overlay(&mut self, ui: &mut Ui, step: Step) {
        let Some(s) = &mut self.session else { return };
        let label = match step {
            Step::Do(op) => {
                if let Op::Annotate(set) = &op {
                    s.overlay = set.clone();
                }
                s.history.record(op);
                "Annotated"
            }
            Step::Undo => {
                s.history.undo();
                s.overlay = edit::overlay_after(s.history.done());
                "Undid the last edit"
            }
            Step::Redo => {
                s.history.redo();
                s.overlay = edit::overlay_after(s.history.done());
                "Redid the edit"
            }
        };
        let (marks, style) = (s.overlay.clone(), self.markup.style(ui));
        let frame = self.frame_size(ui);
        ui.update(self.view, |v| v.set_marks(marks, style, frame));
        self.say(ui, format!("{label}. Ctrl+S saves."));
        self.sync_menu(ui);
        self.sync_chrome_text(ui);
    }

    fn edited(
        &mut self,
        ui: &mut Ui,
        epoch: u64,
        step: Step,
        result: Result<(State, Image), String>,
    ) {
        if epoch != self.edit_gen {
            return;
        }
        self.edit_busy = false;
        let (state, img) = match result {
            Ok(r) => r,
            Err(why) => {
                self.problem(ui, format!("Edit failed: {why}"));
                return;
            }
        };
        let Some(s) = &mut self.session else { return };
        let label = match step {
            Step::Do(op) => {
                let label = op.label().to_string();
                s.history.record(op);
                label
            }
            Step::Undo => {
                s.history.undo();
                "Undid the last edit".to_string()
            }
            Step::Redo => {
                s.history.redo();
                "Redid the edit".to_string()
            }
        };
        s.current = state.frame.clone();
        s.overlay = state.overlay;
        let (marks, style) = (s.overlay.clone(), self.markup.style(ui));
        let anchor_fit = self.cfg.fit();
        let frame = (state.frame.w, state.frame.h);
        ui.update(self.view, |v| {
            let a = v.set_fit(anchor_fit);
            let b = v.set_image(Some(img));
            v.set_marks(marks, style, frame);
            a | b
        });
        self.say(ui, format!("{label}. Ctrl+S saves."));
        self.sync_info(ui);
        self.sync_status(ui);
        self.sync_menu(ui);
        self.sync_chrome_text(ui);
    }

    fn end_session(&mut self, ui: &mut Ui) {
        self.session = None;
        self.annotate_off(ui);
        let style = self.markup.style(ui);
        ui.update(self.view, |v| {
            v.set_marks(Arc::from(Vec::new()), style, (0, 0))
        });
    }

    fn frame_size(&self, ui: &Ui) -> (u32, u32) {
        match (&self.session, &self.shown) {
            (Some(s), _) => (s.current.w, s.current.h),
            _ => ui
                .get(self.view)
                .and_then(|v| v.image().map(|i| (i.width(), i.height())))
                .unwrap_or_default(),
        }
    }

    fn annotating(&self, ui: &Ui) -> bool {
        ui.get(self.view).is_some_and(ImageView::annotating)
    }

    fn annotate_on(&mut self, ui: &mut Ui) {
        if !self.can_edit(ui) {
            return;
        }
        if self.cropping {
            self.set_crop(ui, false);
        }
        if self.adjust.is_open() {
            self.adjust_close(ui);
        }
        let (w, h) = self.frame_size(ui);
        self.markup.open(ui, markup::default_size(w, h));
        let style = self.markup.style(ui);
        let frame = self.frame_size(ui);
        ui.update(self.view, |v| v.set_annotating(true, style, frame));
        self.markup.pick_tool(ui, Tool::Select);
        self.say(ui, "Pick a tool and drag on the picture. Escape finishes.");
        self.sync_menu(ui);
    }

    fn annotate_off(&mut self, ui: &mut Ui) {
        self.markup.close(ui);
        let style = self.markup.style(ui);
        ui.update(self.view, |v| v.set_annotating(false, style, (0, 0)));
        self.sync_menu(ui);
    }

    fn annotate_toggle(&mut self, ui: &mut Ui) {
        if self.annotating(ui) {
            self.annotate_off(ui);
        } else {
            self.annotate_on(ui);
        }
    }

    fn pick_tool(&mut self, ui: &mut Ui, tool: Tool) {
        if !self.annotating(ui) {
            self.annotate_on(ui);
            if !self.annotating(ui) {
                return;
            }
        }
        ui.update(self.view, |v| v.set_tool(tool));
        self.markup.pick_tool(ui, tool);
        if tool != Tool::Select {
            let style = self.markup.style(ui);
            ui.get_mut(self.view).and_then(|v| v.restyle(style));
        }
    }

    fn marks_edited(&mut self, ui: &mut Ui, marks: Option<Arc<[Mark]>>) {
        let Some(m) = marks else { return };
        if !self.edit_busy {
            self.edit(ui, Step::Do(Op::Annotate(m)));
            return;
        }
        let kept = self
            .session
            .as_ref()
            .map_or_else(|| Arc::from(Vec::new()), |s| s.overlay.clone());
        let (style, frame) = (self.markup.style(ui), self.frame_size(ui));
        ui.update(self.view, |v| v.set_marks(kept, style, frame));
        self.say(ui, "Still working on the previous edit.");
    }

    fn marks_committed(&mut self, ui: &mut Ui) {
        let marks = ui.get(self.view).map(ImageView::marks);
        self.marks_edited(ui, marks);
    }

    fn marks_restyled(&mut self, ui: &mut Ui) {
        let style = self.markup.style(ui);
        let marks = ui.get_mut(self.view).and_then(|v| v.restyle(style));
        self.marks_edited(ui, marks);
    }

    fn marks_synced(&mut self, ui: &mut Ui) {
        let Some((selected, base)) = ui.get(self.view).map(|v| (v.selected_mark(), v.style()))
        else {
            return;
        };
        if let (Some(m), Some(base)) = (selected, base) {
            self.markup.show_style(ui, &base.of(&m));
            self.markup.show_mark(ui, &m);
        }
    }

    fn mark_text_dialog(&mut self, ui: &mut Ui) {
        let Some((text, _)) = ui.get(self.view).and_then(ImageView::text_target) else {
            return;
        };
        let spec = DialogSpec::new(
            "Text",
            DialogBody::Text("Type the text for the picture.".into()),
        )
        .text_field(TEXT, "Text", text)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Done", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Text);
    }

    fn marks_text(&mut self, ui: &mut Ui, result: &DialogResult) {
        if !result.is(OK) {
            ui.update(self.view, |v| v.cancel_text());
            return;
        }
        let text = result.text(TEXT).unwrap_or_default().to_string();
        let marks = ui.get_mut(self.view).and_then(|v| v.set_text(&text));
        self.marks_edited(ui, marks);
    }

    fn mark_selected(&self, ui: &Ui) -> bool {
        ui.get(self.view)
            .and_then(ImageView::selected_mark)
            .is_some()
    }

    fn nudge(&mut self, ui: &mut Ui, dx: f32, dy: f32) {
        if self.annotating(ui) && self.mark_selected(ui) {
            let marks = ui.get_mut(self.view).and_then(|v| v.nudge(dx, dy));
            self.marks_edited(ui, marks);
        }
    }

    fn delete_mark(&mut self, ui: &mut Ui) {
        if self.mark_selected(ui) {
            let marks = ui.get_mut(self.view).and_then(ImageView::delete_selected);
            self.marks_edited(ui, marks);
        }
    }

    fn resize_dialog(&mut self, ui: &mut Ui) {
        if !self.can_edit(ui) {
            return;
        }
        let (w, h) = self.session.as_ref().map_or_else(
            || {
                self.shown
                    .as_ref()
                    .map_or((0, 0), |s| (s.loaded.width, s.loaded.height))
            },
            |s| (s.current.w, s.current.h),
        );
        let spec = DialogSpec::new(
            "Resize picture",
            DialogBody::Text(format!(
                "Current size {}. Choose pixels or a percentage of the current size.",
                dims(w, h)
            )),
        )
        .number_field(WIDTH, "Width", 1.0..=MAX_SIDE, f64::from(w))
        .number_field(HEIGHT, "Height", 1.0..=MAX_SIDE, f64::from(h))
        .pick_field(
            UNIT,
            "Unit",
            Ty::Choice(vec![
                (UNIT_PX.into(), "Pixels".into()),
                (UNIT_PERCENT.into(), "Percent".into()),
            ]),
            UNIT_PX,
        )
        .check_field(KEEP, "Keep the aspect ratio", true)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Resize", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Resize);
    }

    fn print_dialog(&mut self, ui: &mut Ui) {
        if self.dirty() {
            self.problem(ui, "Save the picture before printing it.");
            return;
        }
        if !rot_desktop::printers::can_submit() {
            self.problem(
                ui,
                "No print system found: install CUPS so that lp is available.",
            );
            return;
        }
        if let Some(e) = self.target(ui) {
            ui.open_dialog_tagged(rot_ui::print_dialog(false), Tag::Print(e.path));
        }
    }

    fn set_wallpaper(&mut self, ui: &mut Ui) {
        let Some(e) = self.target(ui) else {
            self.say(ui, "There is no picture to use.");
            return;
        };
        if let Some(w) = self.waker.clone() {
            let path = e.path;
            if let Err(err) = w.spawn_job("wallpaper", move || Wallpaper(apply_wallpaper(&path))) {
                self.problem(ui, format!("Cannot start the worker: {err}."));
            }
        }
    }

    fn straighten_dialog(&mut self, ui: &mut Ui) {
        if !self.can_edit(ui) {
            return;
        }
        let spec = DialogSpec::new(
            "Straighten picture",
            DialogBody::Text(
                "Rotate by a small angle. Positive turns clockwise; the result is cropped to remove the corners."
                    .into(),
            ),
        )
        .number_field(ANGLE, "Angle (degrees)", -ANGLE_MAX..=ANGLE_MAX, 0.0)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Straighten", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Straighten);
    }

    fn straightened(&mut self, ui: &mut Ui, r: &DialogResult) {
        let centi = rot_base::round_step(r.number(ANGLE).unwrap_or(0.0) * 100.0, 1.0) as i32;
        if centi == 0 {
            self.say(ui, "The angle did not change.");
        } else {
            self.edit(ui, Step::Do(Op::Straighten(centi)));
        }
    }

    fn adjust_open(&mut self, ui: &mut Ui) {
        if self.adjust.is_open() {
            self.adjust_close(ui);
        } else if self.can_edit(ui) {
            if self.annotating(ui) {
                self.annotate_off(ui);
            }
            self.adjust.open(ui, self.view);
        }
    }

    fn adjust_preview(&mut self, ui: &mut Ui) {
        self.preview_gen += 1;
        let epoch = self.preview_gen;
        let Some(job) = self.adjust.request(ui, self.view) else {
            return;
        };
        self.spawn(ui, "preview", move || Msg::Preview {
            epoch,
            result: edit::apply((*job.small).clone(), &Op::Adjust(job.adjust))
                .map_err(|e| format!("{e:#}"))
                .and_then(|f| Image::from_rgba(f.w, f.h, f.rgba).map_err(|e| format!("{e:#}"))),
        });
    }

    fn adjust_close(&mut self, ui: &mut Ui) {
        self.preview_gen += 1;
        self.adjust.close(ui, self.view);
    }

    fn adjust_event(&mut self, ui: &mut Ui, control: Control) {
        match control {
            Control::Slider => self.adjust_preview(ui),
            Control::Reset => {
                self.adjust.reset(ui);
                self.adjust_preview(ui);
            }
            Control::Cancel => self.adjust_close(ui),
            Control::Apply => {
                let values = self.adjust.values(ui);
                self.adjust_close(ui);
                if values.is_neutral() {
                    self.say(ui, "The colours did not change.");
                } else {
                    self.edit(ui, Step::Do(Op::Adjust(values)));
                }
            }
        }
    }

    fn resized(&mut self, ui: &mut Ui, r: &DialogResult) {
        let (cw, ch) = self.session.as_ref().map_or_else(
            || {
                self.shown
                    .as_ref()
                    .map_or((0, 0), |s| (s.loaded.width, s.loaded.height))
            },
            |s| (s.current.w, s.current.h),
        );
        let percent = r.text(UNIT) == Some(UNIT_PERCENT);
        let keep = r.bool(KEEP).unwrap_or(true);
        let nw = size_in(r.number(WIDTH), percent, cw);
        let nh = size_in(r.number(HEIGHT), percent, ch);
        let size = match (nw, nh) {
            (Some(w), Some(h)) if keep && cw > 0 && ch > 0 => {
                if w != cw || percent {
                    let h = (u64::from(w) * u64::from(ch) / u64::from(cw)).max(1) as u32;
                    Some((w, h))
                } else {
                    let w = (u64::from(h) * u64::from(cw) / u64::from(ch)).max(1) as u32;
                    Some((w, h))
                }
            }
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        };
        match size {
            Some((w, h)) if (w, h) != (cw, ch) => self.edit(ui, Step::Do(Op::Resize { w, h })),
            Some(_) => self.say(ui, "The size did not change."),
            None => self.problem(ui, "Enter sizes above zero."),
        }
    }

    fn save(&mut self, ui: &mut Ui) {
        let Some(s) = &self.session else {
            self.say(ui, "There are no changes to save.");
            return;
        };
        if !s.dirty() {
            self.say(ui, "There are no changes to save.");
            return;
        }
        if let Err(e) = edit::target_format(&s.path) {
            self.problem(ui, format!("{e:#}"));
            return;
        }
        let name = s
            .path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let summary = s.summary();
        let path = s.path.clone();
        let lossless = edit::lossless(&path, &path, s.history.done());
        let mut m =
            MessageDialog::confirm("Save changes", format!("Overwrite {name}?"), "Overwrite")
                .destructive()
                .change(format!("Edits: {summary}"));
        m = if lossless {
            m.change(
                "The JPEG is transformed without re-encoding; EXIF and other metadata are kept.",
            )
        } else {
            m.change("The picture is encoded again; EXIF and other metadata are not kept.")
        };
        if !lossless && matches!(edit::target_format(&path), Ok(rot_codec::Format::Jpeg)) {
            m = m.change(format!("JPEG quality {}", self.cfg.image.jpeg_quality));
        }
        ui.open_dialog_tagged(m.spec(), Tag::Save(path));
    }

    fn write(&mut self, ui: &mut Ui, path: PathBuf, then: Then) {
        let Some(s) = &self.session else { return };
        let state = s.state();
        let source = s.path.clone();
        let ops = s.history.done().to_vec();
        let quality = self.cfg.image.jpeg_quality;
        let target = path.clone();
        self.say(ui, format!("Saving {}\u{2026}", path.display()));
        self.spawn(ui, "save", move || Msg::Saved {
            path: target.clone(),
            then,
            result: edit::save(&source, &target, &ops, &state.flattened(), quality)
                .map_err(|e| format!("{e:#}")),
        });
    }

    fn saved(&mut self, ui: &mut Ui, path: PathBuf, then: Then, result: Result<(), String>) {
        match result {
            Err(why) => self.problem(ui, format!("Not saved: {why}")),
            Ok(()) => {
                self.end_session(ui);
                self.cache.clear();
                if let Some(e) = Entry::probe(&path) {
                    self.folder.borrow_mut().upsert(e);
                }
                self.want = Some(path.clone());
                let pos = self.folder.borrow().position(&path);
                self.refresh_views(ui);
                if let Some(i) = pos {
                    self.show(ui, i);
                }
                self.say(ui, format!("Saved {}.", path.display()));
                self.run_then(ui, then);
            }
        }
    }

    fn save_as(&mut self, ui: &mut Ui) {
        if !self.can_edit(ui) {
            return;
        }
        let Some(s) = &self.shown else { return };
        let stem = s
            .entry
            .path
            .file_stem()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let ext = s
            .entry
            .path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| rot_codec::Format::from_extension(e).is_some())
            .unwrap_or("png");
        let dir = s
            .entry
            .path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let mut dlg = FileDialog::save(format!("{stem}.{ext}")).start(dir);
        let patterns: Vec<String> = [
            "png", "jpg", "webp", "tiff", "bmp", "gif", "qoi", "tga", "ppm",
        ]
        .iter()
        .map(|e| format!("*.{e}"))
        .collect();
        let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
        dlg = dlg.filter("Pictures", &refs);
        let id = ui.open_file_dialog(dlg);
        self.file_dialog = Some((id, FileKind::SaveAs));
    }

    fn open_dialog(&mut self, ui: &mut Ui, kind: FileKind) {
        let dir = self
            .shown
            .as_ref()
            .and_then(|s| s.entry.path.parent().map(Path::to_path_buf))
            .or_else(|| match &self.folder.borrow().source {
                Source::Dir(d) => Some(d.clone()),
                Source::Files => None,
            });
        let mut dlg = match kind {
            FileKind::Folder => FileDialog::folder(),
            _ => FileDialog::open().multiple(true),
        };
        if let Some(d) = dir {
            dlg = dlg.start(d);
        }
        if kind == FileKind::Open {
            let patterns: Vec<String> = rot_codec::extensions().map(|e| format!("*.{e}")).collect();
            let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
            dlg = dlg.filter("Pictures", &refs).filter("All files", &[]);
        }
        let id = ui.open_file_dialog(dlg);
        self.file_dialog = Some((id, kind));
    }

    fn file_chosen(&mut self, ui: &mut Ui, kind: FileKind, result: &DialogResult) {
        if !result.is(FILE_OK) {
            return;
        }
        let paths = result.paths();
        match kind {
            FileKind::Open | FileKind::Folder => {
                if !paths.is_empty() && self.guard(ui, Then::Open(paths.clone())) {
                    self.remember(ui, &paths);
                    self.open_paths(ui, paths);
                }
            }
            FileKind::SaveAs => {
                let Some(mut p) = paths.into_iter().next() else {
                    return;
                };
                if p.extension().is_none() {
                    p.set_extension("png");
                }
                if let Err(e) = edit::target_format(&p) {
                    self.problem(ui, format!("{e:#}"));
                    return;
                }
                if self.session.is_none() {
                    self.session_from_view(ui);
                }
                self.write(ui, p, Then::Nothing);
            }
        }
    }

    fn remember(&mut self, ui: &mut Ui, paths: &[PathBuf]) {
        for p in paths {
            self.recent.push(p.to_string_lossy().into_owned());
        }
        self.recent.save("image");
        let recent = &self.recent;
        ui.update(self.menu, |m| rot_ui::set_recent(m, recent.iter()));
    }

    fn recent_choice(&mut self, ui: &mut Ui, choice: rot_ui::RecentChoice) {
        match choice {
            rot_ui::RecentChoice::Open(i) => {
                if let Some(p) = self.recent.get(i).map(PathBuf::from) {
                    if p.exists() {
                        if self.guard(ui, Then::Open(vec![p.clone()])) {
                            self.remember(ui, std::slice::from_ref(&p));
                            self.open_paths(ui, vec![p]);
                        }
                    } else {
                        self.recent.remove(&p.to_string_lossy());
                        self.remember(ui, &[]);
                        self.say(ui, "That picture is no longer there.");
                    }
                }
            }
            rot_ui::RecentChoice::Clear => {
                self.recent.clear();
                self.remember(ui, &[]);
            }
        }
    }

    fn session_from_view(&mut self, ui: &mut Ui) {
        let (Some(s), Some(img)) = (
            &self.shown,
            ui.get(self.view).and_then(|v| v.image().cloned()),
        ) else {
            return;
        };
        if let Some(frame) = Frame::new(img.width(), img.height(), img.to_straight_rgba()) {
            self.session = Some(Session::new(s.entry.path.clone(), frame));
        }
    }

    fn copy_image(&mut self, ui: &mut Ui) {
        let Some(img) = ui.get(self.view).and_then(|v| v.image().cloned()) else {
            self.say(ui, "There is no picture to copy.");
            return;
        };
        let marked = self
            .session
            .as_ref()
            .filter(|s| !s.overlay.is_empty())
            .map(Session::state);
        let data = ClipData::new().with("image/png", move || {
            let bytes = match &marked {
                Some(state) => {
                    let f = state.flattened();
                    edit::png_bytes(&f.rgba, f.w, f.h)
                }
                None => edit::png_bytes(&img.to_straight_rgba(), img.width(), img.height()),
            };
            rot_ui::Zeroizing::new(bytes)
        });
        ui.set_clipboard(data);
        self.say(ui, "Picture copied.");
    }

    fn open_map(&mut self, ui: &mut Ui) {
        let Some((lat, lon)) = self.shown.as_ref().and_then(|s| gps(&s.loaded.exif)) else {
            self.say(ui, "This picture has no location.");
            return;
        };
        self.spawn(ui, "map", move || {
            let geo = format!("geo:{lat:.6},{lon:.6}");
            let osm = format!(
                "https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=16/{lat:.6}/{lon:.6}"
            );
            let first = rot_desktop::launch::open_uri(&geo);
            let result = match first {
                Ok(()) => Ok(()),
                Err(_) => rot_desktop::launch::open_uri(&osm),
            };
            Msg::Opened(result.err().map(|e| format!("{e:#}")).into_iter().collect())
        });
    }

    fn file_command(&mut self, ui: &mut Ui, cmd: &str) -> bool {
        let path = self.target(ui).map(|e| e.path);
        let confirm = self.cfg.image.confirm_trash;
        let Some(out) = self.files.command(ui, cmd, path.as_deref(), confirm) else {
            return false;
        };
        self.file_outcome(ui, out);
        true
    }

    fn file_outcome(&mut self, ui: &mut Ui, out: FileOutcome) {
        match out {
            FileOutcome::Idle => {}
            FileOutcome::Said(t) => self.say(ui, t),
            FileOutcome::Problem(t) => self.problem(ui, t),
            FileOutcome::Renamed { from, to } => self.renamed(ui, from, to),
            FileOutcome::Trashed(path) => {
                self.removed(ui, &path);
                self.say(ui, "Moved to the trash.");
            }
        }
    }

    fn context_menu(&self) -> Menu {
        let mut items = vec![
            MenuItem::new("Next", Command::Next),
            MenuItem::new("Previous", Command::Previous),
            MenuItem::separator(),
            MenuItem::new("Fit to window", Command::ZoomFit),
            MenuItem::new("Actual size", Command::ZoomActual),
            MenuItem::new("Full screen", Command::Fullscreen),
            MenuItem::new("Browse thumbnails", Command::Browse),
            MenuItem::separator(),
            MenuItem::new("Rotate left", Command::RotateLeft),
            MenuItem::new("Rotate right", Command::RotateRight),
            MenuItem::new("Crop", Command::Crop),
            MenuItem::separator(),
            MenuItem::new("Copy picture", Command::Copy),
        ];
        items.extend(self.files.context_items());
        let mut menu = Menu::new(items);
        menu.auto_mnemonics();
        menu
    }

    fn delete_target(&mut self, ui: &mut Ui) {
        let Some(e) = self.target(ui) else { return };
        let m = MessageDialog::confirm(
            "Delete permanently",
            format!("Delete {} permanently?", e.name),
            "Delete",
        )
        .destructive()
        .change("This cannot be undone.");
        ui.open_dialog_tagged(m.spec(), Tag::Delete(e.path));
    }

    fn do_delete(&mut self, ui: &mut Ui, path: &Path) {
        match std::fs::remove_file(path) {
            Ok(()) => {
                self.removed(ui, path);
                self.say(ui, "Deleted.");
            }
            Err(e) => self.problem(ui, format!("Cannot delete: {e}.")),
        }
    }

    fn removed(&mut self, ui: &mut Ui, path: &Path) {
        let was_current = self.shown.as_ref().is_some_and(|s| s.entry.path == path)
            || self.want.as_deref() == Some(path);
        let removed_at = self.folder.borrow().position(path);
        self.folder.borrow_mut().remove(path);
        let len = self.folder.borrow().len();
        if len == 0 {
            self.end_session(ui);
            self.clear_view(ui, "No pictures left in this set.");
            self.refresh_views(ui);
            return;
        }
        if was_current {
            self.end_session(ui);
            self.want = None;
            let i = removed_at.unwrap_or(0).min(len - 1);
            self.show(ui, i);
        } else {
            let cur = self.shown.as_ref().map(|s| s.entry.path.clone());
            self.idx = cur
                .and_then(|p| self.folder.borrow().position(&p))
                .or(self.idx);
            self.sync_all(ui);
        }
        self.refresh_views(ui);
    }

    fn renamed(&mut self, ui: &mut Ui, from: PathBuf, to: PathBuf) {
        let was_current = self.shown.as_ref().is_some_and(|s| s.entry.path == from);
        self.folder.borrow_mut().remove(&from);
        if let Some(e) = Entry::probe(&to) {
            self.folder.borrow_mut().upsert(e);
        }
        if was_current {
            self.want = Some(to.clone());
            let pos = self.folder.borrow().position(&to);
            if let Some(i) = pos {
                self.show(ui, i);
            }
        }
        self.refresh_views(ui);
        let name = to
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.say(ui, format!("Renamed to {name}."));
    }

    fn changes(&mut self, ui: &mut Ui, batch: Batch) {
        if batch.relist {
            self.rescan(ui);
            return;
        }
        let mut touched = false;
        for p in &batch.paths {
            if !crate::folder::is_image(p) {
                continue;
            }
            match Entry::probe(p) {
                Some(e) => {
                    let same = self
                        .folder
                        .borrow()
                        .position(p)
                        .is_some_and(|i| self.folder.borrow().get(i).is_some_and(|x| *x == e));
                    if !same {
                        self.folder.borrow_mut().upsert(e);
                        touched = true;
                    }
                }
                None => touched |= self.folder.borrow_mut().remove(p),
            }
        }
        if touched {
            let editing = self.dirty();
            if editing {
                let cur = self.shown.as_ref().map(|s| s.entry.path.clone());
                self.idx = cur
                    .and_then(|p| self.folder.borrow().position(&p))
                    .or(self.idx);
                self.refresh_views(ui);
                self.sync_all(ui);
            } else {
                self.after_folder_change(ui);
            }
        }
    }

    fn sort(&mut self, ui: &mut Ui, sort: Option<Sort>, desc: Option<bool>) {
        let (s0, d0) = self.folder.borrow().sort_by();
        self.folder
            .borrow_mut()
            .set_sort(sort.unwrap_or(s0), desc.unwrap_or(d0));
        let cur = self.shown.as_ref().map(|s| s.entry.path.clone());
        self.idx = cur
            .and_then(|p| self.folder.borrow().position(&p))
            .or(self.idx);
        self.sync_all(ui);
    }

    fn command(&mut self, ui: &mut Ui, cmd: &str) {
        if self.handle_standard(ui, cmd) {
            return;
        }
        if let Some(choice) = rot_ui::recent_choice(cmd) {
            self.recent_choice(ui, choice);
        } else if let Some(i) = cmd
            .strip_prefix("ratio.")
            .and_then(|n| n.parse::<usize>().ok())
        {
            self.ratio = i.min(RATIOS.len() - 1);
            if self.can_edit(ui) {
                self.cropping = false;
                self.set_crop(ui, true);
            }
        } else if let Some(cmd) = Command::parse(cmd) {
            self.run(ui, cmd);
        } else {
            self.file_command(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::ToolSelect => self.pick_tool(ui, Tool::Select),
            Command::ToolArrow => self.pick_tool(ui, Tool::Arrow),
            Command::ToolLine => self.pick_tool(ui, Tool::Line),
            Command::ToolRect => self.pick_tool(ui, Tool::Rect),
            Command::ToolEllipse => self.pick_tool(ui, Tool::Ellipse),
            Command::ToolPen => self.pick_tool(ui, Tool::Pen),
            Command::ToolText => self.pick_tool(ui, Tool::Text),
            Command::ToolHighlight => self.pick_tool(ui, Tool::Highlight),
            Command::ToolRedact => self.pick_tool(ui, Tool::Redact),
            Command::NudgeLeft => self.nudge(ui, -NUDGE, 0.0),
            Command::NudgeRight => self.nudge(ui, NUDGE, 0.0),
            Command::NudgeDown => self.nudge(ui, 0.0, NUDGE),
            Command::NudgeUp => self.nudge(ui, 0.0, -NUDGE),
            Command::Trash | Command::Delete if self.annotating(ui) => self.delete_mark(ui),
            Command::Trash => {
                self.file_command(ui, cmd.name());
            }
            Command::Annotate => self.annotate_toggle(ui),
            Command::Straighten => self.straighten_dialog(ui),
            Command::Quit | Command::Close => {
                if self.guard(ui, Then::Quit) {
                    ui.quit();
                }
            }
            Command::Next => self.step(ui, 1),
            Command::Previous => self.step(ui, -1),
            Command::First => {
                if self.idx.is_some() {
                    self.goto(ui, 0);
                }
            }
            Command::Last => {
                let n = self.folder.borrow().len();
                if n > 0 {
                    self.goto(ui, n - 1);
                }
            }
            Command::Random => {
                let n = self.folder.borrow().len();
                if n > 1 {
                    let mut i = random_below(n);
                    if Some(i) == self.idx {
                        i = (i + 1) % n;
                    }
                    self.goto(ui, i);
                }
            }
            Command::Toolbar => self.toolbar_view.toggle(ui, self.tools_row, self.menu),
            Command::ZoomIn => self.zoom_step(ui, 1),
            Command::ZoomOut => self.zoom_step(ui, -1),
            Command::ZoomFit | Command::ZoomReset => self.set_fit(ui, Fit::Window),
            Command::ZoomFill => self.set_fit(ui, Fit::Fill),
            Command::ZoomWidth => self.set_fit(ui, Fit::Width),
            Command::ZoomHeight => self.set_fit(ui, Fit::Height),
            Command::ZoomActual => {
                let actual = ui.get(self.view).map(ImageView::fit) == Some(Fit::Actual);
                let fit = if actual { self.cfg.fit() } else { Fit::Actual };
                self.set_fit(ui, fit);
            }
            Command::Fullscreen => {
                if self.slideshow {
                    self.slide_stop(ui);
                } else {
                    self.set_fullscreen(ui, !self.fullscreen);
                }
            }
            Command::Slideshow => {
                if self.slideshow {
                    self.slide_stop(ui);
                } else {
                    self.slide_start(ui);
                }
            }
            Command::Browse => {
                if self.cropping {
                    self.apply_crop(ui);
                } else {
                    self.set_browser(ui, !self.browser);
                }
            }
            Command::Filmstrip => {
                self.strip_on = !self.strip_on;
                self.sync_layout(ui);
                self.sync_menu(ui);
            }
            Command::Info => {
                self.info_on = !self.info_on;
                self.sync_layout(ui);
                self.sync_menu(ui);
            }
            Command::Smooth => {
                self.cfg.image.smooth_zoom = !self.cfg.image.smooth_zoom;
                self.apply_view_config(ui);
                self.sync_menu(ui);
            }
            Command::AnimToggle => self.anim_toggle(ui),
            Command::AnimStep => self.anim_step(ui),
            Command::RotateLeft => self.edit(ui, Step::Do(Op::Orient(edit::ROTATE_LEFT))),
            Command::RotateRight => self.edit(ui, Step::Do(Op::Orient(edit::ROTATE_RIGHT))),
            Command::Rotate180 => self.edit(ui, Step::Do(Op::Orient(edit::ROTATE_HALF))),
            Command::FlipH => self.edit(ui, Step::Do(Op::Orient(edit::FLIP_H))),
            Command::FlipV => self.edit(ui, Step::Do(Op::Orient(edit::FLIP_V))),
            Command::Crop => {
                if self.cropping {
                    self.set_crop(ui, false);
                } else if self.can_edit(ui) {
                    self.set_crop(ui, true);
                }
            }
            Command::Resize => self.resize_dialog(ui),
            Command::Adjust => self.adjust_open(ui),
            Command::Grayscale => self.edit(ui, Step::Do(Op::Effect(Effect::Grayscale))),
            Command::Sepia => self.edit(ui, Step::Do(Op::Effect(Effect::Sepia))),
            Command::Invert => self.edit(ui, Step::Do(Op::Effect(Effect::Invert))),
            Command::Undo => self.edit(ui, Step::Undo),
            Command::Redo => self.edit(ui, Step::Redo),
            Command::Save => self.save(ui),
            Command::SaveAs => self.save_as(ui),
            Command::Print => self.print_dialog(ui),
            Command::SetWallpaper => self.set_wallpaper(ui),
            Command::Open => self.open_dialog(ui, FileKind::Open),
            Command::OpenFolder => self.open_dialog(ui, FileKind::Folder),
            Command::Refresh => {
                self.cache.clear();
                self.thumbs.clear();
                if let Some(e) = self.target(ui) {
                    self.show_entry(ui, &e);
                }
                self.rescan(ui);
            }
            Command::Copy => self.copy_image(ui),
            Command::OpenMap => self.open_map(ui),
            Command::Delete => self.delete_target(ui),
            Command::SortName => self.sort(ui, Some(Sort::Name), None),
            Command::SortModified => self.sort(ui, Some(Sort::Modified), None),
            Command::SortSize => self.sort(ui, Some(Sort::Size), None),
            Command::SortDesc => {
                let desc = self.folder.borrow().sort_by().1;
                self.sort(ui, None, Some(!desc));
            }
            Command::BgTheme | Command::BgSunken | Command::BgChecker => {
                self.cfg.image.background = cmd.name().trim_start_matches("bg.").to_string();
                self.apply_view_config(ui);
                self.sync_menu(ui);
            }
        }
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, result: DialogResult) {
        if let Some((verdict, then)) = self.unsaved.answer(id, &result) {
            match verdict {
                Some(rot_ui::Verdict::Discard) => {
                    self.end_session(ui);
                    if let Some(first) = self
                        .shown
                        .as_ref()
                        .and_then(|s| s.loaded.images.first().cloned())
                    {
                        ui.update(self.view, |v| v.set_image(Some(first)));
                    }
                    self.sync_all(ui);
                    self.run_then(ui, then);
                }
                Some(rot_ui::Verdict::Save) => {
                    if let Some(s) = &self.session {
                        let path = s.path.clone();
                        self.write(ui, path, then);
                    }
                }
                None => {}
            }
            return;
        }
        if let Some((fid, kind)) = self.file_dialog
            && fid == id
        {
            self.file_dialog = None;
            self.file_chosen(ui, kind, &result);
            return;
        }
        if let Some(out) = self.files.dialog_closed(ui, id, &result) {
            self.file_outcome(ui, out);
            return;
        }
        let Some(tag) = ui.take_dialog_tag::<Tag>(id) else {
            return;
        };
        match tag {
            Tag::Delete(path) => {
                if result.is(MESSAGE_CONFIRM) {
                    self.do_delete(ui, &path);
                }
            }
            Tag::Resize => {
                if result.is(OK) {
                    self.resized(ui, &result);
                }
            }
            Tag::Straighten => {
                if result.is(OK) {
                    self.straightened(ui, &result);
                }
            }
            Tag::Text => self.marks_text(ui, &result),
            Tag::Print(path) => {
                if result.is(rot_ui::PRINT_OK) {
                    let job = rot_ui::PrintJob::from_result(&result);
                    self.say(ui, "Printing\u{2026}");
                    if let Some(w) = self.waker.clone()
                        && let Err(e) = w.spawn_job("print", move || {
                            rot_desktop::printers::submit(&path, &job.pages, job.copies)
                        })
                    {
                        self.problem(ui, format!("Cannot start the print worker: {e}."));
                    }
                }
            }
            Tag::Save(path) => {
                if result.is(MESSAGE_CONFIRM) {
                    self.write(ui, path, Then::Nothing);
                }
            }
        }
    }

    fn escape(&mut self, ui: &mut Ui) {
        if self.annotating(ui) {
            if !ui.update(self.view, |v| v.deselect()) {
                self.annotate_off(ui);
            }
        } else if self.adjust.is_open() {
            self.adjust_close(ui);
        } else if self.cropping {
            self.set_crop(ui, false);
        } else if self.slideshow {
            self.slide_stop(ui);
        } else if self.fullscreen {
            self.set_fullscreen(ui, false);
        } else if self.browser {
            self.set_browser(ui, false);
        }
    }

    fn activate_row(&mut self, ui: &mut Ui, key: u64) {
        let row = self.folder.borrow().row_of_key(key);
        if let Some(i) = row {
            self.set_browser(ui, false);
            self.goto(ui, i);
        }
    }

    fn dropped(&mut self, ui: &mut Ui, data: &ClipData) {
        let Some(bytes) = data.produce("text/uri-list") else {
            return;
        };
        let paths = rot_ui::uri_list_paths(&bytes);
        if !paths.is_empty() && self.guard(ui, Then::Open(paths.clone())) {
            self.open_paths(ui, paths);
        }
    }
}

fn menu_bar(cfg: &Config, recent: &Recent, toolbar: bool) -> MenuBar {
    let ratios: Vec<MenuItem> = RATIOS
        .iter()
        .enumerate()
        .map(|(i, (name, _))| MenuItem::new(*name, format!("ratio.{i}")).radio(5, i == 0))
        .collect();
    rot_ui::standard_menu_bar(MenuSpec {
        zoom: true,
        fullscreen: true,
        file: vec![
            MenuItem::new("Open\u{2026}", Command::Open),
            rot_ui::recent_item(recent.iter()),
            MenuItem::new("Open folder\u{2026}", Command::OpenFolder),
            MenuItem::separator(),
            MenuItem::new("Save", Command::Save),
            MenuItem::new("Save as\u{2026}", Command::SaveAs),
            MenuItem::new("Print\u{2026}", Command::Print),
            MenuItem::new("Set as desktop picture", Command::SetWallpaper),
            MenuItem::separator(),
        ]
        .into_iter()
        .chain(FileActions::items())
        .chain([
            MenuItem::separator(),
            MenuItem::new("Show on &map", Command::OpenMap),
            MenuItem::new("&Delete permanently\u{2026}", Command::Delete),
        ])
        .collect(),
        edit: vec![
            MenuItem::new("Undo", Command::Undo),
            MenuItem::new("Redo", Command::Redo),
            MenuItem::separator(),
            MenuItem::new("Copy picture", Command::Copy),
            MenuItem::separator(),
            MenuItem::new("Rotate left", Command::RotateLeft),
            MenuItem::new("Rotate right", Command::RotateRight),
            MenuItem::new("Rotate 180\u{b0}", Command::Rotate180),
            MenuItem::new("Flip horizontally", Command::FlipH),
            MenuItem::new("Flip vertically", Command::FlipV),
            MenuItem::separator(),
            MenuItem::new("Annotate", Command::Annotate).checkable(false),
            MenuItem::new("Crop", Command::Crop).checkable(false),
            MenuItem::submenu("Crop ratio", Menu::new(ratios)),
            MenuItem::new("Straighten\u{2026}", Command::Straighten),
            MenuItem::new("Resize\u{2026}", Command::Resize),
            MenuItem::separator(),
            MenuItem::new("Adjust colours\u{2026}", Command::Adjust),
            MenuItem::submenu(
                "Colour effect",
                Menu::new(vec![
                    MenuItem::new("Grayscale", Command::Grayscale),
                    MenuItem::new("Sepia", Command::Sepia),
                    MenuItem::new("Invert colours", Command::Invert),
                ]),
            ),
        ],
        view: vec![
            MenuItem::new("Fit to window", Command::ZoomFit).radio(1, cfg.fit() == Fit::Window),
            MenuItem::new("Fit width", Command::ZoomWidth).radio(1, cfg.fit() == Fit::Width),
            MenuItem::new("Fit height", Command::ZoomHeight).radio(1, cfg.fit() == Fit::Height),
            MenuItem::new("Fill window", Command::ZoomFill).radio(1, cfg.fit() == Fit::Fill),
            MenuItem::new("Actual size", Command::ZoomActual).radio(1, cfg.fit() == Fit::Actual),
            MenuItem::separator(),
            MenuItem::new("Slideshow", Command::Slideshow).checkable(false),
            MenuItem::new("Browse thumbnails", Command::Browse).checkable(false),
            MenuItem::new("Filmstrip", Command::Filmstrip).checkable(cfg.image.filmstrip),
            MenuItem::new("Information panel", Command::Info).checkable(cfg.image.info),
            MenuItem::separator(),
            MenuItem::new("Play or pause animation", Command::AnimToggle),
            MenuItem::new("Step animation frame", Command::AnimStep),
            MenuItem::separator(),
            MenuItem::new("Smooth zoom", Command::Smooth).checkable(cfg.image.smooth_zoom),
            MenuItem::submenu(
                "Background",
                Menu::new(vec![
                    MenuItem::new("Theme", Command::BgTheme).radio(2, true),
                    MenuItem::new("Sunken", Command::BgSunken).radio(2, false),
                    MenuItem::new("Checkerboard", Command::BgChecker).radio(2, false),
                ]),
            ),
            MenuItem::submenu(
                "Sort by",
                Menu::new(vec![
                    MenuItem::new("Name", Command::SortName).radio(3, true),
                    MenuItem::new("Modified", Command::SortModified).radio(3, false),
                    MenuItem::new("Size", Command::SortSize).radio(3, false),
                    MenuItem::separator(),
                    MenuItem::new("Descending", Command::SortDesc).checkable(false),
                ]),
            ),
            MenuItem::separator(),
            MenuItem::new("Refresh", Command::Refresh),
        ],
        menus: vec![(
            "Go".into(),
            vec![
                MenuItem::new("Next", Command::Next),
                MenuItem::new("Previous", Command::Previous),
                MenuItem::new("First", Command::First),
                MenuItem::new("Last", Command::Last),
                MenuItem::new("Random", Command::Random),
            ],
        )],
        toolbar: Some(toolbar),
        ..MenuSpec::default()
    })
}

fn toolbar(_cfg: &Config) -> Toolbar {
    Toolbar::new(vec![
        ToolItem::new(Command::Open, "Open")
            .icon("document-open")
            .tooltip("Open pictures"),
        ToolItem::separator(),
        ToolItem::new(Command::Previous, "Previous")
            .icon("go-previous")
            .tooltip("Previous picture"),
        ToolItem::new(Command::Next, "Next")
            .icon("go-next")
            .tooltip("Next picture"),
        ToolItem::separator(),
        ToolItem::new(Command::ZoomOut, "Zoom out")
            .icon("zoom-out")
            .tooltip("Zoom out"),
        ToolItem::new(Command::ZoomIn, "Zoom in")
            .icon("zoom-in")
            .tooltip("Zoom in"),
        ToolItem::new(Command::ZoomFit, "Fit")
            .icon("zoom-fit-best")
            .tooltip("Fit to window"),
        ToolItem::new(Command::ZoomActual, "100%")
            .icon("zoom-original")
            .tooltip("Actual size"),
        ToolItem::separator(),
        ToolItem::new(Command::RotateLeft, "Rotate left")
            .icon("object-rotate-left")
            .tooltip("Rotate left"),
        ToolItem::new(Command::RotateRight, "Rotate right")
            .icon("object-rotate-right")
            .tooltip("Rotate right"),
        ToolItem::new(Command::Crop, "Crop")
            .icon("transform-crop-symbolic")
            .tooltip("Crop")
            .toggle(false),
        ToolItem::new(Command::Annotate, "Annotate")
            .icon("draw-brush-symbolic")
            .tooltip("Annotate")
            .toggle(false),
        ToolItem::separator(),
        ToolItem::new(Command::Browse, "Browse")
            .icon("view-grid-symbolic")
            .tooltip("Browse thumbnails")
            .toggle(false),
        ToolItem::new(Command::Slideshow, "Slideshow")
            .icon("media-playback-start")
            .tooltip("Slideshow")
            .toggle(false),
        ToolItem::new(Command::Fullscreen, "Full screen")
            .icon("view-fullscreen")
            .tooltip("Full screen")
            .toggle(false),
    ])
}

impl App for Viewer {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.thumbs.set_waker(waker.clone());
        self.waker = Some(waker);
        self.spawn(ui, "apps", || Msg::Apps(Arc::new(rot_desktop::load_apps())));
        if let Some(start) = self.start.take() {
            if let Some(focus) = start.preferences {
                self.preferences(ui, focus.as_deref());
            }
            self.open_paths(ui, start.paths);
            if start.fullscreen {
                self.set_fullscreen(ui, true);
            }
            if start.slideshow {
                self.slide_start(ui);
            }
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Msg>() {
            Ok(m) => *m,
            Err(other) => {
                match other.downcast::<ThumbReady>() {
                    Ok(r) => {
                        self.thumbs.store(*r);
                        if let Some(g) = ui.get_mut(self.grid) {
                            g.update(|_| ());
                        }
                        ui.update(self.strip, |_| Change::Paint);
                    }
                    Err(other) => match other.downcast::<Wallpaper>() {
                        Ok(done) => match done.0 {
                            Ok(()) => self.say(ui, "Desktop picture changed."),
                            Err(e) => self.problem(ui, e),
                        },
                        Err(other) => match other.downcast::<rot_desktop::printers::Printed>() {
                            Ok(printed) => match printed.into_report() {
                                Ok(done) => self.say(ui, done),
                                Err(e) => self.problem(ui, e),
                            },
                            Err(other) => {
                                if let Ok(f) = other.downcast::<JobFailed>() {
                                    self.problem(ui, f.to_string());
                                }
                            }
                        },
                    },
                }
                return;
            }
        };
        match msg {
            Msg::Scanned {
                rev,
                entries,
                initial,
            } => {
                if rev == self.rev {
                    self.scanned(ui, entries, initial);
                }
            }
            Msg::Loaded { path, key, result } => self.loaded(ui, path, key, result),
            Msg::Changes { rev, batch } => {
                if rev == self.rev {
                    self.changes(ui, batch);
                }
            }
            Msg::Tick(t) => self.tick(ui, t),
            Msg::Slide(t) => self.slide_tick(ui, t),
            Msg::Edited {
                epoch,
                step,
                result,
            } => self.edited(ui, epoch, step, result),
            Msg::Preview { epoch, result } => {
                if epoch == self.preview_gen
                    && let Ok(image) = result
                {
                    self.adjust.show(ui, self.view, image);
                }
            }
            Msg::Saved { path, then, result } => self.saved(ui, path, then, result),
            Msg::Apps(a) => {
                self.apps = Some(a);
                self.sync_menu(ui);
            }
            Msg::Opened(errors) => {
                if !errors.is_empty() {
                    self.problem(ui, errors.join("; "));
                }
            }
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> bool {
        false
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => {
                if self.guard(ui, Then::Quit) {
                    ui.quit();
                }
            }
            Event::Cancel => self.escape(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::WindowState { fullscreen, .. } => {
                if fullscreen != self.fullscreen {
                    self.fullscreen = fullscreen;
                    self.sync_layout(ui);
                    self.sync_menu(ui);
                }
            }
            Event::Activated(w, code) if w == self.view.id() => match code {
                ACTIVATE_DOUBLE => {
                    if self.slideshow {
                        self.slide_stop(ui);
                    } else {
                        self.set_fullscreen(ui, !self.fullscreen);
                    }
                }
                ACTIVATE_NEXT => self.step(ui, 1),
                ACTIVATE_PREVIOUS => self.step(ui, -1),
                ACTIVATE_MARKS => self.marks_committed(ui),
                ACTIVATE_TEXT => self.mark_text_dialog(ui),
                _ => {}
            },
            Event::Changed(w) if self.markup.owns(w) => self.marks_restyled(ui),
            Event::Activated(w, i) if w == self.strip.id() => self.goto(ui, i),
            Event::RowActivated(w, key) if w == self.grid.id() => self.activate_row(ui, key),
            Event::RowSelected(w, _) if w == self.grid.id() => {
                self.sync_menu(ui);
            }
            Event::Changed(w) | Event::Clicked(w) if self.adjust.control(w).is_some() => {
                if let Some(c) = self.adjust.control(w) {
                    self.adjust_event(ui, c);
                }
            }
            Event::Changed(w) if w == self.view.id() => {
                self.marks_synced(ui);
                self.sync_status(ui);
                self.sync_menu(ui);
            }
            Event::RowContext(w, _, at) if w == self.view.id() => {
                ui.open_menu_at(at, self.context_menu(), false);
            }
            Event::Dropped(_, data, _) => self.dropped(ui, &data),
            _ => {}
        }
    }
}

impl StatusReport for Viewer {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Viewer {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>().and::<rot_ui::FileAction>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: rot_ui::about!("Image", "org.rot.Image"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        if old.image.cache_mb != self.cfg.image.cache_mb {
            self.cache = Lru::new(self.cfg.cache_bytes());
        }
        if old.image.filmstrip != self.cfg.image.filmstrip {
            self.strip_on = self.cfg.image.filmstrip;
        }
        if old.image.info != self.cfg.image.info {
            self.info_on = self.cfg.image.info;
        }
        if (old.image.sort.as_str(), old.image.sort_desc)
            != (self.cfg.image.sort.as_str(), self.cfg.image.sort_desc)
        {
            self.sort(
                ui,
                Some(Sort::parse(&self.cfg.image.sort)),
                Some(self.cfg.image.sort_desc),
            );
        }
        self.apply_view_config(ui);
        self.sync_layout(ui);
        self.sync_menu(ui);
        match problem {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
    }
}
