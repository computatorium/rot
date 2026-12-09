//! The window: standard menu bar, toolbar with breadcrumbs and a name
//! filter, places sidebar, the folder as a details table or an icon grid
//! over one shared model, and a status bar. Listing, live updates and file
//! operations run on worker jobs and reach the UI as messages (`Msg`)
//! through the Waker.
//!
//! ROT-GAP(explorer-views): thumbnails of images and documents (icons come
//! from the theme by file type; rot-ui has image loading but no thumbnail
//! cache).
//! ROT-GAP(explorer-archives): browsing and extracting/creating archives.
//! ROT-GAP(explorer-storage): disk usage view and partitions (rot-storage).
//! ROT-GAP(explorer-panes): tabs and split or dual pane (rot-ui containers).
//! ROT-GAP(explorer-search): search in the folder tree and by content (the
//! name filter narrows the folder shown).
//! ROT-GAP(explorer-mounting): mounting, unmounting and ejecting unmounted
//! devices (udisks2); only mounted filesystems are listed.
//! ROT-GAP(ui-dnd): dragging items to folders or other windows.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use rot_core::fmt;
use rot_desktop::Entry as AppEntry;
use rot_ui::{
    Align, App, Breadcrumbs, Cell, Column, ColumnWidth, Container, DialogId, DialogResult, Event,
    IconGrid, Id, Key, KeyPress, Layout, List, ListRow, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem,
    MenuSpec, Message, MessageDialog, ProgressState, SearchField, Separator, SortDir, Space,
    StatusBar, Table, TableModel, TextInput, Tone, ToolItem, Toolbar, Ui, Waker,
};

use crate::clipboard::{self, ClipOp};
use crate::config::{self, Config};
use crate::dialogs;
use crate::mime::MimeDb;
use crate::model::{Item, Rows, SortSpec, key_of, valid_name};
use crate::ops::{Answer, Conflict, Engine, Outcome, Progress, Resolution, Restore, Totals};
use crate::places::{self, Bookmark, Mount};
use crate::props;
use crate::watch::{self, Watcher};
use rot_desktop::trash::{self, TrashDir};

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

/// The breadcrumb segments of `p`: "/" and each folder, with the path each
/// one leads to.
fn crumbs(p: &Path) -> (Vec<String>, Vec<PathBuf>) {
    let mut labels = vec!["/".to_string()];
    let mut acc = PathBuf::from("/");
    let mut paths = vec![acc.clone()];
    for c in p.components() {
        if let std::path::Component::Normal(n) = c {
            acc.push(n);
            labels.push(n.to_string_lossy().into_owned());
            paths.push(acc.clone());
        }
    }
    (labels, paths)
}

/// The sidebar icon of a well-known folder.
fn place_icon(label: &str) -> &'static str {
    match label {
        "Desktop" => "user-desktop",
        "Documents" => "folder-documents",
        "Downloads" => "folder-download",
        "Music" => "folder-music",
        "Pictures" => "folder-pictures",
        "Videos" => "folder-videos",
        _ => "folder",
    }
}

// ── the folder's data, shared by both views ─────────────────────────────

/// What the details table and the icon grid show: the one `Rows`.
#[derive(Clone)]
pub struct DirModel {
    rows: Rc<RefCell<Rows>>,
}

impl TableModel for DirModel {
    fn len(&self) -> usize {
        self.rows.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.borrow().get(row).map_or(0, Item::key)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.rows.borrow().row_of(key)
    }
    fn icon(&self, row: usize) -> Option<std::borrow::Cow<'_, str>> {
        let rows = self.rows.borrow();
        rows.get(row)
            .and_then(|it| rows.icon(it))
            .map(|chain| std::borrow::Cow::Owned(chain.to_string()))
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let rows = self.rows.borrow();
        let Some(it) = rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(it.name.clone()).bold(it.is_dir),
            1 => {
                if it.is_dir {
                    Cell::text("")
                } else {
                    Cell::number(fmt::bytes(it.size))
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
                None => Cell::text(fmt::datetime(it.mtime)),
            },
            _ => match &it.trashed {
                Some(t) => Cell::text(
                    t.original
                        .parent()
                        .map_or_else(String::new, |p| p.display().to_string()),
                ),
                None => Cell::text(it.type_text()),
            },
        };
        if it.broken {
            c.tone(Tone::Urgent)
        } else if it.hidden() {
            c.muted()
        } else {
            c
        }
    }
}

type DirTable = Table<DirModel>;
type DirGrid = IconGrid<DirModel>;

fn columns(trash: bool) -> Vec<Column> {
    vec![
        Column::new("Name")
            .width(ColumnWidth::Fr(1.0))
            .sortable(true)
            .editable(!trash, true),
        Column::new("Size").chars(11.0).numeric(true).sortable(true),
        Column::new(if trash { "Deleted" } else { "Modified" })
            .chars(18.0)
            .sortable(true),
        Column::new(if trash { "Original location" } else { "Type" })
            .chars(35.0)
            .sortable(true),
    ]
}

fn sort_dir(sort: SortSpec) -> SortDir {
    if sort.desc {
        SortDir::Desc
    } else {
        SortDir::Asc
    }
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
    /// Opening files finished; what went wrong, if anything.
    Opened(Vec<String>),
    /// The clipboard's files, told apart by whether they still exist.
    Pasted {
        op: ClipOp,
        dest: PathBuf,
        present: Vec<PathBuf>,
        missing: Vec<PathBuf>,
    },
    /// A name for a new folder in `dir` that nothing uses yet.
    FreeName {
        dir: PathBuf,
        name: String,
    },
    /// What the typed location is on disk.
    Located {
        path: PathBuf,
        kind: Kind,
    },
}

/// What a typed location turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    /// Exists but is not a folder.
    Other,
    Missing,
}

impl Kind {
    fn of(path: &Path) -> Kind {
        if path.is_dir() {
            Kind::Folder
        } else if path.exists() {
            Kind::Other
        } else {
            Kind::Missing
        }
    }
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

/// What an open dialog is about (its tag; see `Ui::open_dialog_tagged`).
enum Tag {
    Conflict { op: u64 },
    Rename { from: PathBuf },
    NewFolder { dir: PathBuf },
    Delete(Vec<PathBuf>),
    EmptyTrash,
    Quit,
    Props,
    Info,
}

/// The Properties dialog being filled by a worker.
struct PropsOpen {
    dialog: DialogId,
    token: u64,
    cancel: Arc<AtomicBool>,
    values: dialogs::Values,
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

/// Block until the mount table changes (poll on mountinfo signals changes
/// with POLLERR | POLLPRI), tell the UI each time, and end when the loop
/// does.
fn watch_mounts(waker: &Waker) -> Msg {
    use std::os::fd::AsRawFd;
    let Ok(f) = std::fs::File::open("/proc/self/mountinfo") else {
        return Msg::Mounts;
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
            return Msg::Mounts;
        }
        if r > 0 && !waker.send(Msg::Mounts) {
            return Msg::Mounts;
        }
        // Debounce a burst of mount events.
        std::thread::sleep(Duration::from_millis(300));
    }
}

const SHORT_LIST: usize = 8;

pub struct Explorer {
    cfg: Config,
    env: Env,
    db: Arc<MimeDb>,
    waker: Option<Waker>,
    // widgets
    menu: Id<MenuBar>,
    tools: Id<Toolbar>,
    crumbs: Id<Breadcrumbs>,
    crumb_paths: Vec<PathBuf>,
    loc_edit: Id<TextInput>,
    editing_loc: bool,
    search: Id<SearchField>,
    sidebar: Id<List>,
    places: Vec<Place>,
    view_holder: Id<Container>,
    table: Id<DirTable>,
    grid: Id<DirGrid>,
    icons_view: bool,
    table_trash: bool,
    status: Id<StatusBar>,
    // the folder shown
    rows: Rc<RefCell<Rows>>,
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
    // dialogs the app has to find again
    conflict_dialog: Option<(DialogId, u64)>,
    quit_dialog: Option<DialogId>,
    props: Option<PropsOpen>,
}

impl Explorer {
    pub fn build(ui: &mut Ui, cfg: Config, start: Option<&OsStr>) -> Explorer {
        let db = MimeDb::load_system();
        Explorer::build_in(ui, cfg, start, Env::detect(), db)
    }

    fn build_in(ui: &mut Ui, cfg: Config, start: Option<&OsStr>, env: Env, db: MimeDb) -> Explorer {
        let cwd = std::env::current_dir().unwrap_or_else(|_| env.home.clone());
        let mut select_after = Vec::new();
        let located = start.and_then(|s| match s.to_str() {
            Some(t) => parse_location(t, &cwd, &env.home),
            // Not UTF-8: it can only be a path.
            None => Some(Loc::Dir(normalize(&cwd.join(s)))),
        });
        // ui-thread-io: the start argument, before the window exists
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
        let icons_view = cfg.icons();
        let rows = Rc::new(RefCell::new(Rows::new(show_hidden, "")));
        let model = DirModel { rows: rows.clone() };
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));

        let sort_items: Vec<MenuItem> = ["Name", "Size", "Modified", "Type"]
            .iter()
            .enumerate()
            .map(|(i, n)| MenuItem::new(*n, format!("sort.{i}")).radio(1, i == sort.column))
            .collect();
        let menu = ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                file: vec![
                    MenuItem::new("New &Folder", "new_folder"),
                    MenuItem::new("&Open", "open"),
                    MenuItem::new("Open &Terminal Here", "terminal"),
                    MenuItem::separator(),
                    MenuItem::new("&Properties", "properties"),
                ],
                edit: vec![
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
                    MenuItem::new("&Filter by name", "find"),
                ],
                view: vec![
                    MenuItem::new("&Details", "view.list").radio(3, !icons_view),
                    MenuItem::new("&Icons", "view.icons").radio(3, icons_view),
                    MenuItem::separator(),
                    MenuItem::new("Show &hidden files", "hidden").checkable(show_hidden),
                    MenuItem::new("&Folders first", "folders_first").checkable(sort.folders_first),
                    MenuItem::submenu("&Sort by", Menu::new(sort_items)),
                    MenuItem::new("&Ascending", "sort.asc").radio(2, !sort.desc),
                    MenuItem::new("&Descending", "sort.desc").radio(2, sort.desc),
                    MenuItem::separator(),
                    MenuItem::new("&Refresh", "refresh"),
                ],
                menus: vec![(
                    "&Go".into(),
                    vec![
                        MenuItem::new("&Back", "back"),
                        MenuItem::new("&Forward", "forward"),
                        MenuItem::new("&Up", "up"),
                        MenuItem::new("&Home", "home"),
                        MenuItem::new("&Trash", "go.trash"),
                        MenuItem::new("&Location…", "location"),
                        MenuItem::separator(),
                        MenuItem::new("Add or remove &bookmark", "bookmark"),
                    ],
                )],
                no_preferences: true,
                ..MenuSpec::default()
            }),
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
        let tools = ui.add(
            bar,
            Toolbar::new(vec![
                ToolItem::new("back", "Back")
                    .icon("go-previous")
                    .tooltip("Back"),
                ToolItem::new("forward", "Forward")
                    .icon("go-next")
                    .tooltip("Forward"),
                ToolItem::new("up", "Up")
                    .icon("go-up")
                    .tooltip("Parent folder"),
                ToolItem::new("home", "Home")
                    .icon("go-home")
                    .tooltip("Home folder"),
                ToolItem::separator(),
                ToolItem::new("new_folder", "New folder")
                    .icon("folder-new")
                    .tooltip("New folder"),
                ToolItem::new("refresh", "Refresh")
                    .icon("view-refresh")
                    .tooltip("Refresh"),
                ToolItem::separator(),
                ToolItem::new("view.list", "Details")
                    .icon("view-list-symbolic")
                    .tooltip("Details view")
                    .toggle(!icons_view),
                ToolItem::new("view.icons", "Icons")
                    .icon("view-grid-symbolic")
                    .tooltip("Icon view")
                    .toggle(icons_view),
            ]),
            Layout::default(),
        );
        let crumbs_w = ui.add(
            bar,
            Breadcrumbs::new(Vec::new()),
            Layout::default().grow(1.0),
        );
        let loc_edit = ui.add(bar, TextInput::new(), Layout::default().grow(1.0));
        ui.set_hidden(loc_edit.id(), true);
        let m = ui.theme().metrics;
        let search = ui.add(
            bar,
            SearchField::new().placeholder("Filter this folder"),
            Layout::default().width(m.search_w),
        );
        ui.add(root, Separator::horizontal(), Layout::default());

        let body = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let m = ui.theme().metrics;
        let side = ui.add(
            body,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .pad(Space::Sm)
                .width(m.sidebar_w),
        );
        let sidebar = ui.add(side, List::new(Vec::new()), Layout::default().grow(1.0));
        ui.add(body, Separator::vertical(), Layout::default());
        let view_holder = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let table = ui.add(
            view_holder,
            Self::new_table(&cfg, model.clone(), sort, false),
            Layout::default().grow(1.0),
        );
        let grid = ui.add(
            view_holder,
            IconGrid::new(model),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(if icons_view { table.id() } else { grid.id() }, true);
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let mut e = Explorer {
            cfg,
            env,
            db: Arc::new(db),
            waker: None,
            menu,
            tools,
            crumbs: crumbs_w,
            crumb_paths: Vec::new(),
            loc_edit,
            editing_loc: false,
            search,
            sidebar,
            places: Vec::new(),
            view_holder,
            table,
            grid,
            icons_view,
            table_trash: false,
            status,
            rows,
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
            space_text: String::new(),
            paste_into: None,
            apps: None,
            ctx_apps: Vec::new(),
            ctx_target: None,
            running: None,
            queue: VecDeque::new(),
            quitting: false,
            next_id: 0,
            conflict_dialog: None,
            quit_dialog: None,
            props: None,
        };
        e.bind_keys(ui);
        ui.set_focus(Some(e.view_id()));
        e.rebuild_places(ui);
        e.refresh_chrome(ui);
        e
    }

    fn new_table(cfg: &Config, model: DirModel, sort: SortSpec, trash: bool) -> DirTable {
        Table::new(columns(trash), model)
            .multi(true)
            .single_click(cfg.explorer.single_click)
            .with_sort(sort.column, sort_dir(sort))
    }

    fn bind_keys(&mut self, ui: &mut Ui) {
        let errors = rot_ui::bind_keys(ui, &self.cfg.keys, config::KEYS);
        if !errors.is_empty() {
            let msg = format!("{}: {}", config::FILE, errors.join("; "));
            self.problem(ui, msg);
        }
    }

    // ── small helpers ───────────────────────────────────────────────────

    /// A message in the status bar until the next one.
    fn say(&mut self, ui: &mut Ui, text: impl Into<String>) {
        let t = text.into();
        ui.update(self.status, |s| s.set_message(t, Tone::Normal));
    }

    /// A failure: shown in the status bar's urgent tone.
    fn problem(&mut self, ui: &mut Ui, text: impl Into<String>) {
        let t = text.into();
        ui.update(self.status, |s| s.set_message(t, Tone::Urgent));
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

    /// The view that shows the folder now.
    fn view_id(&self) -> rot_ui::WidgetId {
        if self.icons_view {
            self.grid.id()
        } else {
            self.table.id()
        }
    }

    fn is_view(&self, w: rot_ui::WidgetId) -> bool {
        w == self.table.id() || w == self.grid.id()
    }

    /// Run `job` on a worker thread; its message arrives through
    /// `App::message`. False when no worker could be started.
    fn spawn<F>(&mut self, ui: &mut Ui, name: &str, job: F) -> bool
    where
        F: FnOnce(Waker) -> Msg + Send + 'static,
    {
        let Some(w) = self.waker.clone() else {
            return false;
        };
        let w2 = w.clone();
        match w.spawn_job(name, move || job(w2)) {
            Ok(()) => true,
            Err(e) => {
                self.problem(
                    ui,
                    format!(
                        "Cannot start the {name} worker: {e}. Close other programs and try again."
                    ),
                );
                false
            }
        }
    }

    /// Run `job` off the UI thread and handle its message when it arrives.
    /// Without a run loop (no waker) it runs here and now.
    fn probe(&mut self, ui: &mut Ui, name: &str, job: impl FnOnce() -> Msg + Send + 'static) {
        if self.waker.is_some() {
            self.spawn(ui, name, move |_| job());
        } else {
            self.message(ui, Box::new(job()));
        }
    }

    fn selected_keys(&self, ui: &Ui) -> Vec<u64> {
        if self.icons_view {
            ui.get(self.grid).map(DirGrid::selected_keys)
        } else {
            ui.get(self.table).map(DirTable::selected_keys)
        }
        .unwrap_or_default()
    }

    fn select_keys(&self, ui: &mut Ui, keys: &[u64]) {
        if let Some(t) = ui.get_mut(self.table) {
            t.select_keys(keys);
        }
        if let Some(g) = ui.get_mut(self.grid) {
            g.select_keys(keys);
        }
    }

    fn selected(&self, ui: &Ui) -> Vec<Item> {
        let rows = self.rows.borrow();
        self.selected_keys(ui)
            .into_iter()
            .filter_map(|k| rows.item_of(k).cloned())
            .collect()
    }

    fn selected_paths(&self, ui: &Ui) -> Vec<PathBuf> {
        self.selected(ui).into_iter().map(|i| i.path).collect()
    }

    /// Change the rows, then let both views reconcile selection and scroll.
    fn edit_rows(&mut self, ui: &mut Ui, f: impl FnOnce(&mut Rows)) {
        f(&mut self.rows.borrow_mut());
        self.sync_views(ui);
    }

    fn sync_views(&self, ui: &mut Ui) {
        if let Some(t) = ui.get_mut(self.table) {
            t.update(|_| ());
        }
        if let Some(g) = ui.get_mut(self.grid) {
            g.update(|_| ());
        }
    }

    // ── sidebar ─────────────────────────────────────────────────────────

    fn rebuild_places(&mut self, ui: &mut Ui) {
        // ui-thread-io: local config and the kernel's mount table
        let mut rows = Vec::new();
        let mut places = Vec::new();
        let mut add = |label: String, detail: Option<String>, icon: &str, loc: Loc| {
            let r = ListRow::new(label).icon(icon);
            rows.push(match detail {
                Some(d) => r.detail(d),
                None => r,
            });
            places.push(Place { loc });
        };
        add(
            "Home".into(),
            None,
            "user-home",
            Loc::Dir(self.env.home.clone()),
        );
        for (label, p) in places::user_dirs(&self.env.home, &self.env.config_home) {
            add(label.into(), None, place_icon(label), Loc::Dir(p));
        }
        add("Trash".into(), None, "user-trash", Loc::Trash);
        let mounts: Vec<Mount> = places::read_mounts(&self.env.home);
        for m in mounts {
            let dev = m.source.rsplit('/').next().unwrap_or("").to_string();
            let icon = if m.removable {
                "drive-removable-media"
            } else {
                "drive-harddisk"
            };
            add(m.label, Some(dev), icon, Loc::Dir(m.mountpoint));
        }
        let marks: Vec<Bookmark> = places::read_bookmarks(&self.env.config_home);
        for b in marks {
            add(b.label, None, "folder-bookmark", Loc::Dir(b.path));
        }
        self.places = places;
        ui.update(self.sidebar, |l| l.set_rows(rows));
        self.sync_sidebar(ui);
    }

    fn sync_sidebar(&mut self, ui: &mut Ui) {
        let idx = self.places.iter().position(|p| p.loc == self.loc);
        ui.update(self.sidebar, |l| l.set_value(idx));
    }

    // ── chrome: breadcrumbs, toolbar and menu state ─────────────────────

    fn refresh_chrome(&mut self, ui: &mut Ui) {
        self.end_location_edit(ui, false);
        let (labels, paths) = match &self.loc {
            Loc::Trash => (vec!["Trash".to_string()], Vec::new()),
            Loc::Dir(p) => crumbs(p),
        };
        self.crumb_paths = paths;
        ui.update(self.crumbs, |b| b.set_value(labels));
        let (can_back, can_fwd) = (self.hpos > 0, self.hpos + 1 < self.history.len());
        let can_up = self.cur_dir().is_some_and(|p| p.parent().is_some());
        ui.update(self.tools, |t| {
            let a = t.set_enabled("back", can_back);
            let b = t.set_enabled("forward", can_fwd);
            let c = t.set_enabled("up", can_up);
            a | b | c
        });
        let hidden = self.show_hidden;
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked("hidden", hidden);
        }
    }

    fn edit_location(&mut self, ui: &mut Ui) {
        if self.editing_loc {
            return;
        }
        let text = match &self.loc {
            Loc::Dir(p) => p.display().to_string(),
            Loc::Trash => "trash:".to_string(),
        };
        self.editing_loc = true;
        ui.update(self.loc_edit, |t| t.set_value(text));
        ui.set_hidden(self.crumbs.id(), true);
        ui.set_hidden(self.loc_edit.id(), false);
        if let Some(t) = ui.get_mut(self.loc_edit) {
            t.edit_mut().select_all();
        }
        ui.set_focus(Some(self.loc_edit.id()));
    }

    /// Back to the breadcrumbs; `refocus` returns the focus to the folder
    /// (not when the field lost it to somewhere else).
    fn end_location_edit(&mut self, ui: &mut Ui, refocus: bool) {
        if !self.editing_loc {
            return;
        }
        self.editing_loc = false;
        ui.set_hidden(self.loc_edit.id(), true);
        ui.set_hidden(self.crumbs.id(), false);
        if refocus {
            ui.set_focus(Some(self.view_id()));
        }
    }

    /// Show the details table or the icon grid; the selection goes along.
    fn set_view(&mut self, ui: &mut Ui, icons: bool) {
        let keys = self.selected_keys(ui);
        self.icons_view = icons;
        let (shown, hidden) = if icons {
            (self.grid.id(), self.table.id())
        } else {
            (self.table.id(), self.grid.id())
        };
        ui.set_hidden(hidden, true);
        ui.set_hidden(shown, false);
        self.select_keys(ui, &keys);
        ui.update(self.tools, |t| {
            let a = t.set_checked("view.list", !icons);
            let b = t.set_checked("view.icons", icons);
            a | b
        });
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked(if icons { "view.icons" } else { "view.list" }, true);
        }
        ui.set_focus(Some(shown));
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
        ui.update(self.status, |s| s.clear_message());
        ui.update(self.search, |s| s.set_value(""));
        self.rows.borrow_mut().set_filter("");
        self.refresh_chrome(ui);
        self.sync_sidebar(ui);
        self.load(ui);
        ui.set_focus(Some(self.view_id()));
    }

    fn go_history(&mut self, ui: &mut Ui, pos: usize) {
        if let Some(l) = self.history.get(pos).cloned() {
            self.hpos = pos;
            self.go(ui, l, false);
        }
    }

    fn reload(&mut self, ui: &mut Ui) {
        self.restore_keys = self.selected_keys(ui);
        self.restore_scroll = ui.get(self.table).map_or(0.0, DirTable::scroll_y);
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
        let (sort, show) = (self.sort, self.show_hidden);
        let filter = self.rows.borrow().filter().to_string();
        self.edit_rows(ui, |r| {
            *r = Rows::new(show, &filter);
            r.resort(sort);
        });
        self.space_text.clear();
        self.update_status(ui);
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let (rev, stop, db) = (self.rev, self.stop.clone(), self.db.clone());
        match self.loc.clone() {
            Loc::Dir(dir) => {
                let (w, d, dbw) = (waker.clone(), dir.clone(), db.clone());
                self.watcher = watch::watch(vec![dir.clone()], 0, move |b| {
                    if b.relist {
                        return w.send(Msg::Relist { rev });
                    }
                    let (mut removed, mut upserts) = (Vec::new(), Vec::new());
                    for p in b.paths {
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
                self.spawn(ui, "list", move |w| {
                    let r =
                        crate::model::list_dir(&dir, &db, &|| stop.load(Ordering::Relaxed), |c| {
                            w.send(Msg::Chunk { rev, items: c });
                        });
                    Msg::Listed {
                        rev,
                        error: r.err().map(|e| (e.kind(), e.to_string())),
                        space: space_of(&dir),
                    }
                });
            }
            Loc::Trash => {
                let home = self.trash_dir();
                let (uid, hm) = (self.env.uid, self.env.home.clone());
                let _ = trash::ensure(&home);
                let w = waker;
                self.watcher =
                    watch::watch(vec![home.info()], 0, move |_| w.send(Msg::Relist { rev })).ok();
                self.spawn(ui, "list", move |w| {
                    let mounts: Vec<PathBuf> = places::read_mounts(&hm)
                        .into_iter()
                        .map(|m| m.mountpoint)
                        .collect();
                    let dirs = trash::roots(&home, &mounts, uid);
                    let items = crate::model::list_trash(&dirs, &db);
                    for c in items.chunks(crate::model::CHUNK) {
                        w.send(Msg::Chunk {
                            rev,
                            items: c.to_vec(),
                        });
                    }
                    Msg::Listed {
                        rev,
                        error: None,
                        space: space_of(&home.root),
                    }
                });
            }
        }
    }

    /// The Trash shows other columns: a new table replaces the old one.
    fn rebuild_table(&mut self, ui: &mut Ui, trash_mode: bool) {
        ui.remove(self.table);
        let model = DirModel {
            rows: self.rows.clone(),
        };
        self.table = ui.add(
            self.view_holder,
            Self::new_table(&self.cfg, model, self.sort, trash_mode),
            Layout::default().grow(1.0),
        );
        ui.set_hidden(self.table.id(), self.icons_view);
        self.table_trash = trash_mode;
        ui.set_focus(Some(self.view_id()));
    }

    // ── status bar ──────────────────────────────────────────────────────

    fn update_status(&mut self, ui: &mut Ui) {
        let text = self.count_text(ui);
        let space = self.space_text.clone();
        ui.update(self.status, |s| {
            let a = s.set_field("items", text);
            let b = s.set_field("space", space);
            a | b
        });
    }

    fn count_text(&self, ui: &Ui) -> String {
        let rows = self.rows.borrow();
        if !self.loaded {
            return format!("Loading… {}", fmt::count(rows.all.len(), "item", "items"));
        }
        let keys = self.selected_keys(ui);
        if !keys.is_empty() {
            let n = keys.len();
            let size = rows.total_size(keys.iter().copied());
            let folders = keys
                .iter()
                .filter_map(|k| rows.item_of(*k))
                .filter(|i| i.is_dir)
                .count();
            let mut s = format!("{n} selected");
            if n > folders {
                s.push_str(&format!(" ({})", fmt::bytes(size)));
            }
            return s;
        }
        if !rows.filter().is_empty() {
            let total = rows.all.len() - rows.hidden_count();
            return format!("{} of {total} match", rows.len());
        }
        let mut s = fmt::count(rows.len(), "item", "items");
        let h = rows.hidden_count();
        if h > 0 {
            s.push_str(&format!(", {h} hidden"));
        }
        s
    }

    fn set_space(&mut self, ui: &mut Ui, space: Option<(u64, u64)>) {
        self.space_text = space.map_or_else(String::new, |(free, total)| {
            format!("{} free of {}", fmt::bytes(free), fmt::bytes(total))
        });
        self.update_status(ui);
    }

    // ── applying listing results ────────────────────────────────────────

    fn apply_changes(&mut self, ui: &mut Ui, removed: &[PathBuf], upserts: Vec<Item>) {
        let sort = self.sort;
        self.edit_rows(ui, |r| r.apply(removed, upserts, sort));
        self.try_select_after(ui);
        self.update_status(ui);
    }

    fn try_select_after(&mut self, ui: &mut Ui) {
        if self.select_after.is_empty() {
            return;
        }
        let keys: Vec<u64> = self.select_after.iter().map(|p| key_of(p)).collect();
        let (found, first) = {
            let rows = self.rows.borrow();
            let found: Vec<u64> = keys
                .iter()
                .copied()
                .filter(|k| rows.row_of(*k).is_some())
                .collect();
            let first = found.iter().filter_map(|k| rows.row_of(*k)).min();
            (found, first)
        };
        if found.is_empty() {
            return;
        }
        self.select_keys(ui, &found);
        if let Some(r) = first
            && let Some(t) = ui.get_mut(self.table)
        {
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
        self.edit_rows(ui, |r| {
            r.resort(sort);
            for (removed, upserts) in pending {
                r.apply(&removed, upserts, sort);
            }
        });
        if !keys.is_empty() {
            self.select_keys(ui, &keys);
            if let Some(t) = ui.get_mut(self.table) {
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
            self.problem(
                ui,
                format!(
                    "Cannot read {}: {why}. Choose another folder or check its permissions.",
                    dir.display()
                ),
            );
        }
        self.update_status(ui);
    }

    // ── commands ────────────────────────────────────────────────────────

    /// The folder (not a text field or the sidebar) has the focus, so
    /// commands about "the selection" mean the files.
    fn files_focused(&self, ui: &Ui) -> bool {
        let f = ui.focused();
        f != Some(self.sidebar.id()) && f != Some(self.search.id()) && f != Some(self.loc_edit.id())
    }

    fn command(&mut self, ui: &mut Ui, cmd: &str) {
        if matches!(cmd, "copy" | "cut" | "trash" | "delete" | "rename") && !self.files_focused(ui)
        {
            return;
        }
        match cmd {
            "quit" | "close" => self.request_quit(ui),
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
            "find" => ui.set_focus(Some(self.search.id())),
            "hidden" => self.set_hidden(ui, !self.show_hidden),
            "folders_first" => {
                self.sort.folders_first = !self.sort.folders_first;
                self.resort(ui);
            }
            "view.list" => self.set_view(ui, false),
            "view.icons" => self.set_view(ui, true),
            "refresh" => {
                self.rebuild_places(ui);
                self.reload(ui);
            }
            "select_all" => {
                let keys = self.rows.borrow().keys();
                self.select_keys(ui, &keys);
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
            "help" => {
                ui.open_dialog(rot_ui::standard::help_dialog("Explorer", crate::USAGE));
            }
            "about" => {
                ui.open_dialog(rot_ui::standard::about_dialog(
                    "Rot Explorer",
                    env!("CARGO_PKG_VERSION"),
                    "The file manager. Deleted files go to the Trash unless you choose Delete Permanently.",
                ));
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
        self.edit_rows(ui, |r| {
            r.show_hidden = on;
            r.reindex();
        });
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked("hidden", on);
        }
        self.update_status(ui);
    }

    fn resort(&mut self, ui: &mut Ui) {
        let sort = self.sort;
        ui.update(self.table, |t| {
            t.set_sort(Some((sort.column, sort_dir(sort))));
            true
        });
        self.edit_rows(ui, |r| r.resort(sort));
        if let Some(m) = ui.get_mut(self.menu) {
            m.set_checked(&format!("sort.{}", sort.column), true);
            m.set_checked(if sort.desc { "sort.desc" } else { "sort.asc" }, true);
            m.set_checked("folders_first", sort.folders_first);
        }
    }

    fn filter_changed(&mut self, ui: &mut Ui) {
        let text = ui.get(self.search).map(|s| s.value().to_string());
        let Some(text) = text else { return };
        self.edit_rows(ui, |r| r.set_filter(&text));
        self.update_status(ui);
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
        ui.set_clipboard(clipboard::offer(op, &paths));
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
        ui.paste_as(self.view_id(), &clipboard::paste_mimes());
    }

    fn pasted(&mut self, ui: &mut Ui, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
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
        self.probe(ui, "paste", move || {
            let (present, missing) = paths
                .into_iter()
                .partition(|p| p.symlink_metadata().is_ok());
            Msg::Pasted {
                op,
                dest,
                present,
                missing,
            }
        });
    }

    fn paste_checked(
        &mut self,
        ui: &mut Ui,
        op: ClipOp,
        dest: PathBuf,
        present: Vec<PathBuf>,
        missing: Vec<PathBuf>,
    ) {
        if present.is_empty() {
            self.problem(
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
        let task = match op {
            ClipOp::Copy => Task::Copy {
                srcs: present,
                dest,
            },
            ClipOp::Cut => Task::Move {
                srcs: present,
                dest,
            },
        };
        self.enqueue(ui, task);
    }

    // ── file commands ───────────────────────────────────────────────────

    fn new_folder(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            self.say(ui, "Folders cannot be created in the Trash.");
            return;
        };
        self.probe(ui, "new-folder", move || {
            let mut name = "New Folder".to_string();
            let mut n = 2;
            while dir.join(&name).symlink_metadata().is_ok() {
                name = format!("New Folder {n}");
                n += 1;
            }
            Msg::FreeName { dir, name }
        });
    }

    fn ask_folder_name(&mut self, ui: &mut Ui, dir: PathBuf, name: String) {
        let spec = dialogs::ask_name(
            "New folder",
            format!("Create a folder in {}.", dir.display()),
            &name,
            0..name.len(),
            "Create",
        );
        ui.open_dialog_tagged(spec, Tag::NewFolder { dir });
    }

    /// Rename the selected item: in place in the details table (F2), in a
    /// dialog in the icon view.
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
        if !self.icons_view {
            let key = it.key();
            let started = ui.get_mut(self.table).is_some_and(|t| t.begin_edit(key, 0));
            if started {
                ui.set_focus(Some(self.table.id()));
                return;
            }
        }
        let end = it
            .name
            .rfind('.')
            .filter(|i| *i > 0)
            .unwrap_or(it.name.len());
        let spec = dialogs::ask_name(
            "Rename",
            format!("New name for {}:", it.path.display()),
            &it.name,
            0..end,
            "Rename",
        );
        ui.open_dialog_tagged(
            spec,
            Tag::Rename {
                from: it.path.clone(),
            },
        );
    }

    /// A new name for `from` (typed in the table cell or a dialog).
    fn renamed(&mut self, ui: &mut Ui, from: PathBuf, name: &str) {
        if let Err(why) = valid_name(name) {
            self.problem(ui, format!("Not renamed: {why} Choose another name."));
            return;
        }
        if let Some(to) = rename_target(&from, name) {
            self.enqueue(ui, Task::Rename { from, to });
        }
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
                    format!("Delete {} ({})", shown.display(), fmt::bytes(i.size))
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
            Tag::Delete(paths),
        );
    }

    fn confirm(
        &mut self,
        ui: &mut Ui,
        title: &str,
        summary: String,
        action: String,
        lines: Vec<String>,
        tag: Tag,
    ) -> DialogId {
        let mut d = MessageDialog::confirm(title, summary, action);
        let more = lines.len().saturating_sub(SHORT_LIST);
        for l in lines.into_iter().take(SHORT_LIST) {
            d = d.change(l);
        }
        if more > 0 {
            d = d.change(format!("and {more} more"));
        }
        ui.open_dialog_tagged(d.spec(), tag)
    }

    fn ask_empty_trash(&mut self, ui: &mut Ui) {
        if !self.in_trash() {
            self.command(ui, "go.trash");
            return;
        }
        let n = self.rows.borrow().all.len();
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
            Tag::EmptyTrash,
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
        let (apps, db) = (self.apps.clone(), self.db.clone());
        self.spawn(ui, "open", move |_| {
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
            Msg::Opened(rot_desktop::launch::open_files(&db, &assoc, &apps, &files))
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
        if let Err(e) = rot_desktop::launch::launch_entry(&entry, &paths) {
            self.problem(ui, format!("{e:#}"));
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
            self.problem(ui, format!("{e:#}"));
        }
    }

    // ── bookmarks ───────────────────────────────────────────────────────

    fn toggle_bookmark(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            return;
        };
        // ui-thread-io: local config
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
            Err(e) => self.problem(ui, format!("Cannot write the bookmarks file: {e:#}")),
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
        // A newer Properties window replaces the one still being filled.
        if let Some(old) = self.props.take() {
            old.cancel.store(true, Ordering::Relaxed);
            ui.close_dialog(old.dialog);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.next_id += 1;
        let token = self.next_id;
        let title = props_title(&paths);
        let values = dialogs::Values::default();
        let first = match self.waker {
            Some(_) => vec![("Status".to_string(), "Reading…".to_string())],
            None => props_rows(&paths, &self.db, None),
        };
        let dialog = ui.open_dialog_tagged(dialogs::properties(&title, first, &values), Tag::Props);
        self.props = Some(PropsOpen {
            dialog,
            token,
            cancel: cancel.clone(),
            values,
        });
        let db = self.db.clone();
        self.spawn(ui, "properties", move |w| {
            let rows = props_rows(&paths, &db, None);
            let needs_totals = paths.len() > 1
                || paths
                    .first()
                    .is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.is_dir()));
            if !needs_totals {
                return Msg::Props { token, rows };
            }
            if cancel.load(Ordering::Relaxed) || !w.send(Msg::Props { token, rows }) {
                return Msg::Props {
                    token,
                    rows: Vec::new(),
                };
            }
            let mut t = Totals::default();
            for p in &paths {
                let one = crate::ops::totals(p, &|| cancel.load(Ordering::Relaxed));
                t.files += one.files;
                t.folders += one.folders;
                t.bytes += one.bytes;
                t.unreadable += one.unreadable;
            }
            Msg::Props {
                token,
                rows: props_rows(&paths, &db, Some(&t)),
            }
        });
    }

    fn props_arrived(&mut self, ui: &mut Ui, token: u64, rows: Vec<(String, String)>) {
        if rows.is_empty() {
            return;
        }
        if let Some(p) = self.props.as_ref().filter(|p| p.token == token) {
            dialogs::update_properties(ui, p.dialog, &p.values, rows);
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
        let single = match sel.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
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
        self.next_id += 1;
        let id = self.next_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Answer>();
        self.running = Some(Running {
            id,
            cancel: cancel.clone(),
            reply: tx,
        });
        self.set_progress(ui, format!("{}…", task.verb()), Some(0.0));
        let home = self.trash_dir();
        let (uid, hm) = (self.env.uid, self.env.home.clone());
        let started = self.spawn(ui, "operation", move |w| {
            let verb = task.verb();
            let c1 = cancel.clone();
            let cancelled = move || c1.load(Ordering::Relaxed);
            let w1 = w.clone();
            let mut progress = move |p: &Progress| {
                w1.send_latest("progress", Msg::Progress { id, p: p.clone() });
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
            Msg::Done { id, verb, out }
        });
        if !started && self.waker.is_some() {
            self.running = None;
            self.clear_progress(ui);
        }
    }

    fn set_progress(&mut self, ui: &mut Ui, label: String, fraction: Option<f32>) {
        ui.update(self.status, |s| {
            s.set_progress(Some(ProgressState::new(label, fraction)))
        });
    }

    fn clear_progress(&mut self, ui: &mut Ui) {
        ui.update(self.status, |s| s.set_progress(None));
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
                fmt::bytes(p.done_bytes.min(p.total_bytes)),
                fmt::bytes(p.total_bytes)
            ));
        }
        if !p.current.is_empty() {
            s.push_str(&format!(" – {}", p.current));
        }
        s
    }

    fn progress_fraction(p: &Progress) -> Option<f32> {
        let (done, total) =
            if p.total_bytes > 0 && matches!(p.verb, "Copying" | "Moving" | "Moving to Trash") {
                (p.done_bytes, p.total_bytes)
            } else {
                (p.done_items, p.total_items)
            };
        (total > 0).then(|| (done.min(total) as f64 / total as f64) as f32)
    }

    fn done(&mut self, ui: &mut Ui, id: u64, verb: &'static str, out: Outcome) {
        if self.running.as_ref().is_none_or(|r| r.id != id) {
            return;
        }
        self.running = None;
        // A conflict dialog still open for this operation is moot.
        if let Some((d, _)) = self.conflict_dialog.take_if(|(_, op)| *op == id) {
            ui.close_dialog(d);
        }
        self.clear_progress(ui);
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
        if out.errors.is_empty() {
            self.say(ui, msg);
        } else {
            self.problem(ui, msg);
            let mut lines = vec![format!(
                "{} could not be completed:",
                fmt::count(out.errors.len(), "item", "items")
            )];
            lines.extend(out.errors.iter().take(SHORT_LIST).cloned());
            if out.errors.len() > SHORT_LIST {
                lines.push(format!("and {} more", out.errors.len() - SHORT_LIST));
            }
            ui.open_dialog_tagged(
                dialogs::notice(&format!("{verb} failed"), &lines),
                Tag::Info,
            );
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
        if self.quit_dialog.is_some() {
            return;
        }
        let d = self.confirm(
            ui,
            "Quit",
            format!(
                "{} running. Quit anyway?",
                fmt::count(n, "operation is", "operations are")
            ),
            "Quit".into(),
            vec!["Cancel the running operations and remove their unfinished files".into()],
            Tag::Quit,
        );
        self.quit_dialog = Some(d);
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

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, result: DialogResult) {
        let Some(tag) = ui.take_dialog_tag::<Tag>(id) else {
            return;
        };
        match tag {
            Tag::Info => {}
            Tag::Conflict { op } => {
                self.conflict_dialog = None;
                let (res, all) = dialogs::answer(result.button);
                if let Some(r) = self.running.as_ref().filter(|r| r.id == op) {
                    let _ = r.reply.send(Answer { res, all });
                }
            }
            Tag::Rename { from } => {
                if result.is(dialogs::OK) {
                    let name = result.text(dialogs::NAME).unwrap_or_default().to_string();
                    self.renamed(ui, from, &name);
                }
            }
            Tag::NewFolder { dir } => {
                if !result.is(dialogs::OK) {
                    return;
                }
                let name = result.text(dialogs::NAME).unwrap_or_default().to_string();
                if let Err(why) = valid_name(&name) {
                    self.problem(
                        ui,
                        format!("Folder not created: {why} Choose another name."),
                    );
                    return;
                }
                self.enqueue(ui, Task::Mkdir(dir.join(name)));
            }
            Tag::Delete(paths) => {
                if result.is(MESSAGE_CONFIRM) {
                    self.enqueue(ui, Task::Delete(paths));
                }
            }
            Tag::Quit => {
                self.quit_dialog = None;
                if result.is(MESSAGE_CONFIRM) {
                    self.quit_now(ui);
                }
            }
            Tag::EmptyTrash => {
                if result.is(MESSAGE_CONFIRM) {
                    self.enqueue(ui, Task::EmptyTrash);
                }
            }
            Tag::Props => {
                if let Some(p) = self.props.take() {
                    p.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    // ── view events ─────────────────────────────────────────────────────

    fn activated(&mut self, ui: &mut Ui, key: u64) {
        let Some(it) = self.rows.borrow().item_of(key).cloned() else {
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

    /// The location field was submitted: go there, or to the folder of a
    /// file with the file selected.
    fn location_submitted(&mut self, ui: &mut Ui) {
        let text = ui
            .get(self.loc_edit)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let cwd = self
            .cur_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.env.home.clone());
        self.end_location_edit(ui, true);
        match parse_location(&text, &cwd, &self.env.home) {
            Some(Loc::Dir(path)) => self.probe(ui, "locate", move || Msg::Located {
                kind: Kind::of(&path),
                path,
            }),
            Some(loc) if loc != self.loc => self.go(ui, loc, true),
            _ => {}
        }
    }

    /// The typed location `path` is `kind`: go to a folder, show a file in
    /// its folder, or say it is not there.
    fn located(&mut self, ui: &mut Ui, path: PathBuf, kind: Kind) {
        match kind {
            Kind::Folder => {
                let loc = Loc::Dir(path);
                if loc != self.loc {
                    self.go(ui, loc, true);
                }
            }
            Kind::Other => {
                let parent = path
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                self.go(ui, Loc::Dir(parent), true);
                self.select_after.push(path);
            }
            Kind::Missing => self.problem(
                ui,
                format!(
                    "{} does not exist. Check the spelling or choose a folder in the sidebar.",
                    path.display()
                ),
            ),
        }
    }

    fn config_reloaded(&mut self, ui: &mut Ui) {
        let (cfg, problem) = rot_ui::load_config(config::load, Some(self.cfg.clone()));
        let single_click = cfg.explorer.single_click != self.cfg.explorer.single_click;
        self.cfg = cfg;
        self.bind_keys(ui);
        if single_click {
            let keys = self.selected_keys(ui);
            self.rebuild_table(ui, self.table_trash);
            self.select_keys(ui, &keys);
            self.sync_views(ui);
        }
        match problem {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, format!("{} reloaded.", config::FILE)),
        }
    }
}

impl App for Explorer {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.spawn(ui, "mounts", |w| watch_mounts(&w));
        self.spawn(ui, "apps", |_| {
            Msg::Apps(Arc::new(rot_desktop::load_apps()))
        });
        self.load(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Msg>() {
            Ok(m) => *m,
            Err(other) => {
                if let Ok(f) = other.downcast::<rot_ui::JobFailed>() {
                    self.problem(ui, f.to_string());
                }
                return;
            }
        };
        match msg {
            Msg::Chunk { rev, items } => {
                if rev != self.rev {
                    return;
                }
                self.edit_rows(ui, |r| {
                    r.all.extend(items);
                    r.reindex();
                });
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
                    self.set_progress(ui, Self::progress_text(&p), Self::progress_fraction(&p));
                }
            }
            Msg::Conflict { id, c } => {
                if self.running.as_ref().is_some_and(|r| r.id == id) {
                    let d = ui.open_dialog_tagged(dialogs::conflict(&c), Tag::Conflict { op: id });
                    self.conflict_dialog = Some((d, id));
                }
            }
            Msg::Done { id, verb, out } => self.done(ui, id, verb, out),
            Msg::Props { token, rows } => self.props_arrived(ui, token, rows),
            Msg::Pasted {
                op,
                dest,
                present,
                missing,
            } => self.paste_checked(ui, op, dest, present, missing),
            Msg::FreeName { dir, name } => self.ask_folder_name(ui, dir, name),
            Msg::Located { path, kind } => self.located(ui, path, kind),
            Msg::Opened(errors) => {
                if !errors.is_empty() {
                    self.problem(ui, errors.join("; "));
                }
            }
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, name: &str) {
        if name == config::FILE {
            self.config_reloaded(ui);
        }
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        // Down in the filter field moves to the files, as in a search box.
        if ui.focused() == Some(self.search.id()) && k.key == Key::Down {
            ui.set_focus(Some(self.view_id()));
            return true;
        }
        false
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.request_quit(ui),
            Event::Cancel => {
                if self.editing_loc {
                    self.end_location_edit(ui, true);
                } else if ui.focused() == Some(self.search.id()) {
                    ui.set_focus(Some(self.view_id()));
                }
            }
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::RowActivated(w, key) if self.is_view(w) => self.activated(ui, key),
            Event::RowSelected(w, _) if self.is_view(w) => {
                ui.update(self.status, |s| s.clear_message());
                self.update_status(ui);
            }
            Event::SelectionChanged(w, i) => {
                if w == self.sidebar.id() {
                    if let Some(p) = self.places.get(i) {
                        let loc = p.loc.clone();
                        if loc != self.loc {
                            self.go(ui, loc, true);
                        }
                    }
                } else if w == self.crumbs.id()
                    && let Some(p) = self.crumb_paths.get(i).cloned()
                {
                    self.go(ui, Loc::Dir(p), true);
                }
            }
            Event::SortRequested(w, c, d) if w == self.table.id() => self.sort_requested(ui, c, d),
            Event::CellEdited(w, key, _, text) if w == self.table.id() => {
                let from = self.rows.borrow().item_of(key).map(|i| i.path.clone());
                if let Some(from) = from {
                    self.renamed(ui, from, &text);
                }
            }
            Event::RowContext(w, key, at) if self.is_view(w) => {
                if key.is_none() {
                    self.select_keys(ui, &[]);
                }
                let menu = self.context_menu(ui, key);
                ui.open_menu_at(at, menu, false);
            }
            Event::Pasted(_, _, data) => self.pasted(ui, &data),
            Event::PasteFailed(_, why) => self.problem(ui, why),
            Event::Clicked(w) if w == self.status.id() => self.cancel_ops(ui),
            Event::Changed(w) if w == self.search.id() => self.filter_changed(ui),
            Event::Submitted(w) if w == self.search.id() => ui.set_focus(Some(self.view_id())),
            Event::Submitted(w) if w == self.loc_edit.id() => self.location_submitted(ui),
            Event::FocusLost(w) if w == self.loc_edit.id() => self.end_location_edit(ui, false),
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
    fn breadcrumbs_lead_to_their_folders() {
        let (labels, paths) = crumbs(Path::new("/home/me/src"));
        assert_eq!(labels, ["/", "home", "me", "src"]);
        assert_eq!(paths[0], Path::new("/"));
        assert_eq!(paths[3], Path::new("/home/me/src"));
        assert_eq!(crumbs(Path::new("/")).0.len(), 1);
    }

    use crate::model::testutil::Tmp;
    use rot_ui::theme::builtin_tokens;
    use rot_ui::{DialogId, SurfaceRequest};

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

    static RESOLVED_ON: std::sync::Mutex<Vec<std::thread::ThreadId>> =
        std::sync::Mutex::new(Vec::new());

    #[test]
    fn the_first_paint_of_a_large_folder_resolves_no_icon_on_the_ui_thread() {
        rot_ui::set_icon_resolver(|_, _| {
            if let Ok(mut v) = RESOLVED_ON.lock() {
                v.push(std::thread::current().id());
            }
            None
        });
        let t = Tmp::new();
        for i in 0..2000 {
            t.file(&format!("home/file{i:04}.txt"), "");
        }
        let (mut ui, mut e) = app(&t);
        feed(&mut ui, &mut e);
        ui.resize(1000.0, 640.0, 1.0);
        let (w, h) = ui.buffer_size();
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let damage = ui.take_damage();
        let mut p = rot_ui::Painter::new(&mut buf, w, h, rot_ui::PixelOrder::Bgra);
        ui.paint(&mut p, damage.rects());
        let here = std::thread::current().id();
        let on_ui = RESOLVED_ON
            .lock()
            .map(|v| v.iter().filter(|t| **t == here).count())
            .unwrap_or(0);
        assert_eq!(e.rows.borrow().len(), 2000);
        assert_eq!(on_ui, 0, "an icon was resolved on the UI thread");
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

    fn rows(e: &Explorer) -> Vec<String> {
        let r = e.rows.borrow();
        (0..r.len())
            .map(|i| r.get(i).unwrap().name.clone())
            .collect()
    }

    fn field(ui: &Ui, e: &Explorer, key: &str) -> String {
        ui.get(e.status)
            .unwrap()
            .field(key)
            .unwrap_or_default()
            .to_string()
    }

    fn message(ui: &Ui, e: &Explorer) -> Option<(String, Tone)> {
        ui.get(e.status)
            .unwrap()
            .message()
            .map(|(t, tone)| (t.to_string(), tone))
    }

    /// The dialogs opened since the last call.
    fn opened(ui: &mut Ui) -> Vec<DialogId> {
        ui.take_surface_requests()
            .into_iter()
            .filter_map(|r| match r {
                SurfaceRequest::OpenDialog { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    fn closed(button: u32) -> DialogResult {
        DialogResult::new(Some(button))
    }

    #[test]
    fn a_listing_fills_the_views_and_the_status_bar() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/b.txt", "12345");
        t.file("home/a.txt", "1");
        t.file("home/.hidden", "");
        t.dir("home/zdir");
        feed(&mut ui, &mut e);
        assert_eq!(rows(&e), ["zdir", "a.txt", "b.txt"]);
        assert_eq!(field(&ui, &e, "items"), "3 items, 3 hidden");
        assert_eq!(field(&ui, &e, "space"), "1.0 GiB free of 4.0 GiB");
        assert_eq!(ui.get(e.table).unwrap().model().len(), 3);
        assert_eq!(ui.get(e.grid).unwrap().model().len(), 3);
        e.command(&mut ui, "hidden");
        assert_eq!(
            rows(&e),
            [".config", ".local", "zdir", ".hidden", "a.txt", "b.txt"]
        );
        // Selecting two files shows their combined size.
        let keys: Vec<u64> = ["a.txt", "b.txt"]
            .iter()
            .map(|n| key_of(&t.path().join("home").join(n)))
            .collect();
        e.select_keys(&mut ui, &keys);
        e.update_status(&mut ui);
        assert_eq!(field(&ui, &e, "items"), "2 selected (6 B)");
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
        assert!(rows(&e).is_empty());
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
        assert!(rows(&e).is_empty());
        feed(&mut ui, &mut e);
        assert_eq!(rows(&e), ["a.txt", "new.txt"]);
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
        assert_eq!(rows(&e), ["new.txt"]);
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
        let ids = opened(&mut ui);
        assert_eq!(ids.len(), 1);
        let Some(Tag::Delete(p)) = ui.dialog_tag::<Tag>(ids[0]) else {
            panic!("a confirmation was expected");
        };
        assert_eq!(p, &vec![t.path().join("home/d")]);
        // Cancelling leaves nothing queued.
        e.dialog_closed(&mut ui, ids[0], closed(dialogs::CANCEL));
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
        assert_eq!(rows(&e), ["d", "big", "small"]);
    }

    #[test]
    fn the_filter_field_narrows_both_views_and_navigation_clears_it() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/report.txt", "1");
        t.file("home/notes.txt", "1");
        let sub = t.dir("home/sub");
        feed(&mut ui, &mut e);
        ui.update(e.search, |s| s.set_value("REP"));
        e.event(&mut ui, Event::Changed(e.search.id()));
        assert_eq!(rows(&e), ["report.txt"]);
        assert_eq!(ui.get(e.grid).unwrap().model().len(), 1);
        assert_eq!(field(&ui, &e, "items"), "1 of 3 match");
        e.go(&mut ui, Loc::Dir(sub), true);
        assert_eq!(ui.get(e.search).unwrap().value(), "");
        assert_eq!(e.rows.borrow().filter(), "");
    }

    #[test]
    fn the_icon_view_keeps_the_selection_and_the_context_menu_follows_it() {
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
        e.command(&mut ui, "view.icons");
        assert!(e.icons_view);
        assert_eq!(e.selected_paths(&ui), [t.path().join("home/d")]);
        let first = e.rows.borrow().keys()[0];
        let folder = e.context_menu(&mut ui, Some(first));
        let c = commands(&folder);
        assert!(c.contains(&"paste.into".to_string()));
        assert!(c.contains(&"terminal.item".to_string()));
        assert_eq!(e.ctx_target, Some(t.path().join("home/d")));
        let k = e.rows.borrow().keys()[1];
        e.select_keys(&mut ui, &[k]);
        let file = e.context_menu(&mut ui, Some(k));
        assert!(!commands(&file).contains(&"paste.into".to_string()));
        e.command(&mut ui, "view.list");
        assert!(!e.icons_view);
        assert_eq!(e.selected_keys(&ui), [k]);
    }

    #[test]
    fn typed_locations_navigate_and_history_works() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        let sub = t.dir("home/sub");
        e.go(&mut ui, Loc::Dir(sub.clone()), true);
        assert_eq!(e.loc, Loc::Dir(sub.clone()));
        assert_eq!(
            ui.get(e.crumbs).unwrap().value().last().map(String::as_str),
            Some("sub")
        );
        e.command(&mut ui, "up");
        assert_eq!(e.loc, Loc::Dir(t.path().join("home")));
        e.command(&mut ui, "back");
        assert_eq!(e.hpos, 1);
        assert!(matches!(&e.loc, Loc::Dir(p) if p.ends_with("sub")));
        // A breadcrumb leads to its folder.
        let home_idx = e
            .crumb_paths
            .iter()
            .position(|p| *p == t.path().join("home"));
        e.event(
            &mut ui,
            Event::SelectionChanged(e.crumbs.id(), home_idx.unwrap()),
        );
        assert_eq!(e.loc, Loc::Dir(t.path().join("home")));
        // The location field replaces the breadcrumbs until it is left.
        e.command(&mut ui, "location");
        assert!(e.editing_loc);
        ui.update(e.loc_edit, |t| t.set_value("sub"));
        e.event(&mut ui, Event::Submitted(e.loc_edit.id()));
        assert!(!e.editing_loc);
        assert_eq!(e.loc, Loc::Dir(sub));
        e.command(&mut ui, "go.trash");
        assert!(e.in_trash());
        assert!(e.table_trash);
        assert_eq!(ui.get(e.table).unwrap().columns()[2].title, "Deleted");
    }

    #[test]
    fn renaming_to_the_shown_lossy_name_changes_nothing() {
        use std::os::unix::ffi::OsStringExt;
        let from = PathBuf::from(std::ffi::OsString::from_vec(b"/d/a\xffb".to_vec()));
        assert_eq!(rename_target(&from, "a\u{fffd}b"), None);
        assert_eq!(rename_target(&from, "c"), Some(PathBuf::from("/d/c")));
    }

    #[test]
    fn rename_edits_in_place_and_an_edited_cell_queues_the_rename() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        let a = t.file("home/a.txt", "1");
        feed(&mut ui, &mut e);
        let key = key_of(&a);
        e.select_keys(&mut ui, &[key]);
        e.command(&mut ui, "rename");
        assert_eq!(ui.get(e.table).unwrap().editing(), Some((key, 0)));
        assert!(opened(&mut ui).is_empty(), "no dialog in the table view");
        // A name that is not a name is refused with a message.
        e.event(
            &mut ui,
            Event::CellEdited(e.table.id(), key, 0, "x/y".into()),
        );
        assert!(matches!(message(&ui, &e), Some((_, Tone::Urgent))));
        assert!(e.running.is_none() && e.queue.is_empty());
        // The icon view asks in a dialog.
        e.command(&mut ui, "view.icons");
        e.command(&mut ui, "rename");
        let ids = opened(&mut ui);
        assert!(matches!(
            ui.dialog_tag::<Tag>(ids[0]),
            Some(Tag::Rename { .. })
        ));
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
        let ids = opened(&mut ui);
        assert!(matches!(ui.dialog_tag::<Tag>(ids[0]), Some(Tag::Quit)));
        assert!(
            !cancel.load(Ordering::Relaxed),
            "nothing is cancelled before the answer"
        );
        // Declining keeps everything running.
        e.dialog_closed(&mut ui, ids[0], closed(dialogs::CANCEL));
        assert!(!cancel.load(Ordering::Relaxed) && !e.quitting);
        e.event(&mut ui, Event::CloseRequested);
        let ids = opened(&mut ui);
        e.dialog_closed(&mut ui, ids[0], closed(MESSAGE_CONFIRM));
        assert!(cancel.load(Ordering::Relaxed) && e.quitting);
        assert_eq!(rx.try_recv().unwrap().res, Resolution::Cancel);
    }

    #[test]
    fn selection_commands_ignore_the_sidebar_and_text_field_focus() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        t.file("home/a.txt", "1");
        feed(&mut ui, &mut e);
        ui.get_mut(e.table).unwrap().select_row(0);
        ui.set_focus(Some(e.sidebar.id()));
        e.command(&mut ui, "delete");
        assert!(
            opened(&mut ui).is_empty(),
            "no confirmation for the sidebar"
        );
        ui.set_focus(Some(e.search.id()));
        e.command(&mut ui, "delete");
        assert!(opened(&mut ui).is_empty(), "nor for the filter field");
        ui.set_focus(Some(e.table.id()));
        e.command(&mut ui, "delete");
        assert_eq!(opened(&mut ui).len(), 1);
    }

    #[test]
    fn keys_bind_from_the_config_and_a_reload_problem_keeps_the_last_good_value() {
        let t = Tmp::new();
        let (mut ui, mut e) = app(&t);
        assert_eq!(
            ui.shortcuts().chord_for("view.icons").as_deref(),
            Some("Ctrl+2")
        );
        assert_eq!(ui.shortcuts().chord_for("rename").as_deref(), Some("F2"));
        e.cfg.keys.0.insert("frobnicate".into(), "Ctrl+K".into());
        e.bind_keys(&mut ui);
        let (m, tone) = message(&ui, &e).unwrap();
        assert!(m.starts_with("explorer.toml: keys.frobnicate"), "{m}");
        assert_eq!(tone, Tone::Urgent);
    }
}
