//! The window: menu bar, toolbar with breadcrumbs, sidebar, the folder as a
//! table, status line. Listing, live updates and file operations run on
//! worker threads and reach the UI as messages (`Msg`) through the Waker.
//!
//! ROT-GAP(explorer-views): icon and grid views and thumbnails (need rot-ui's
//! icon grid and image loading); the folder is shown as a details table.
//! ROT-GAP(explorer-archives): browsing and extracting/creating archives.
//! ROT-GAP(explorer-storage): disk usage view and partitions (rot-storage).
//! ROT-GAP(explorer-panes): tabs and split or dual pane (rot-ui containers).
//! ROT-GAP(explorer-search): search in the folder tree and by content.
//! ROT-GAP(explorer-mounting): mounting, unmounting and ejecting unmounted
//! devices (udisks2); only mounted filesystems are listed.
//! ROT-GAP(ui-dnd): dragging items to folders or other windows.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rot_desktop::Entry as AppEntry;
use rot_ui::{
    Align, App, Button, Cell, Column, Container, DialogId, Event, Id, Label, Layout, List, ListRow,
    MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, Message, MessageDialog, Rgba, Scope, Separator,
    SortDir, Space, Table, TableModel, TextInput, Ui, Waker,
};

use crate::clipboard::{self, ClipOp};
use crate::config::Config;
use crate::dialogs;
use crate::fmt;
use crate::mime::MimeDb;
use crate::model::{Item, Rows, SortSpec, key_of, valid_name};
use crate::ops::{Answer, Conflict, Engine, Outcome, Progress, Resolution, Restore, Totals};
use crate::places::{self, Bookmark, Mount};
use crate::props;
use crate::trash::{self, TrashDir};
use crate::watch::{self, Watcher};
use crate::widgets::{Host, HostState, Job, Shared, Text};

// ── locations ───────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loc {
    Dir(PathBuf),
    Trash,
}

/// Where the user wants to go, from text typed in the location field or
/// given on the command line: a path (`~`, relative to `cwd`), a `file://`
/// URI, or `trash:`.
pub fn parse_location(text: &str, cwd: &Path, home: &Path) -> Option<Loc> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if t == "trash:" || t == "trash:///" || t == "trash://" {
        return Some(Loc::Trash);
    }
    if let Some(rest) = t.strip_prefix("file://") {
        return Some(Loc::Dir(normalize(
            &cwd.join(places::percent_decode_path(rest)),
        )));
    }
    let raw = t.to_string();
    let p = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        cwd.join(&raw)
    };
    Some(Loc::Dir(normalize(&p)))
}

fn props_title(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!(
            "Properties: {}",
            one.file_name().map_or_else(
                || one.display().to_string(),
                |n| n.to_string_lossy().into_owned()
            )
        ),
        _ => "Properties".to_string(),
    }
}

fn props_rows(paths: &[PathBuf], db: &MimeDb, totals: Option<&Totals>) -> Vec<(String, String)> {
    match paths {
        [one] => props::rows(one, db, totals),
        many => props::rows_many(many, totals),
    }
}

/// Where a rename to the typed `name` goes; `None` when the name is the one
/// shown (a name that is not UTF-8 is shown lossily, and typing that back
/// must not rename the file to the lossy spelling).
fn rename_target(from: &Path, name: &str) -> Option<PathBuf> {
    let shown = from.file_name()?.to_string_lossy();
    (shown != name).then(|| from.with_file_name(name))
}

/// Remove `.` and resolve `..` textually (symlinks are left alone).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

/// Breadcrumb buttons for `p`: at most `max`, the leading ones folded into
/// one "…" that goes to the first hidden folder's parent.
pub fn crumbs(p: &Path, max: usize) -> Vec<(String, PathBuf)> {
    let mut all: Vec<(String, PathBuf)> = vec![("/".into(), PathBuf::from("/"))];
    let mut acc = PathBuf::from("/");
    for c in p.components() {
        if let std::path::Component::Normal(n) = c {
            acc.push(n);
            all.push((n.to_string_lossy().into_owned(), acc.clone()));
        }
    }
    if all.len() > max && max >= 2 {
        let cut = all.len() - (max - 1);
        let target = all[cut - 1].1.clone();
        let mut v = vec![("…".to_string(), target)];
        v.extend(all.split_off(cut));
        return v;
    }
    all
}

// ── the table's data ────────────────────────────────────────────────────

pub struct DirModel {
    rows: Rows,
    muted: Rgba,
    urgent: Rgba,
}

impl TableModel for DirModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, Item::key)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.rows.row_of(key)
    }
    fn cell(&self, row: usize, column: usize) -> Cell {
        let Some(it) = self.rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => {
                let c = Cell::text(format!("{}{}", it.name, it.marker()));
                if it.is_dir { c.bold() } else { c }
            }
            1 => {
                if it.is_dir {
                    Cell::text("")
                } else {
                    Cell::number(fmt::size(it.size))
                }
            }
            2 => match &it.trashed {
                Some(t) => Cell::text(
                    t.deleted
                        .replace('T', " ")
                        .chars()
                        .take(16)
                        .collect::<String>(),
                ),
                None => Cell::text(fmt::stamp(it.mtime)),
            },
            _ => match &it.trashed {
                Some(t) => Cell::text(
                    t.original
                        .parent()
                        .map_or_else(String::new, |p| p.display().to_string()),
                ),
                None => Cell::text(&*it.kind),
            },
        };
        if it.broken {
            c.fg(self.urgent)
        } else if it.hidden() {
            c.fg(self.muted)
        } else {
            c
        }
    }
}

type DirTable = Table<DirModel>;

fn columns(trash: bool) -> Vec<Column> {
    vec![
        Column::new("Name").width(340.0).sortable(),
        Column::new("Size").width(90.0).numeric().sortable(),
        Column::new(if trash { "Deleted" } else { "Modified" })
            .width(140.0)
            .sortable(),
        Column::new(if trash { "Original location" } else { "Type" })
            .width(280.0)
            .sortable(),
    ]
}

// ── messages from workers ───────────────────────────────────────────────

enum Msg {
    Chunk {
        rev: u64,
        items: Vec<Item>,
    },
    Listed {
        rev: u64,
        error: Option<(std::io::ErrorKind, String)>,
        space: Option<(u64, u64)>,
    },
    Changes {
        rev: u64,
        removed: Vec<PathBuf>,
        upserts: Vec<Item>,
        space: Option<(u64, u64)>,
    },
    Relist {
        rev: u64,
    },
    Apps(Arc<Vec<AppEntry>>),
    Mounts,
    Progress {
        id: u64,
        p: Progress,
    },
    Conflict {
        id: u64,
        c: Conflict,
    },
    Done {
        id: u64,
        verb: &'static str,
        out: Outcome,
    },
    /// The Properties rows, built off the UI thread (they open files and
    /// walk folders).
    Props {
        token: u64,
        rows: Vec<(String, String)>,
    },
    Note(String),
}

/// What a worker does with files.
#[derive(Clone, Debug)]
enum Task {
    Copy { srcs: Vec<PathBuf>, dest: PathBuf },
    Move { srcs: Vec<PathBuf>, dest: PathBuf },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Restore(Vec<Restore>),
    EmptyTrash,
    Rename { from: PathBuf, to: PathBuf },
    Mkdir(PathBuf),
}

impl Task {
    fn verb(&self) -> &'static str {
        match self {
            Task::Copy { .. } => "Copying",
            Task::Move { .. } => "Moving",
            Task::Trash(_) => "Moving to Trash",
            Task::Delete(_) | Task::EmptyTrash => "Deleting",
            Task::Restore(_) => "Restoring",
            Task::Rename { .. } => "Renaming",
            Task::Mkdir(_) => "Creating folder",
        }
    }
}

struct Running {
    id: u64,
    cancel: Arc<AtomicBool>,
    reply: mpsc::Sender<Answer>,
}

enum Pending {
    Conflict {
        op: u64,
    },
    Rename {
        from: PathBuf,
        text: Text,
    },
    NewFolder {
        dir: PathBuf,
        text: Text,
    },
    Delete(Vec<PathBuf>),
    EmptyTrash,
    Quit,
    Props {
        token: u64,
        cancel: Arc<AtomicBool>,
        values: dialogs::Values,
    },
    Info,
}

struct Place {
    loc: Loc,
}

struct Env {
    home: PathBuf,
    config_home: PathBuf,
    data_home: PathBuf,
    uid: u32,
}

impl Env {
    fn detect() -> Env {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let dir = |var: &str, rel: &str| {
            std::env::var_os(var)
                .filter(|s| !s.is_empty())
                .map_or_else(|| home.join(rel), PathBuf::from)
        };
        Env {
            config_home: dir("XDG_CONFIG_HOME", ".config"),
            data_home: dir("XDG_DATA_HOME", ".local/share"),
            // SAFETY: getuid cannot fail.
            uid: unsafe { libc::getuid() },
            home,
        }
    }
}

fn space_of(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct; `c` is a valid C string.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut s) != 0 {
            return None;
        }
        let f = s.f_frsize as u64;
        Some((s.f_bavail as u64 * f, s.f_blocks as u64 * f))
    }
}

/// Send a message when the mount table changes (poll on mountinfo
/// signals changes with POLLERR | POLLPRI).
fn watch_mounts(waker: Waker) {
    std::thread::spawn(move || {
        use std::os::fd::AsRawFd;
        let Ok(f) = std::fs::File::open("/proc/self/mountinfo") else {
            return;
        };
        loop {
            let mut p = libc::pollfd {
                fd: f.as_raw_fd(),
                events: libc::POLLPRI,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            let r = unsafe { libc::poll(&mut p, 1, -1) };
            if r < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return;
            }
            if r > 0 && !waker.send(Msg::Mounts) {
                return;
            }
            // Debounce a burst of mount events.
            std::thread::sleep(Duration::from_millis(300));
        }
    });
}

const SHORT_LIST: usize = 8;

pub struct Explorer {
    cfg: Config,
    env: Env,
    db: Arc<MimeDb>,
    waker: Option<Waker>,
    // widgets
    menu: Id<MenuBar>,
    back: Id<Button>,
    fwd: Id<Button>,
    up: Id<Button>,
    loc_holder: Id<Container>,
    crumb_btns: Vec<(Id<Button>, PathBuf)>,
    loc_edit: Option<Id<TextInput>>,
    sidebar: Id<List>,
    places: Vec<Place>,
    table_holder: Id<Container>,
    table: Id<DirTable>,
    table_trash: bool,
    status: Id<Label>,
    ops_holder: Id<Container>,
    op_label: Option<Id<Label>>,
    cancel_btn: Option<Id<Button>>,
    space: Id<Label>,
    host: Id<Host>,
    hs: Shared,
    // navigation
    loc: Loc,
    history: Vec<Loc>,
    hpos: usize,
    sort: SortSpec,
    show_hidden: bool,
    // loading
    rev: u64,
    stop: Arc<AtomicBool>,
    watcher: Option<Watcher>,
    loaded: bool,
    pending: Vec<(Vec<PathBuf>, Vec<Item>)>,
    restore_keys: Vec<u64>,
    restore_scroll: f64,
    select_after: Vec<PathBuf>,
    // state shown
    note: Option<String>,
    space_text: String,
    // clipboard and open
    paste_into: Option<PathBuf>,
    apps: Option<Arc<Vec<AppEntry>>>,
    ctx_apps: Vec<AppEntry>,
    ctx_target: Option<PathBuf>,
    // operations
    running: Option<Running>,
    queue: VecDeque<Task>,
    /// The user confirmed quitting: leave as soon as the cancelled
    /// operation has removed its unfinished files.
    quitting: bool,
    next_id: u64,
    dialogs: Vec<(DialogId, Pending)>,
}

impl Explorer {
    pub fn build(ui: &mut Ui, cfg: Config, start: Option<&OsStr>) -> Explorer {
        let db = MimeDb::load_system();
        Explorer::build_in(ui, cfg, start, Env::detect(), db)
    }

    fn build_in(ui: &mut Ui, cfg: Config, start: Option<&OsStr>, env: Env, db: MimeDb) -> Explorer {
        let colors = ui.theme().tokens.colors.clone();
        let cwd = std::env::current_dir().unwrap_or_else(|_| env.home.clone());
        let mut select_after = Vec::new();
        let located = start.and_then(|s| match s.to_str() {
            Some(t) => parse_location(t, &cwd, &env.home),
            // Not UTF-8: it can only be a path.
            None => Some(Loc::Dir(normalize(&cwd.join(s)))),
        });
        let loc = match located {
            Some(Loc::Dir(p)) if p.is_file() || (p.exists() && !p.is_dir()) => {
                let parent = p
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                select_after.push(p);
                Loc::Dir(parent)
            }
            Some(l) => l,
            None => Loc::Dir(env.home.clone()),
        };
        let sort = SortSpec {
            column: cfg.sort_column(),
            desc: cfg.explorer.sort_desc,
            folders_first: cfg.explorer.folders_first,
        };
        let show_hidden = cfg.explorer.show_hidden;
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));

        let sort_items: Vec<MenuItem> = ["Name", "Size", "Modified", "Type"]
            .iter()
            .enumerate()
            .map(|(i, n)| MenuItem::new(*n, format!("sort.{i}")).radio(1, i == sort.column))
            .collect();
        let menu = ui.add(
            root,
            MenuBar::new(vec![
                (
                    "&File".into(),
                    Menu::new(vec![
                        MenuItem::new("New &Folder", "new_folder"),
                        MenuItem::new("&Open", "open"),
                        MenuItem::new("Open &Terminal Here", "terminal"),
                        MenuItem::separator(),
                        MenuItem::new("&Properties", "properties"),
                        MenuItem::separator(),
                        MenuItem::new("&Quit", "quit"),
                    ]),
                ),
                (
                    "&Edit".into(),
                    Menu::new(vec![
                        MenuItem::new("Cu&t", "cut"),
                        MenuItem::new("&Copy", "copy"),
                        MenuItem::new("&Paste", "paste"),
                        MenuItem::separator(),
                        MenuItem::new("&Rename…", "rename"),
                        MenuItem::new("Move to &Trash", "trash"),
                        MenuItem::new("&Delete Permanently…", "delete"),
                        MenuItem::new("Res&tore from Trash", "restore"),
                        MenuItem::new("&Empty Trash…", "empty_trash"),
                        MenuItem::separator(),
                        MenuItem::new("Select &All", "select_all"),
                    ]),
                ),
                (
                    "&View".into(),
                    Menu::new(vec![
                        MenuItem::new("Show &hidden files", "hidden").checkable(show_hidden),
                        MenuItem::new("&Folders first", "folders_first")
                            .checkable(sort.folders_first),
                        MenuItem::submenu("&Sort by", Menu::new(sort_items)),
                        MenuItem::new("&Ascending", "sort.asc").radio(2, !sort.desc),
                        MenuItem::new("&Descending", "sort.desc").radio(2, sort.desc),
                        MenuItem::separator(),
                        MenuItem::new("&Refresh", "refresh"),
                    ]),
                ),
                (
                    "&Go".into(),
                    Menu::new(vec![
                        MenuItem::new("&Back", "back"),
                        MenuItem::new("&Forward", "forward"),
                        MenuItem::new("&Up", "up"),
                        MenuItem::new("&Home", "home"),
                        MenuItem::new("&Trash", "go.trash"),
                        MenuItem::new("&Location…", "location"),
                        MenuItem::separator(),
                        MenuItem::new("Add or remove &bookmark", "bookmark"),
                    ]),
                ),
                (
                    "&Help".into(),
                    Menu::new(vec![MenuItem::new("&About", "about")]),
                ),
            ]),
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
        let back = ui.add(bar, Button::new("Back"), Layout::default());
        let fwd = ui.add(bar, Button::new("Forward"), Layout::default());
        let up = ui.add(bar, Button::new("Up"), Layout::default());
        let loc_holder = ui.add(
            bar,
            Container::new(),
            Layout::row().gap(Space::Xs).align(Align::Center).grow(1.0),
        );
        ui.add(root, Separator::horizontal(), Layout::default());

        let body = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let side = ui.add(
            body,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .pad(Space::Sm)
                .width(190.0),
        );
        let sidebar = ui.add(side, List::new(Vec::new()), Layout::default().grow(1.0));
        ui.add(body, Separator::vertical(), Layout::default());
        let table_holder = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let table = ui.add(
            table_holder,
            Table::new(
                columns(false),
                DirModel {
                    rows: Rows::new(show_hidden),
                    muted: colors.muted,
                    urgent: colors.urgent,
                },
            )
            .multi(true)
            .single_click(cfg.explorer.single_click)
            .with_sort(
                sort.column,
                if sort.desc {
                    SortDir::Desc
                } else {
                    SortDir::Asc
                },
            ),
            Layout::default().grow(1.0),
        );
        ui.add(root, Separator::horizontal(), Layout::default());
        let sbar = ui.add(
            root,
            Container::new(),
            Layout::row()
                .gap(Space::Md)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let status = ui.add(sbar, Label::new("Loading…"), Layout::default().grow(1.0));
        let ops_holder = ui.add(
            sbar,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let space = ui.add(sbar, Label::new("").muted(), Layout::default());
        let hs: Shared = Rc::new(RefCell::new(HostState::default()));
        let host = ui.add(
            root,
            Host(hs.clone()),
            Layout::default().width(0.0).height(0.0),
        );

        let k = &cfg.keys;
        for (cmd, chord, scope) in [
            ("quit", &k.quit, Scope::Global),
            ("back", &k.back, Scope::Global),
            ("forward", &k.forward, Scope::Global),
            ("up", &k.up, Scope::Global),
            ("home", &k.home, Scope::Global),
            ("location", &k.location, Scope::Global),
            ("hidden", &k.hidden, Scope::Global),
            ("refresh", &k.refresh, Scope::Global),
            ("new_folder", &k.new_folder, Scope::Global),
            ("properties", &k.properties, Scope::Global),
            ("terminal", &k.terminal, Scope::Global),
            ("bookmark", &k.bookmark, Scope::Global),
            ("copy", &k.copy, Scope::Focused),
            ("cut", &k.cut, Scope::Focused),
            ("paste", &k.paste, Scope::Focused),
            ("rename", &k.rename, Scope::Focused),
            ("trash", &k.trash, Scope::Focused),
            ("delete", &k.delete, Scope::Focused),
        ] {
            if let Err(e) = ui.bind_shortcut(cmd, chord, scope) {
                eprintln!("rot-explorer: {e}");
            }
        }
        ui.set_focus(Some(table.id()));

        let mut e = Explorer {
            cfg,
            env,
            db: Arc::new(db),
            waker: None,
            menu,
            back,
            fwd,
            up,
            loc_holder,
            crumb_btns: Vec::new(),
            loc_edit: None,
            sidebar,
            places: Vec::new(),
            table_holder,
            table,
            table_trash: false,
            status,
            ops_holder,
            op_label: None,
            cancel_btn: None,
            space,
            host,
            hs,
            history: vec![loc.clone()],
            loc,
            hpos: 0,
            sort,
            show_hidden,
            rev: 0,
            stop: Arc::new(AtomicBool::new(false)),
            watcher: None,
            loaded: false,
            pending: Vec::new(),
            restore_keys: Vec::new(),
            restore_scroll: 0.0,
            select_after,
            note: None,
            space_text: String::new(),
            paste_into: None,
            apps: None,
            ctx_apps: Vec::new(),
            ctx_target: None,
            running: None,
            queue: VecDeque::new(),
            quitting: false,
            next_id: 0,
            dialogs: Vec::new(),
        };
        e.rebuild_places(ui);
        e.refresh_chrome(ui);
        e
    }

    // ── small helpers ───────────────────────────────────────────────────

    fn say(&mut self, ui: &mut Ui, text: impl Into<String>) {
        self.note = Some(text.into());
        self.update_status(ui);
    }

    fn trash_dir(&self) -> TrashDir {
        trash::home_trash(&self.env.data_home)
    }

    fn cur_dir(&self) -> Option<&Path> {
        match &self.loc {
            Loc::Dir(p) => Some(p.as_path()),
            Loc::Trash => None,
        }
    }

    fn in_trash(&self) -> bool {
        self.loc == Loc::Trash
    }

    fn selected(&self, ui: &Ui) -> Vec<Item> {
        let Some(t) = ui.get(self.table) else {
            return Vec::new();
        };
        t.selected_keys()
            .into_iter()
            .filter_map(|k| t.model().rows.item_of(k).cloned())
            .collect()
    }

    fn selected_paths(&self, ui: &Ui) -> Vec<PathBuf> {
        self.selected(ui).into_iter().map(|i| i.path).collect()
    }

    // ── sidebar ─────────────────────────────────────────────────────────

    fn rebuild_places(&mut self, ui: &mut Ui) {
        let mut rows = Vec::new();
        let mut places = Vec::new();
        let mut add = |label: String, detail: Option<String>, loc: Loc| {
            let r = ListRow::new(label);
            rows.push(match detail {
                Some(d) => r.detail(d),
                None => r,
            });
            places.push(Place { loc });
        };
        add("Home".into(), None, Loc::Dir(self.env.home.clone()));
        for (label, p) in places::user_dirs(&self.env.home, &self.env.config_home) {
            add(label.into(), None, Loc::Dir(p));
        }
        add("Trash".into(), None, Loc::Trash);
        let mounts: Vec<Mount> = places::read_mounts(&self.env.home);
        for m in mounts {
            let dev = m.source.rsplit('/').next().unwrap_or("").to_string();
            add(m.label, Some(dev), Loc::Dir(m.mountpoint));
        }
        let marks: Vec<Bookmark> = places::read_bookmarks(&self.env.config_home);
        for b in marks {
            add(b.label, None, Loc::Dir(b.path));
        }
        self.places = places;
        if let Some(l) = ui.get_mut(self.sidebar) {
            l.set_rows(rows);
        }
        self.sync_sidebar(ui);
    }

    fn sync_sidebar(&mut self, ui: &mut Ui) {
        let idx = self.places.iter().position(|p| p.loc == self.loc);
        if let Some(l) = ui.get_mut(self.sidebar) {
            l.select(idx);
        }
    }

    // ── chrome: breadcrumbs, history buttons, menu state ────────────────

    fn refresh_chrome(&mut self, ui: &mut Ui) {
        self.loc_edit = None;
        for c in ui.children(self.loc_holder).to_vec() {
            ui.remove(c);
        }
        self.crumb_btns.clear();
        match self.loc.clone() {
            Loc::Trash => {
                ui.add(self.loc_holder, Label::new("Trash"), Layout::default());
            }
            Loc::Dir(p) => {
                let parts = crumbs(&p, 6);
                let n = parts.len();
                for (i, (label, path)) in parts.into_iter().enumerate() {
                    let b = ui.add(self.loc_holder, Button::new(label), Layout::default());
                    self.crumb_btns.push((b, path));
                    if i + 1 < n && i > 0 {
                        ui.add(self.loc_holder, Label::new("/").muted(), Layout::default());
                    }
                }
            }
        }
        if let Some(b) = ui.get_mut(self.back) {
            b.set_disabled(self.hpos == 0);
        }
        if let Some(b) = ui.get_mut(self.fwd) {
            b.set_disabled(self.hpos + 1 >= self.history.len());
        }
        let can_up = self.cur_dir().is_some_and(|p| p.parent().is_some());
        if let Some(b) = ui.get_mut(self.up) {
            b.set_disabled(!can_up);
        }
        let hidden = self.show_hidden;
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked("hidden", hidden);
        }
    }

    fn edit_location(&mut self, ui: &mut Ui) {
        if self.loc_edit.is_some() {
            return;
        }
        for c in ui.children(self.loc_holder).to_vec() {
            ui.remove(c);
        }
        self.crumb_btns.clear();
        let text = match &self.loc {
            Loc::Dir(p) => p.display().to_string(),
            Loc::Trash => "trash:".to_string(),
        };
        let e = ui.add(
            self.loc_holder,
            TextInput::new().with_text(text),
            Layout::default().grow(1.0),
        );
        ui.set_focus(Some(e.id()));
        self.loc_edit = Some(e);
    }

    fn end_location_edit(&mut self, ui: &mut Ui) {
        if self.loc_edit.is_some() {
            self.refresh_chrome(ui);
            ui.set_focus(Some(self.table.id()));
        }
    }

    // ── navigation ──────────────────────────────────────────────────────

    fn go(&mut self, ui: &mut Ui, loc: Loc, record: bool) {
        if record {
            self.history.truncate(self.hpos + 1);
            if self.history.last() != Some(&loc) {
                self.history.push(loc.clone());
            }
            self.hpos = self.history.len() - 1;
        }
        self.loc = loc;
        self.select_after.clear();
        self.restore_keys.clear();
        self.restore_scroll = 0.0;
        self.note = None;
        self.refresh_chrome(ui);
        self.sync_sidebar(ui);
        self.load(ui);
        ui.set_focus(Some(self.table.id()));
    }

    fn go_history(&mut self, ui: &mut Ui, pos: usize) {
        if let Some(l) = self.history.get(pos).cloned() {
            self.hpos = pos;
            self.go(ui, l, false);
        }
    }

    fn reload(&mut self, ui: &mut Ui) {
        if let Some(t) = ui.get(self.table) {
            self.restore_keys = t.selected_keys();
            self.restore_scroll = t.scroll_y();
        }
        self.load(ui);
    }

    /// Start listing the current location on a worker, with a watch for
    /// live changes.
    fn load(&mut self, ui: &mut Ui) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.watcher = None;
        self.rev += 1;
        self.loaded = false;
        self.pending.clear();
        let trash_mode = self.in_trash();
        if trash_mode != self.table_trash {
            self.rebuild_table(ui, trash_mode);
        }
        let sort = self.sort;
        let show = self.show_hidden;
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| {
                m.rows = Rows::new(show);
                m.rows.resort(sort);
            });
        }
        self.space_text.clear();
        self.update_space(ui);
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let (rev, stop, db) = (self.rev, self.stop.clone(), self.db.clone());
        match self.loc.clone() {
            Loc::Dir(dir) => {
                let (w, d, dbw) = (waker.clone(), dir.clone(), db.clone());
                self.watcher = watch::watch(dir.clone(), move |b| {
                    if b.relist {
                        return w.send(Msg::Relist { rev });
                    }
                    let (mut removed, mut upserts) = (Vec::new(), Vec::new());
                    for n in b.names {
                        let p = d.join(&n);
                        match Item::stat(&p, &dbw) {
                            Ok(it) => upserts.push(it),
                            Err(_) => removed.push(p),
                        }
                    }
                    w.send(Msg::Changes {
                        rev,
                        removed,
                        upserts,
                        space: space_of(&d),
                    })
                })
                .ok();
                std::thread::spawn(move || {
                    let r =
                        crate::model::list_dir(&dir, &db, &|| stop.load(Ordering::Relaxed), |c| {
                            waker.send(Msg::Chunk { rev, items: c });
                        });
                    waker.send(Msg::Listed {
                        rev,
                        error: r.err().map(|e| (e.kind(), e.to_string())),
                        space: space_of(&dir),
                    });
                });
            }
            Loc::Trash => {
                let home = self.trash_dir();
                let (uid, hm) = (self.env.uid, self.env.home.clone());
                let _ = trash::ensure(&home);
                let w = waker.clone();
                self.watcher = watch::watch(home.info(), move |_| w.send(Msg::Relist { rev })).ok();
                std::thread::spawn(move || {
                    let mounts: Vec<PathBuf> = places::read_mounts(&hm)
                        .into_iter()
                        .map(|m| m.mountpoint)
                        .collect();
                    let dirs = trash::roots(&home, &mounts, uid);
                    let items = trash::list(&dirs, &db);
                    for c in items.chunks(crate::model::CHUNK) {
                        waker.send(Msg::Chunk {
                            rev,
                            items: c.to_vec(),
                        });
                    }
                    waker.send(Msg::Listed {
                        rev,
                        error: None,
                        space: space_of(&home.root),
                    });
                });
            }
        }
        self.update_status(ui);
    }

    fn rebuild_table(&mut self, ui: &mut Ui, trash_mode: bool) {
        ui.remove(self.table);
        let colors = ui.theme().tokens.colors.clone();
        let sort = self.sort;
        self.table = ui.add(
            self.table_holder,
            Table::new(
                columns(trash_mode),
                DirModel {
                    rows: Rows::new(self.show_hidden),
                    muted: colors.muted,
                    urgent: colors.urgent,
                },
            )
            .multi(true)
            .single_click(self.cfg.explorer.single_click)
            .with_sort(
                sort.column,
                if sort.desc {
                    SortDir::Desc
                } else {
                    SortDir::Asc
                },
            ),
            Layout::default().grow(1.0),
        );
        self.table_trash = trash_mode;
        ui.set_focus(Some(self.table.id()));
    }

    // ── status line ─────────────────────────────────────────────────────

    fn update_space(&mut self, ui: &mut Ui) {
        let text = self.space_text.clone();
        if let Some(l) = ui.get_mut(self.space) {
            l.set_text(text);
        }
    }

    fn update_status(&mut self, ui: &mut Ui) {
        let text = match &self.note {
            Some(n) => n.clone(),
            None => self.count_text(ui),
        };
        if let Some(l) = ui.get_mut(self.status) {
            l.set_text(text);
        }
    }

    fn count_text(&self, ui: &Ui) -> String {
        let Some(t) = ui.get(self.table) else {
            return String::new();
        };
        if !self.loaded {
            return format!(
                "Loading… {}",
                fmt::count(t.model().rows.all.len(), "item", "items")
            );
        }
        let m = t.model();
        let n = t.selection().len();
        if n > 0 {
            let size = m.rows.total_size(t.selection().keys());
            let folders = t
                .selection()
                .keys()
                .filter_map(|k| m.rows.item_of(k))
                .filter(|i| i.is_dir)
                .count();
            let mut s = format!("{n} selected");
            if n > folders {
                s.push_str(&format!(" ({})", fmt::size(size)));
            }
            return s;
        }
        let mut s = fmt::count(m.rows.len(), "item", "items");
        let h = m.rows.hidden_count();
        if h > 0 {
            s.push_str(&format!(", {h} hidden"));
        }
        s
    }

    fn set_space(&mut self, ui: &mut Ui, space: Option<(u64, u64)>) {
        self.space_text = space.map_or_else(String::new, |(free, total)| {
            format!("{} free of {}", fmt::size(free), fmt::size(total))
        });
        self.update_space(ui);
    }

    // ── applying listing results ────────────────────────────────────────

    fn apply_changes(&mut self, ui: &mut Ui, removed: &[PathBuf], upserts: Vec<Item>) {
        let sort = self.sort;
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| m.rows.apply(removed, upserts, sort));
        }
        self.try_select_after(ui);
        self.update_status(ui);
    }

    fn try_select_after(&mut self, ui: &mut Ui) {
        if self.select_after.is_empty() {
            return;
        }
        let keys: Vec<u64> = self.select_after.iter().map(|p| key_of(p)).collect();
        let Some(t) = ui.get_mut(self.table) else {
            return;
        };
        let found: Vec<u64> = keys
            .iter()
            .copied()
            .filter(|k| t.model().rows.row_of(*k).is_some())
            .collect();
        if found.is_empty() {
            return;
        }
        let first = found.iter().filter_map(|k| t.model().rows.row_of(*k)).min();
        t.select_keys(&found);
        if let Some(r) = first {
            t.scroll_to_row(r);
        }
        if found.len() == keys.len() {
            self.select_after.clear();
        }
    }

    fn listed(&mut self, ui: &mut Ui, error: Option<(std::io::ErrorKind, String)>) {
        self.loaded = true;
        let sort = self.sort;
        let pending = std::mem::take(&mut self.pending);
        let (keys, scroll) = (std::mem::take(&mut self.restore_keys), self.restore_scroll);
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| {
                m.rows.resort(sort);
                for (removed, upserts) in pending {
                    m.rows.apply(&removed, upserts, sort);
                }
            });
            if !keys.is_empty() {
                t.select_keys(&keys);
                t.set_scroll_y(scroll);
            }
        }
        self.try_select_after(ui);
        if let Some((kind, why)) = error {
            let dir = self.cur_dir().map(Path::to_path_buf).unwrap_or_default();
            if kind == std::io::ErrorKind::NotFound
                && let Some(parent) = dir.parent()
            {
                let parent = parent.to_path_buf();
                self.go(ui, Loc::Dir(parent), true);
                self.say(
                    ui,
                    format!(
                        "{} no longer exists; showing its parent folder.",
                        dir.display()
                    ),
                );
                return;
            }
            self.say(
                ui,
                format!(
                    "Cannot read {}: {why}. Choose another folder or check its permissions.",
                    dir.display()
                ),
            );
            return;
        }
        self.update_status(ui);
    }

    // ── commands ────────────────────────────────────────────────────────

    fn command(&mut self, ui: &mut Ui, cmd: &str) {
        // These act on the table's selection: not while the sidebar has the
        // focus (its highlighted place is not a selection of files).
        if matches!(cmd, "copy" | "cut" | "trash" | "delete" | "rename")
            && ui.focused() == Some(self.sidebar.id())
        {
            return;
        }
        match cmd {
            "quit" => self.request_quit(ui),
            "back" => {
                if self.hpos > 0 {
                    self.go_history(ui, self.hpos - 1);
                }
            }
            "forward" => self.go_history(ui, self.hpos + 1),
            "up" => {
                if let Some(parent) = self.cur_dir().and_then(Path::parent) {
                    let from = self.cur_dir().map(Path::to_path_buf);
                    let parent = parent.to_path_buf();
                    self.go(ui, Loc::Dir(parent), true);
                    self.select_after.extend(from);
                }
            }
            "home" => self.go(ui, Loc::Dir(self.env.home.clone()), true),
            "go.trash" => self.go(ui, Loc::Trash, true),
            "location" => self.edit_location(ui),
            "hidden" => self.set_hidden(ui, !self.show_hidden),
            "folders_first" => {
                self.sort.folders_first = !self.sort.folders_first;
                self.resort(ui);
            }
            "refresh" => {
                self.rebuild_places(ui);
                self.reload(ui);
            }
            "select_all" => {
                if let Some(t) = ui.get_mut(self.table) {
                    let keys: Vec<u64> = (0..t.model().rows.len())
                        .filter_map(|r| t.model().rows.get(r).map(Item::key))
                        .collect();
                    t.select_keys(&keys);
                }
                self.update_status(ui);
            }
            "copy" => self.clip_selection(ui, ClipOp::Copy),
            "cut" => self.clip_selection(ui, ClipOp::Cut),
            "paste" => {
                self.paste_into = None;
                self.start_paste(ui);
            }
            "paste.into" => {
                self.paste_into = self.ctx_target.clone();
                self.start_paste(ui);
            }
            "paste.text" => self.pasted(ui),
            "new_folder" => self.new_folder(ui),
            "rename" => self.rename(ui),
            "trash" => self.trash_selection(ui),
            "delete" => self.delete_selection(ui),
            "restore" => self.restore_selection(ui),
            "empty_trash" => self.ask_empty_trash(ui),
            "open" => self.open_selection(ui),
            "terminal" => self.open_terminal(ui, None),
            "terminal.item" => {
                let t = self.ctx_target.clone();
                self.open_terminal(ui, t);
            }
            "properties" => self.properties(ui),
            "bookmark" => self.toggle_bookmark(ui),
            "about" => {
                let id = ui.open_dialog(dialogs::notice(
                    "About Rot Explorer",
                    vec![
                        "Rot Explorer: the file manager of Rot.".into(),
                        "Files you delete go to the Trash (freedesktop.org Trash specification) unless you choose Delete Permanently.".into(),
                    ],
                ));
                self.dialogs.push((id, Pending::Info));
            }
            "sort.asc" | "sort.desc" => {
                self.sort.desc = cmd == "sort.desc";
                self.resort(ui);
            }
            c if c.starts_with("sort.") => {
                if let Ok(i) = c[5..].parse::<usize>() {
                    self.sort.column = i.min(3);
                    self.resort(ui);
                }
            }
            c if c.starts_with("openwith.") => {
                if let Ok(i) = c[9..].parse::<usize>() {
                    self.open_with(ui, i);
                }
            }
            _ => {}
        }
    }

    fn set_hidden(&mut self, ui: &mut Ui, on: bool) {
        self.show_hidden = on;
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|m| {
                m.rows.show_hidden = on;
                m.rows.reindex();
            });
        }
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked("hidden", on);
        }
        self.update_status(ui);
    }

    fn resort(&mut self, ui: &mut Ui) {
        let sort = self.sort;
        let dir = if sort.desc {
            SortDir::Desc
        } else {
            SortDir::Asc
        };
        if let Some(t) = ui.get_mut(self.table) {
            t.set_sort(Some((sort.column, dir)));
            t.update(|m| m.rows.resort(sort));
        }
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked(&format!("sort.{}", sort.column), true);
            m.set_checked(if sort.desc { "sort.desc" } else { "sort.asc" }, true);
            m.set_checked("folders_first", sort.folders_first);
        }
    }

    // ── clipboard ───────────────────────────────────────────────────────

    fn clip_selection(&mut self, ui: &mut Ui, op: ClipOp) {
        if self.in_trash() {
            self.say(
                ui,
                "Items in the Trash can be restored or deleted, not copied.",
            );
            return;
        }
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            return;
        }
        let what = fmt::count(paths.len(), "item", "items");
        self.hs.borrow_mut().job = Some(Job::Clip(clipboard::offer(op, &paths)));
        ui.activate(self.host.id());
        self.say(
            ui,
            match op {
                ClipOp::Copy => format!("Copied {what}."),
                ClipOp::Cut => format!("Cut {what}; paste moves them."),
            },
        );
    }

    fn start_paste(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            self.say(
                ui,
                "Nothing can be pasted into the Trash. Use Delete to trash items.",
            );
            return;
        }
        self.hs.borrow_mut().job = Some(Job::Paste);
        ui.activate(self.host.id());
    }

    fn pasted(&mut self, ui: &mut Ui) {
        let Some(text) = self.hs.borrow_mut().inbox.take() else {
            return;
        };
        let (op, paths) = match clipboard::parse(&text) {
            Some((op, p)) => (op.unwrap_or(ClipOp::Copy), p),
            None => {
                self.say(ui, "The clipboard holds no files.");
                return;
            }
        };
        let dest = self
            .paste_into
            .take()
            .or_else(|| self.cur_dir().map(Path::to_path_buf));
        let Some(dest) = dest else { return };
        let (present, missing): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|p| p.symlink_metadata().is_ok());
        if present.is_empty() {
            self.say(
                ui,
                format!(
                    "{} no longer exist{}.",
                    missing
                        .first()
                        .map_or_else(String::new, |p| p.display().to_string()),
                    if missing.len() == 1 { "s" } else { "" }
                ),
            );
            return;
        }
        match op {
            ClipOp::Copy => self.enqueue(
                ui,
                Task::Copy {
                    srcs: present,
                    dest,
                },
            ),
            ClipOp::Cut => {
                self.enqueue(
                    ui,
                    Task::Move {
                        srcs: present,
                        dest,
                    },
                );
            }
        }
    }

    // ── file commands ───────────────────────────────────────────────────

    fn new_folder(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            self.say(ui, "Folders cannot be created in the Trash.");
            return;
        };
        let mut name = "New Folder".to_string();
        let mut n = 2;
        while dir.join(&name).symlink_metadata().is_ok() {
            name = format!("New Folder {n}");
            n += 1;
        }
        let text: Text = Arc::new(Mutex::new(String::new()));
        let id = ui.open_dialog(dialogs::ask_text(
            "New folder",
            format!("Create a folder in {}.", dir.display()),
            &name,
            text.clone(),
            "Create",
        ));
        self.dialogs.push((id, Pending::NewFolder { dir, text }));
    }

    fn rename(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            self.say(ui, "Restore an item before renaming it.");
            return;
        }
        let sel = self.selected(ui);
        let [it] = sel.as_slice() else {
            self.say(ui, "Select one item to rename.");
            return;
        };
        let text: Text = Arc::new(Mutex::new(String::new()));
        let id = ui.open_dialog(dialogs::ask_text(
            "Rename",
            format!("New name for {}:", it.path.display()),
            &it.name,
            text.clone(),
            "Rename",
        ));
        self.dialogs.push((
            id,
            Pending::Rename {
                from: it.path.clone(),
                text,
            },
        ));
    }

    fn trash_selection(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            self.delete_selection(ui);
            return;
        }
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            return;
        }
        self.enqueue(ui, Task::Trash(paths));
    }

    fn delete_selection(&mut self, ui: &mut Ui) {
        let sel = self.selected(ui);
        if sel.is_empty() {
            return;
        }
        let lines: Vec<String> = sel
            .iter()
            .map(|i| {
                let shown = i
                    .trashed
                    .as_ref()
                    .map_or_else(|| i.path.clone(), |t| t.original.clone());
                if i.is_dir && !i.is_link {
                    format!("Delete {} and everything in it", shown.display())
                } else {
                    format!("Delete {} ({})", shown.display(), fmt::size(i.size))
                }
            })
            .collect();
        let mut paths: Vec<PathBuf> = Vec::new();
        for i in &sel {
            paths.push(i.path.clone());
            if let Some(t) = &i.trashed {
                paths.push(t.info.clone());
            }
        }
        let n = sel.len();
        self.confirm(
            ui,
            "Delete permanently",
            format!(
                "Permanently delete {}? This cannot be undone.",
                fmt::count(n, "item", "items")
            ),
            format!("Delete {}", fmt::count(n, "item", "items")),
            lines,
            Pending::Delete(paths),
        );
    }

    fn confirm(
        &mut self,
        ui: &mut Ui,
        title: &str,
        summary: String,
        action: String,
        lines: Vec<String>,
        p: Pending,
    ) {
        let mut d = MessageDialog::confirm(title, summary, action);
        let more = lines.len().saturating_sub(SHORT_LIST);
        for l in lines.into_iter().take(SHORT_LIST) {
            d = d.change(l);
        }
        if more > 0 {
            d = d.change(format!("and {more} more"));
        }
        let id = ui.open_dialog(d.spec());
        self.dialogs.push((id, p));
    }

    fn ask_empty_trash(&mut self, ui: &mut Ui) {
        if !self.in_trash() {
            self.command(ui, "go.trash");
            return;
        }
        let n = ui.get(self.table).map_or(0, |t| t.model().rows.all.len());
        if n == 0 {
            self.say(ui, "The Trash is already empty.");
            return;
        }
        self.confirm(
            ui,
            "Empty Trash",
            format!(
                "Permanently delete all {} in the Trash? This cannot be undone.",
                fmt::count(n, "item", "items")
            ),
            "Empty Trash".into(),
            vec![format!(
                "Delete {} and their records",
                fmt::count(n, "trashed item", "trashed items")
            )],
            Pending::EmptyTrash,
        );
    }

    fn restore_selection(&mut self, ui: &mut Ui) {
        if !self.in_trash() {
            return;
        }
        let items: Vec<Restore> = self
            .selected(ui)
            .into_iter()
            .filter_map(|i| {
                i.trashed.map(|t| Restore {
                    stored: i.path,
                    info: t.info,
                    original: t.original,
                })
            })
            .collect();
        if items.is_empty() {
            self.say(ui, "Select the items to restore.");
            return;
        }
        self.enqueue(ui, Task::Restore(items));
    }

    // ── opening ─────────────────────────────────────────────────────────

    fn open_selection(&mut self, ui: &mut Ui) {
        let sel = self.selected(ui);
        self.open_items(ui, sel);
    }

    fn open_items(&mut self, ui: &mut Ui, items: Vec<Item>) {
        if self.in_trash() {
            self.say(ui, "Restore an item from the Trash to open it.");
            return;
        }
        if let [it] = items.as_slice()
            && it.is_dir
        {
            self.go(ui, Loc::Dir(it.path.clone()), true);
            return;
        }
        let files: Vec<(PathBuf, String)> = items
            .into_iter()
            .filter(|i| !i.is_dir)
            .map(|i| (i.path, i.mime.to_string()))
            .collect();
        if files.is_empty() {
            return;
        }
        let Some(w) = self.waker.clone() else { return };
        let (apps, db) = (self.apps.clone(), self.db.clone());
        std::thread::spawn(move || {
            let apps = apps.unwrap_or_else(|| Arc::new(rot_desktop::load_apps()));
            let files: Vec<(PathBuf, String)> = files
                .into_iter()
                .map(|(p, m)| {
                    if m == crate::mime::OCTET {
                        let t = db.type_of_path(&p, false).to_string();
                        (p, t)
                    } else {
                        (p, m)
                    }
                })
                .collect();
            let assoc = rot_desktop::mime::Associations::load();
            let errors = rot_desktop::launch::open_files(&db, &assoc, &apps, &files);
            if !errors.is_empty() {
                w.send(Msg::Note(errors.join("; ")));
            }
        });
    }

    fn open_with(&mut self, ui: &mut Ui, i: usize) {
        let Some(entry) = self.ctx_apps.get(i).cloned() else {
            return;
        };
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            return;
        }
        match rot_desktop::launch::launch_entry(&entry, &paths) {
            Ok(()) => {}
            Err(e) => self.say(ui, format!("{e:#}")),
        }
    }

    fn open_terminal(&mut self, ui: &mut Ui, dir: Option<PathBuf>) {
        let Some(dir) = dir.or_else(|| self.cur_dir().map(Path::to_path_buf)) else {
            self.say(
                ui,
                "Open a folder first: the Trash has no place to run a terminal in.",
            );
            return;
        };
        if let Err(e) = rot_desktop::launch::terminal_in(&dir) {
            self.say(ui, format!("{e:#}"));
        }
    }

    // ── bookmarks ───────────────────────────────────────────────────────

    fn toggle_bookmark(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            return;
        };
        let text = std::fs::read_to_string(places::bookmarks_path(&self.env.config_home))
            .unwrap_or_default();
        let has = places::parse_bookmarks(&text).iter().any(|b| b.path == dir);
        let new = places::edit_bookmarks(&text, &dir, !has);
        match places::write_bookmarks(&self.env.config_home, &new) {
            Ok(()) => {
                self.rebuild_places(ui);
                self.say(
                    ui,
                    if has {
                        format!("Removed the bookmark for {}.", dir.display())
                    } else {
                        format!("Bookmarked {}.", dir.display())
                    },
                );
            }
            Err(e) => self.say(ui, format!("Cannot write the bookmarks file: {e:#}")),
        }
    }

    // ── properties ──────────────────────────────────────────────────────

    fn properties(&mut self, ui: &mut Ui) {
        let mut paths = self.selected_paths(ui);
        if self.in_trash() && paths.is_empty() {
            return;
        }
        if paths.is_empty() {
            match self.cur_dir() {
                Some(d) => paths.push(d.to_path_buf()),
                None => return,
            }
        }
        let needs_totals = paths.len() > 1
            || paths
                .first()
                .is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.is_dir()));
        let cancel = Arc::new(AtomicBool::new(false));
        self.next_id += 1;
        let token = self.next_id;
        let title = props_title(&paths);
        let values = dialogs::Values::default();
        let first = match self.waker {
            Some(_) => vec![("Status".to_string(), "Reading…".to_string())],
            None => props_rows(&paths, &self.db, None),
        };
        let id = ui.open_dialog(dialogs::properties(&title, first, &values));
        self.dialogs.push((
            id,
            Pending::Props {
                token,
                cancel: cancel.clone(),
                values,
            },
        ));
        if let Some(w) = self.waker.clone() {
            let db = self.db.clone();
            std::thread::spawn(move || {
                let rows = props_rows(&paths, &db, None);
                if cancel.load(Ordering::Relaxed) || !w.send(Msg::Props { token, rows }) {
                    return;
                }
                if !needs_totals {
                    return;
                }
                let mut t = Totals::default();
                for p in &paths {
                    let one = crate::ops::totals(p, &|| cancel.load(Ordering::Relaxed));
                    t.files += one.files;
                    t.folders += one.folders;
                    t.bytes += one.bytes;
                    t.unreadable += one.unreadable;
                }
                if !cancel.load(Ordering::Relaxed) {
                    let rows = props_rows(&paths, &db, Some(&t));
                    w.send(Msg::Props { token, rows });
                }
            });
        }
    }

    // ── context menus ───────────────────────────────────────────────────

    fn context_menu(&mut self, ui: &mut Ui, key: Option<u64>) -> Menu {
        let sel = self.selected(ui);
        let trash = self.in_trash();
        self.ctx_target = None;
        self.ctx_apps.clear();
        let mut v: Vec<MenuItem> = Vec::new();
        if key.is_none() || sel.is_empty() {
            if trash {
                v.push(MenuItem::new("&Empty Trash…", "empty_trash"));
                v.push(MenuItem::separator());
            } else {
                v.push(MenuItem::new("New &Folder", "new_folder"));
                v.push(MenuItem::new("&Paste", "paste"));
                v.push(MenuItem::separator());
                v.push(MenuItem::new("Open &Terminal Here", "terminal"));
                v.push(MenuItem::separator());
                v.push(MenuItem::new("Select &All", "select_all"));
            }
            v.push(MenuItem::new("&Refresh", "refresh"));
            if !trash {
                v.push(MenuItem::separator());
                v.push(MenuItem::new("P&roperties", "properties"));
            }
            return Menu::new(v);
        }
        if trash {
            v.push(MenuItem::new("&Restore", "restore"));
            v.push(MenuItem::new("&Delete Permanently…", "delete"));
            v.push(MenuItem::separator());
            v.push(MenuItem::new("P&roperties", "properties"));
            return Menu::new(v);
        }
        let single = (sel.len() == 1).then(|| sel[0].clone());
        v.push(MenuItem::new("&Open", "open"));
        if let Some(it) = &single
            && !it.is_dir
        {
            let apps: Vec<AppEntry> = self
                .apps
                .as_ref()
                .map(|a| {
                    let assoc = rot_desktop::mime::Associations::load();
                    rot_desktop::mime::candidates(&self.db, &assoc, a, &it.mime)
                        .into_iter()
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if !apps.is_empty() {
                let items: Vec<MenuItem> = apps
                    .iter()
                    .enumerate()
                    .map(|(i, e)| MenuItem::new(e.name.replace('&', "&&"), format!("openwith.{i}")))
                    .collect();
                v.push(MenuItem::submenu("Open &With", Menu::new(items)));
            }
            self.ctx_apps = apps;
        }
        if let Some(it) = &single
            && it.is_dir
        {
            self.ctx_target = Some(it.path.clone());
            v.push(MenuItem::new("Open &Terminal Here", "terminal.item"));
        }
        v.push(MenuItem::separator());
        v.push(MenuItem::new("Cu&t", "cut"));
        v.push(MenuItem::new("&Copy", "copy"));
        if single.as_ref().is_some_and(|i| i.is_dir) {
            v.push(MenuItem::new("&Paste Into Folder", "paste.into"));
        }
        v.push(MenuItem::separator());
        if single.is_some() {
            v.push(MenuItem::new("&Rename…", "rename"));
        }
        v.push(MenuItem::new("Move to &Trash", "trash"));
        v.push(MenuItem::new("&Delete Permanently…", "delete"));
        v.push(MenuItem::separator());
        v.push(MenuItem::new("P&roperties", "properties"));
        Menu::new(v)
    }

    // ── operations ──────────────────────────────────────────────────────

    fn enqueue(&mut self, ui: &mut Ui, task: Task) {
        if self.running.is_some() {
            self.queue.push_back(task);
            let n = self.queue.len();
            self.say(ui, format!("Queued ({n} waiting)."));
        } else {
            self.spawn_task(ui, task);
        }
    }

    fn spawn_task(&mut self, ui: &mut Ui, task: Task) {
        let Some(w) = self.waker.clone() else { return };
        self.next_id += 1;
        let id = self.next_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Answer>();
        self.running = Some(Running {
            id,
            cancel: cancel.clone(),
            reply: tx,
        });
        self.show_op(ui, task.verb());
        let home = self.trash_dir();
        let (uid, hm) = (self.env.uid, self.env.home.clone());
        std::thread::spawn(move || {
            let verb = task.verb();
            let c1 = cancel.clone();
            let cancelled = move || c1.load(Ordering::Relaxed);
            let w1 = w.clone();
            let mut progress = move |p: &Progress| {
                w1.send(Msg::Progress { id, p: p.clone() });
            };
            let (w2, c2) = (w.clone(), cancel.clone());
            let mut ask = move |c: &Conflict| -> Answer {
                w2.send(Msg::Conflict { id, c: c.clone() });
                let stop = Answer {
                    res: Resolution::Cancel,
                    all: true,
                };
                loop {
                    match rx.recv_timeout(Duration::from_millis(150)) {
                        Ok(a) => return a,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if c2.load(Ordering::Relaxed) {
                                return stop;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return stop,
                    }
                }
            };
            let e = Engine::new(verb, &cancelled, &mut progress, &mut ask);
            let out = match task {
                Task::Copy { srcs, dest } => e.copy(&srcs, &dest),
                Task::Move { srcs, dest } => e.move_to(&srcs, &dest),
                Task::Trash(p) => e.trash(&p, &home, uid),
                Task::Delete(p) => e.delete(&p),
                Task::Restore(items) => e.restore(&items),
                Task::EmptyTrash => {
                    let mounts: Vec<PathBuf> = places::read_mounts(&hm)
                        .into_iter()
                        .map(|m| m.mountpoint)
                        .collect();
                    e.empty_trash(&trash::roots(&home, &mounts, uid))
                }
                Task::Rename { from, to } => e.rename(&from, &to),
                Task::Mkdir(p) => e.make_dir(&p),
            };
            w.send(Msg::Done { id, verb, out });
        });
    }

    fn show_op(&mut self, ui: &mut Ui, text: &str) {
        self.clear_op(ui);
        self.op_label = Some(ui.add(
            self.ops_holder,
            Label::new(format!("{text}…")),
            Layout::default(),
        ));
        self.cancel_btn = Some(ui.add(self.ops_holder, Button::new("Cancel"), Layout::default()));
    }

    fn clear_op(&mut self, ui: &mut Ui) {
        for c in ui.children(self.ops_holder).to_vec() {
            ui.remove(c);
        }
        self.op_label = None;
        self.cancel_btn = None;
    }

    fn set_op_text(&mut self, ui: &mut Ui, text: String) {
        if let Some(l) = self.op_label.and_then(|l| ui.get_mut(l)) {
            l.set_text(text);
        }
    }

    fn progress_text(p: &Progress) -> String {
        let mut s = format!(
            "{}: {} of {}",
            p.verb,
            p.done_items.min(p.total_items),
            p.total_items
        );
        if p.total_bytes > 0 && matches!(p.verb, "Copying" | "Moving" | "Moving to Trash") {
            s.push_str(&format!(
                " ({} of {})",
                fmt::size(p.done_bytes.min(p.total_bytes)),
                fmt::size(p.total_bytes)
            ));
        }
        if !p.current.is_empty() {
            s.push_str(&format!(" – {}", p.current));
        }
        s
    }

    fn done(&mut self, ui: &mut Ui, id: u64, verb: &'static str, out: Outcome) {
        if self.running.as_ref().is_none_or(|r| r.id != id) {
            return;
        }
        self.running = None;
        // A conflict dialog still open for this operation is moot.
        let stale: Vec<DialogId> = self
            .dialogs
            .iter()
            .filter(|(_, p)| matches!(p, Pending::Conflict { op } if *op == id))
            .map(|(d, _)| *d)
            .collect();
        for d in stale {
            ui.close_dialog(d);
            self.dialogs.retain(|(x, _)| *x != d);
        }
        self.clear_op(ui);
        let past = match verb {
            "Copying" => "Copied",
            "Moving" => "Moved",
            "Moving to Trash" => "Moved to Trash:",
            "Restoring" => "Restored",
            "Renaming" => "Renamed",
            "Creating folder" => "Created",
            _ => "Deleted",
        };
        let mut msg = format!("{past} {}.", fmt::count(out.done as usize, "item", "items"));
        if out.skipped > 0 {
            msg.push_str(&format!(" Skipped {}.", out.skipped));
        }
        if out.cancelled {
            msg = format!(
                "Cancelled. {past} {} before stopping.",
                fmt::count(out.done as usize, "item", "items")
            );
        }
        if !out.errors.is_empty() {
            msg.push_str(&format!(" {} failed.", out.errors.len()));
        }
        // Select what was just created or pasted if it is in this folder.
        if let Some(dir) = self.cur_dir() {
            let here: Vec<PathBuf> = out
                .created
                .iter()
                .filter(|p| p.parent() == Some(dir))
                .cloned()
                .collect();
            if !here.is_empty() {
                self.select_after = here;
                self.try_select_after(ui);
            }
        }
        self.say(ui, msg);
        if !out.errors.is_empty() {
            let mut lines = vec![format!(
                "{} could not be completed:",
                fmt::count(out.errors.len(), "item", "items")
            )];
            lines.extend(out.errors.iter().take(SHORT_LIST).cloned());
            if out.errors.len() > SHORT_LIST {
                lines.push(format!("and {} more", out.errors.len() - SHORT_LIST));
            }
            let d = ui.open_dialog(dialogs::notice(&format!("{verb} failed"), lines));
            self.dialogs.push((d, Pending::Info));
        }
        if let Some(next) = self.queue.pop_front() {
            self.spawn_task(ui, next);
        } else if self.quitting {
            ui.quit();
        }
    }

    /// Quit, after asking when operations are running or queued: leaving
    /// would otherwise kill a copy half way and leave its temporary files.
    fn request_quit(&mut self, ui: &mut Ui) {
        let n = self.queue.len() + usize::from(self.running.is_some());
        if n == 0 {
            ui.quit();
            return;
        }
        if self.dialogs.iter().any(|(_, p)| matches!(p, Pending::Quit)) {
            return;
        }
        self.confirm(
            ui,
            "Quit",
            format!(
                "{} running. Quit anyway?",
                fmt::count(n, "operation is", "operations are")
            ),
            "Quit".into(),
            vec!["Cancel the running operations and remove their unfinished files".into()],
            Pending::Quit,
        );
    }

    /// Cancel everything, answer a waiting conflict question, and leave once
    /// the worker has cleaned up.
    fn quit_now(&mut self, ui: &mut Ui) {
        self.quitting = true;
        self.cancel_ops(ui);
        if let Some(r) = &self.running {
            let _ = r.reply.send(Answer {
                res: Resolution::Cancel,
                all: true,
            });
        }
        if self.running.is_none() {
            ui.quit();
        }
    }

    fn cancel_ops(&mut self, ui: &mut Ui) {
        self.queue.clear();
        if let Some(r) = &self.running {
            r.cancel.store(true, Ordering::Relaxed);
            self.say(ui, "Cancelling…");
        }
    }

    // ── dialogs ─────────────────────────────────────────────────────────

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, button: Option<u32>) {
        let Some(i) = self.dialogs.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, p) = self.dialogs.remove(i);
        match p {
            Pending::Info => {}
            Pending::Conflict { op } => {
                let (res, all) = dialogs::answer(button);
                if let Some(r) = self.running.as_ref().filter(|r| r.id == op) {
                    let _ = r.reply.send(Answer { res, all });
                }
            }
            Pending::Rename { from, text } => {
                if button != Some(dialogs::OK) {
                    return;
                }
                let name = text.lock().map(|s| s.clone()).unwrap_or_default();
                if let Err(why) = valid_name(&name) {
                    self.say(ui, format!("Not renamed: {why} Choose another name."));
                    return;
                }
                let Some(to) = rename_target(&from, &name) else {
                    return;
                };
                self.enqueue(ui, Task::Rename { from, to });
            }
            Pending::NewFolder { dir, text } => {
                if button != Some(dialogs::OK) {
                    return;
                }
                let name = text.lock().map(|s| s.clone()).unwrap_or_default();
                if let Err(why) = valid_name(&name) {
                    self.say(
                        ui,
                        format!("Folder not created: {why} Choose another name."),
                    );
                    return;
                }
                self.enqueue(ui, Task::Mkdir(dir.join(name)));
            }
            Pending::Delete(paths) => {
                if button == Some(MESSAGE_CONFIRM) {
                    self.enqueue(ui, Task::Delete(paths));
                }
            }
            Pending::Quit => {
                if button == Some(MESSAGE_CONFIRM) {
                    self.quit_now(ui);
                }
            }
            Pending::EmptyTrash => {
                if button == Some(MESSAGE_CONFIRM) {
                    self.enqueue(ui, Task::EmptyTrash);
                }
            }
            Pending::Props { cancel, .. } => cancel.store(true, Ordering::Relaxed),
        }
    }

    fn props_arrived(&mut self, ui: &mut Ui, token: u64, rows: Vec<(String, String)>) {
        let Some(i) = self
            .dialogs
            .iter()
            .position(|(_, p)| matches!(p, Pending::Props { token: t, .. } if *t == token))
        else {
            return;
        };
        let (id, Pending::Props { values, .. }) = &self.dialogs[i] else {
            return;
        };
        dialogs::update_properties(ui, *id, values, rows);
    }

    // ── table events ────────────────────────────────────────────────────

    fn activated(&mut self, ui: &mut Ui, row: usize) {
        let Some(t) = ui.get(self.table) else { return };
        let Some(it) = t.model().rows.get(row).cloned() else {
            return;
        };
        let sel = self.selected(ui);
        if sel.len() > 1 && sel.iter().any(|s| s.path == it.path) {
            self.open_items(ui, sel);
        } else {
            self.open_items(ui, vec![it]);
        }
    }

    fn sort_requested(&mut self, ui: &mut Ui, col: usize, dir: SortDir) {
        self.sort.column = col;
        self.sort.desc = dir == SortDir::Desc;
        self.resort(ui);
    }
}

impl App for Explorer {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        watch_mounts(waker.clone());
        let w = waker.clone();
        std::thread::spawn(move || {
            w.send(Msg::Apps(Arc::new(rot_desktop::load_apps())));
        });
        self.waker = Some(waker);
        self.load(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let Ok(msg) = msg.downcast::<Msg>() else {
            return;
        };
        match *msg {
            Msg::Chunk { rev, items } => {
                if rev != self.rev {
                    return;
                }
                if let Some(t) = ui.get_mut(self.table) {
                    t.update(|m| {
                        m.rows.all.extend(items);
                        m.rows.reindex();
                    });
                }
                self.update_status(ui);
            }
            Msg::Listed { rev, error, space } => {
                if rev != self.rev {
                    return;
                }
                self.set_space(ui, space);
                self.listed(ui, error);
            }
            Msg::Changes {
                rev,
                removed,
                upserts,
                space,
            } => {
                if rev != self.rev {
                    return;
                }
                self.set_space(ui, space);
                if self.loaded {
                    self.apply_changes(ui, &removed, upserts);
                } else {
                    self.pending.push((removed, upserts));
                }
            }
            Msg::Relist { rev } => {
                if rev == self.rev {
                    self.reload(ui);
                }
            }
            Msg::Apps(a) => self.apps = Some(a),
            Msg::Mounts => self.rebuild_places(ui),
            Msg::Progress { id, p } => {
                if self.running.as_ref().is_some_and(|r| r.id == id) {
                    self.set_op_text(ui, Self::progress_text(&p));
                }
            }
            Msg::Conflict { id, c } => {
                if self.running.as_ref().is_some_and(|r| r.id == id) {
                    let d = ui.open_dialog(dialogs::conflict(&c));
                    self.dialogs.push((d, Pending::Conflict { op: id }));
                }
            }
            Msg::Done { id, verb, out } => self.done(ui, id, verb, out),
            Msg::Props { token, rows } => self.props_arrived(ui, token, rows),
            Msg::Note(n) => self.say(ui, n),
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.request_quit(ui),
            Event::Cancel => {
                if self.loc_edit.is_some() {
                    self.end_location_edit(ui);
                }
            }
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, b) => self.dialog_closed(ui, id, b),
            Event::Activated(w, row) if w == self.table.id() => self.activated(ui, row),
            Event::SelectionChanged(w, i) => {
                if w == self.table.id() {
                    self.note = None;
                    self.update_status(ui);
                } else if w == self.sidebar.id()
                    && let Some(p) = self.places.get(i)
                {
                    let loc = p.loc.clone();
                    if loc != self.loc {
                        self.go(ui, loc, true);
                    }
                }
            }
            Event::SortRequested(w, c, d) if w == self.table.id() => self.sort_requested(ui, c, d),
            Event::RowContext { table, key, x, y } if table == self.table.id() => {
                if key.is_none()
                    && let Some(t) = ui.get_mut(self.table)
                {
                    t.clear_selection();
                }
                let menu = self.context_menu(ui, key);
                self.hs.borrow_mut().job = Some(Job::Menu(menu, x, y));
                ui.activate(self.host.id());
            }
            Event::Clicked(w) => {
                if w == self.back.id() {
                    self.command(ui, "back");
                } else if w == self.fwd.id() {
                    self.command(ui, "forward");
                } else if w == self.up.id() {
                    self.command(ui, "up");
                } else if self.cancel_btn.is_some_and(|b| b.id() == w) {
                    self.cancel_ops(ui);
                } else if let Some((_, p)) = self.crumb_btns.iter().find(|(b, _)| b.id() == w) {
                    let p = p.clone();
                    self.go(ui, Loc::Dir(p), true);
                }
            }
            Event::Submitted(w) if self.loc_edit.is_some_and(|l| l.id() == w) => {
                let text = self
                    .loc_edit
                    .and_then(|l| ui.get(l))
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
                let cwd = self
                    .cur_dir()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.env.home.clone());
                match parse_location(&text, &cwd, &self.env.home) {
                    Some(Loc::Dir(p)) if !p.is_dir() => {
                        self.end_location_edit(ui);
                        if p.exists() {
                            let parent = p
                                .parent()
                                .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                            self.go(ui, Loc::Dir(parent), true);
                            self.select_after.push(p);
                        } else {
                            self.say(
                                ui,
                                format!("{} does not exist. Check the spelling or choose a folder in the sidebar.", p.display()),
                            );
                        }
                    }
                    Some(loc) => {
                        self.end_location_edit(ui);
                        if loc != self.loc {
                            self.go(ui, loc, true);
                        }
                    }
                    None => self.end_location_edit(ui),
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_parse_paths_uris_and_trash() {
        let home = Path::new("/home/me");
        let cwd = Path::new("/srv/data");
        let p = |s: &str| parse_location(s, cwd, home);
        assert_eq!(p("~"), Some(Loc::Dir("/home/me".into())));
        assert_eq!(p("~/src"), Some(Loc::Dir("/home/me/src".into())));
        assert_eq!(p("/etc/../usr/./lib"), Some(Loc::Dir("/usr/lib".into())));
        assert_eq!(p("sub"), Some(Loc::Dir("/srv/data/sub".into())));
        assert_eq!(p("../x"), Some(Loc::Dir("/srv/x".into())));
        assert_eq!(p("file:///tmp/a%20b"), Some(Loc::Dir("/tmp/a b".into())));
        assert_eq!(p("trash:///"), Some(Loc::Trash));
        assert_eq!(p("  "), None);
        assert_eq!(p("/.."), Some(Loc::Dir("/".into())));
    }

    #[test]
    fn breadcrumbs_fold_long_paths() {
        let c = crumbs(Path::new("/home/me/src"), 6);
        let labels: Vec<_> = c.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["/", "home", "me", "src"]);
        assert_eq!(c[3].1, Path::new("/home/me/src"));
        let long = crumbs(Path::new("/a/b/c/d/e/f/g"), 4);
        let labels: Vec<_> = long.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["…", "e", "f", "g"]);
        assert_eq!(long[0].1, Path::new("/a/b/c/d"));
        assert_eq!(crumbs(Path::new("/"), 6).len(), 1);
    }

    use crate::model::testutil::Tmp;
    use rot_ui::theme::builtin_tokens;

    fn app(t: &Tmp) -> (Ui, Explorer) {
        let home = t.dir("home");
        let env = Env {
            config_home: t.dir("home/.config"),
            data_home: t.dir("home/.local/share"),
            uid: 1000,
            home: home.clone(),
        };
        let mut ui = Ui::new(&builtin_tokens());
        let e = Explorer::build_in(
            &mut ui,
            Config::default(),
            Some(home.as_os_str()),
            env,
            MimeDb::from_globs("50:text/plain:*.txt\n"),
        );
        (ui, e)
    }

    /// What a worker would send for the folder shown.
    fn feed(ui: &mut Ui, e: &mut Explorer) {
        let dir = e.cur_dir().unwrap().to_path_buf();
        let mut items = Vec::new();
        crate::model::list_dir(&dir, &e.db, &|| false, |c| items.extend(c)).unwrap();
        let rev = e.rev;
        e.message(ui, Box::new(Msg::Chunk { rev, items }));
        e.message(
            ui,
            Box::new(Msg::Listed {
                rev,
                error: None,
                space: Some((1 << 30, 4 << 30)),
            }),
        );
    }

    fn rows(ui: &Ui, e: &Explorer) -> Vec<String> {
        let t = ui.get(e.table).unwrap();
        (0..t.model().rows.len())
            .map(|i| t.model().rows.get(i).unwrap().name.clone())
            .collect()
    }

    fn label(ui: &Ui, id: Id<Label>) -> String {
        ui.get(id).unwrap().text().to_string()
    }

    #[test]
    fn a_listing_fills_the_table_and_the_status_line() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/b.txt", "12345");
        t.file("home/a.txt", "1");
        t.file("home/.hidden", "");
        t.dir("home/zdir");
        feed(&mut ui, &mut e);
        assert_eq!(rows(&ui, &e), ["zdir", "a.txt", "b.txt"]);
        assert_eq!(label(&ui, e.status), "3 items, 3 hidden");
        assert_eq!(label(&ui, e.space), "1.0 GiB free of 4.0 GiB");
        e.command(&mut ui, "hidden");
        assert_eq!(
            rows(&ui, &e),
            [".config", ".local", "zdir", ".hidden", "a.txt", "b.txt"]
        );
        // Selecting two files shows their combined size.
        let keys: Vec<u64> = ["a.txt", "b.txt"]
            .iter()
            .map(|n| key_of(&t.path().join("home").join(n)))
            .collect();
        ui.get_mut(e.table).unwrap().select_keys(&keys);
        e.update_status(&mut ui);
        assert_eq!(label(&ui, e.status), "2 selected (6 B)");
    }

    #[test]
    fn stale_results_are_ignored_and_changes_before_the_end_wait() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/a.txt", "1");
        let old = e.rev;
        e.rev += 1;
        e.message(
            &mut ui,
            Box::new(Msg::Chunk {
                rev: old,
                items: Vec::new(),
            }),
        );
        assert!(rows(&ui, &e).is_empty());
        // A change that arrives while still listing is applied after it.
        let extra = t.file("home/new.txt", "x");
        let it = Item::stat(&extra, &e.db).unwrap();
        let rev = e.rev;
        e.message(
            &mut ui,
            Box::new(Msg::Changes {
                rev,
                removed: vec![],
                upserts: vec![it],
                space: None,
            }),
        );
        assert!(rows(&ui, &e).is_empty());
        feed(&mut ui, &mut e);
        assert_eq!(rows(&ui, &e), ["a.txt", "new.txt"]);
        // A removal batch.
        e.message(
            &mut ui,
            Box::new(Msg::Changes {
                rev,
                removed: vec![t.path().join("home/a.txt")],
                upserts: vec![],
                space: None,
            }),
        );
        assert_eq!(rows(&ui, &e), ["new.txt"]);
    }

    #[test]
    fn delete_names_the_items_and_waits_for_confirmation() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/a.txt", "1");
        t.dir("home/d");
        feed(&mut ui, &mut e);
        ui.get_mut(e.table).unwrap().select_row(0);
        e.command(&mut ui, "delete");
        assert_eq!(e.dialogs.len(), 1);
        let Pending::Delete(p) = &e.dialogs[0].1 else {
            panic!("a confirmation was expected");
        };
        assert_eq!(p, &vec![t.path().join("home/d")]);
        // Cancelling leaves nothing queued.
        let id = e.dialogs[0].0;
        e.dialog_closed(&mut ui, id, Some(dialogs::CANCEL));
        assert!(e.queue.is_empty() && e.running.is_none());
        assert!(t.path().join("home/d").exists());
    }

    #[test]
    fn sorting_a_header_resorts_and_keeps_folders_first() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/small", "1");
        t.file("home/big", "123456");
        t.dir("home/d");
        feed(&mut ui, &mut e);
        e.event(
            &mut ui,
            Event::SortRequested(e.table.id(), 1, SortDir::Desc),
        );
        assert_eq!(rows(&ui, &e), ["d", "big", "small"]);
    }

    #[test]
    fn the_context_menu_follows_the_selection() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/a.txt", "1");
        t.dir("home/d");
        feed(&mut ui, &mut e);
        let commands = |m: &Menu| -> Vec<String> {
            let mut v = Vec::new();
            let mut i = 0;
            while let Some(it) = m.item(&[i]) {
                v.push(it.command.clone());
                i += 1;
            }
            v
        };
        let empty = e.context_menu(&mut ui, None);
        assert!(commands(&empty).contains(&"new_folder".to_string()));
        ui.get_mut(e.table).unwrap().select_row(0);
        let folder = e.context_menu(&mut ui, Some(0));
        let c = commands(&folder);
        assert!(c.contains(&"paste.into".to_string()));
        assert!(c.contains(&"terminal.item".to_string()));
        assert_eq!(e.ctx_target, Some(t.path().join("home/d")));
        ui.get_mut(e.table).unwrap().select_row(1);
        let file = e.context_menu(&mut ui, Some(1));
        assert!(!commands(&file).contains(&"paste.into".to_string()));
    }

    #[test]
    fn typed_locations_navigate_and_history_works() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        let sub = t.dir("home/sub");
        e.go(&mut ui, Loc::Dir(sub.clone()), true);
        assert_eq!(e.loc, Loc::Dir(sub));
        e.command(&mut ui, "up");
        assert_eq!(e.loc, Loc::Dir(t.path().join("home")));
        e.command(&mut ui, "back");
        assert_eq!(e.hpos, 1);
        assert!(matches!(&e.loc, Loc::Dir(p) if p.ends_with("sub")));
        e.command(&mut ui, "go.trash");
        assert!(e.in_trash());
        assert!(e.table_trash);
    }
    #[test]
    fn renaming_to_the_shown_lossy_name_changes_nothing() {
        use std::os::unix::ffi::OsStringExt;
        let from = PathBuf::from(std::ffi::OsString::from_vec(b"/d/a\xffb".to_vec()));
        assert_eq!(rename_target(&from, "a\u{fffd}b"), None);
        assert_eq!(rename_target(&from, "c"), Some(PathBuf::from("/d/c")));
    }
    #[test]
    fn quitting_during_an_operation_asks_and_cancels_it() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        feed(&mut ui, &mut e);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        e.running = Some(Running {
            id: 7,
            cancel: cancel.clone(),
            reply: tx,
        });
        e.command(&mut ui, "quit");
        assert!(matches!(e.dialogs.last(), Some((_, Pending::Quit))));
        assert!(
            !cancel.load(Ordering::Relaxed),
            "nothing is cancelled before the answer"
        );
        // Declining keeps everything running.
        let id = e.dialogs[0].0;
        e.dialog_closed(&mut ui, id, Some(dialogs::CANCEL));
        assert!(!cancel.load(Ordering::Relaxed) && !e.quitting);
        e.event(&mut ui, Event::CloseRequested);
        let id = e.dialogs[0].0;
        e.dialog_closed(&mut ui, id, Some(MESSAGE_CONFIRM));
        assert!(cancel.load(Ordering::Relaxed) && e.quitting);
        assert_eq!(rx.try_recv().unwrap().res, Resolution::Cancel);
    }

    #[test]
    fn selection_commands_ignore_the_sidebar_focus() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/a.txt", "1");
        feed(&mut ui, &mut e);
        ui.get_mut(e.table).unwrap().select_row(0);
        ui.set_focus(Some(e.sidebar.id()));
        e.command(&mut ui, "delete");
        assert!(
            e.dialogs.is_empty(),
            "no confirmation for the table's selection"
        );
        ui.set_focus(Some(e.table.id()));
        e.command(&mut ui, "delete");
        assert_eq!(e.dialogs.len(), 1);
    }
}
