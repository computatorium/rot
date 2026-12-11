use crate::cmd::Command;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use rot_core::fmt;
use rot_core::watch::MountWatch;
use rot_desktop::Entry as AppEntry;
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::{
    Align, App, Breadcrumbs, Container, DialogId, DialogResult, DragAction, DragActions, Event, Id,
    Key, KeyPress, Layout, List, ListRow, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, MenuSpec,
    Message, MessageDialog, ProgressState, SearchField, Separator, SortDir, Space, SplitPane,
    StatusBar, Tabs, TextInput, ThumbReady, Thumbs, ToolItem, Toolbar, Ui, Waker,
};

use crate::actions::{self, Target as ActionTarget};
use crate::archive;
use crate::clipboard::{self, ClipOp};
use crate::config::{COLUMN_TITLES, Config, Server, View};
use crate::connect::{self, Target};
use crate::dialogs;
use crate::mime::MimeDb;
use crate::model::{Group, Item, Rows, SortSpec, key_of};
use crate::ops::{Answer, Conflict, Engine, Outcome, Progress, Resolution, Restore, Step, Totals};
use crate::pane::{
    DirGrid, DirModel, DirTable, Pane, Shared, Spec, TableMode, full_order, new_table, sort_dir,
};
use crate::places::{self, Bookmark, Device, Mount};
use crate::props;
use crate::rename;
use crate::search;
use crate::views::{Entry, Views};
use crate::watch;
use rot_core::config::{LayerTexts, Loaded};
use rot_desktop::trash::{self, TrashDir};
use rot_ui::standard::{Component, problem_line};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loc {
    Dir(PathBuf),
    Trash,
    Search(search::Query),
}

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

mod dnd;
mod tabs;

pub fn loc_title(loc: &Loc) -> String {
    match loc {
        Loc::Dir(p) => p
            .file_name()
            .map_or_else(|| "/".to_string(), |n| n.to_string_lossy().into_owned()),
        Loc::Trash => "Trash".to_string(),
        Loc::Search(q) => format!("Search: {}", q.text),
    }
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

fn rename_target(from: &Path, name: &str) -> Option<PathBuf> {
    let shown = from.file_name()?.to_string_lossy();
    (shown != name).then(|| from.with_file_name(name))
}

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
    Spring {
        token: u64,
    },
    Devices(Vec<Device>),
    Mounted(Result<PathBuf, String>),
    Connected {
        result: Result<PathBuf, String>,
        save: Option<Server>,
    },
    Ejected(Result<String, String>),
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

    Props {
        token: u64,
        rows: Vec<(String, String)>,
    },

    Opened(Vec<String>),

    Pasted {
        op: ClipOp,
        dest: PathBuf,
        present: Vec<PathBuf>,
        missing: Vec<PathBuf>,
    },

    FreeName {
        dir: PathBuf,
        name: String,
    },

    FreeFile {
        dir: PathBuf,
        name: String,
    },

    Located {
        path: PathBuf,
        kind: Kind,
    },

    Completed {
        asked: String,
        done: crate::complete::Completion,
    },

    Mode {
        paths: Vec<PathBuf>,
        mode: u32,
    },

    Owner {
        paths: Vec<PathBuf>,
        owner: String,
        group: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,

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

#[derive(Clone, Debug)]
enum Task {
    Copy {
        srcs: Vec<PathBuf>,
        dest: PathBuf,
    },
    Move {
        srcs: Vec<PathBuf>,
        dest: PathBuf,
    },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Restore(Vec<Restore>),
    EmptyTrash,
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Renames(Vec<(PathBuf, PathBuf)>),
    Revert(Vec<Step>),
    Mkdir(PathBuf),
    MakeFile(PathBuf),
    Link {
        targets: Vec<PathBuf>,
        dir: PathBuf,
    },
    Chmod {
        paths: Vec<PathBuf>,
        set: u32,
        clear: u32,
        recursive: bool,
    },
    Chown {
        paths: Vec<PathBuf>,
        spec: String,
        recursive: bool,
    },
    Extract(Vec<PathBuf>),
    Compress {
        srcs: Vec<PathBuf>,
        archive: PathBuf,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fresh,
    Undoing,
    Redoing,
}

fn inverse(task: &Task, out: &Outcome) -> Option<Task> {
    if !out.errors.is_empty() || out.cancelled || out.skipped > 0 {
        return None;
    }
    match task {
        Task::Rename { from, to } => Some(Task::Rename {
            from: to.clone(),
            to: from.clone(),
        }),
        Task::Renames(p) => Some(Task::Renames(
            p.iter()
                .rev()
                .map(|(a, b)| (b.clone(), a.clone()))
                .collect(),
        )),
        Task::Copy { .. }
        | Task::Move { .. }
        | Task::Trash(_)
        | Task::Restore(_)
        | Task::Revert(_)
            if !out.irreversible && !out.journal.is_empty() =>
        {
            Some(Task::Revert(out.journal.iter().rev().cloned().collect()))
        }
        Task::Mkdir(_)
        | Task::MakeFile(_)
        | Task::Link { .. }
        | Task::Extract(_)
        | Task::Compress { .. }
            if !out.created.is_empty() =>
        {
            Some(Task::Revert(
                out.created.iter().cloned().map(Step::Trash).collect(),
            ))
        }
        _ => None,
    }
}

const UNDO_LIMIT: usize = 100;

impl Task {
    fn verb(&self) -> &'static str {
        match self {
            Task::Copy { .. } => "Copying",
            Task::Move { .. } => "Moving",
            Task::Trash(_) => "Moving to Trash",
            Task::Delete(_) | Task::EmptyTrash => "Deleting",
            Task::Restore(_) => "Restoring",
            Task::Rename { .. } | Task::Renames(_) => "Renaming",
            Task::Revert(_) => "Reverting",
            Task::Mkdir(_) => "Creating folder",
            Task::MakeFile(_) => "Creating file",
            Task::Link { .. } => "Linking",
            Task::Chmod { .. } => "Changing permissions",
            Task::Chown { .. } => "Changing owner",
            Task::Extract(_) => "Extracting",
            Task::Compress { .. } => "Compressing",
        }
    }
}

struct Running {
    id: u64,
    task: Task,
    mode: Mode,
    cancel: Arc<AtomicBool>,
    reply: mpsc::Sender<Answer>,
}

enum Tag {
    Conflict { op: u64 },
    Rename { from: PathBuf },
    NewFolder { dir: PathBuf },
    NewFile { dir: PathBuf },
    Search { root: PathBuf },
    Connect,
    Unlock { device: String },
    Batch { paths: Vec<PathBuf> },
    Pattern,
    Chmod { paths: Vec<PathBuf> },
    Chown { paths: Vec<PathBuf> },
    Delete(Vec<PathBuf>),
    EmptyTrash,
    Quit,
    Props,
    Info,
}

struct PropsOpen {
    paths: Vec<PathBuf>,
    dialog: DialogId,
    token: u64,
    cancel: Arc<AtomicBool>,
    values: dialogs::Values,
}

enum Goto {
    Loc(Loc),
    Device(String),
    Locked(Device),
    Server(Server),
}

struct Spring {
    path: PathBuf,
    token: u64,
}

struct Place {
    goto: Goto,
    mount: Option<Mount>,
}

struct Env {
    home: PathBuf,
    config_home: PathBuf,
    data_home: PathBuf,
    uid: u32,
}

impl Env {
    fn detect() -> Env {
        let home = rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"));
        Env {
            config_home: rot_sys::fsutil::xdg_config_home()
                .unwrap_or_else(|_| home.join(".config")),
            data_home: rot_sys::fsutil::xdg_data_home()
                .unwrap_or_else(|_| home.join(".local/share")),
            uid: rot_sys::user::uid(),
            home,
        }
    }
}

fn space_of(dir: &Path) -> Option<(u64, u64)> {
    rot_sys::fsutil::space(dir).ok()
}

const SHORT_LIST: usize = 8;
const ZOOM_LEVELS: u8 = 4;
const ZOOM_DEFAULT: u8 = 1;
const COMPLETIONS: usize = 16;

pub struct Explorer {
    cfg: Config,
    component: Component,
    preferences: Option<Option<String>>,
    env: Env,

    mounts: Option<MountWatch>,
    db: Arc<MimeDb>,
    waker: Option<Waker>,
    thumbs: Rc<Thumbs>,
    thumbs_on: Rc<std::cell::Cell<bool>>,

    menu: Id<MenuBar>,
    tools: Id<Toolbar>,
    crumbs: Id<Breadcrumbs>,
    crumb_paths: Vec<PathBuf>,
    loc_edit: Id<TextInput>,
    editing_loc: bool,
    search: Id<SearchField>,
    sidebar: Id<List>,
    places: Vec<Place>,
    tabs_bar: Id<Tabs>,
    content: Id<Container>,
    status: Id<StatusBar>,

    cur: Pane,
    tabs: Vec<Tab>,
    tab: usize,
    closed: Vec<Vec<Loc>>,
    foreign: bool,
    zoom: u8,
    toolbar_view: rot_ui::ToolbarView,
    next_rev: u64,
    drop_ask: Option<(Vec<PathBuf>, PathBuf)>,
    spring: Option<Spring>,
    completions: Vec<String>,
    spring_token: u64,

    paste_into: Option<PathBuf>,
    apps: Option<Arc<Vec<AppEntry>>>,
    open_with: rot_ui::OpenWith,
    ctx_target: Option<PathBuf>,
    ctx_mime: Option<String>,
    views: Views,
    devices: Vec<Device>,
    mount_list: Vec<Mount>,
    undo: Vec<Task>,
    redo: Vec<Task>,

    running: Option<Running>,
    queue: VecDeque<(Task, Mode)>,

    quitting: bool,
    next_id: u64,

    conflict_dialog: Option<(DialogId, u64)>,
    quit_dialog: Option<DialogId>,
    props: Option<PropsOpen>,
}

pub(super) struct Tab {
    body: Id<Container>,
    sep: Option<Id<Separator>>,
    slots: Vec<Option<Pane>>,
    active: usize,
}

impl Explorer {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        start: Option<&OsStr>,
        preferences: Option<Option<String>>,
    ) -> Explorer {
        let (env, db) = (Env::detect(), MimeDb::load_system());
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let cwd = std::env::current_dir().unwrap_or_else(|_| env.home.clone());
        let located = start.and_then(|s| match s.to_str() {
            Some(t) => parse_location(t, &cwd, &env.home),

            None => Some(Loc::Dir(normalize(&cwd.join(s)))),
        });

        let loc = match located {
            Some(l) => l,
            None => Loc::Dir(env.home.clone()),
        };
        let sort = SortSpec {
            column: cfg.sort_column(),
            desc: cfg.explorer.sort_desc,
            folders_first: cfg.explorer.folders_first,
            group: cfg.group(),
            today: crate::model::today(),
        };
        let show_hidden = cfg.explorer.show_hidden;
        let view = cfg.view();
        let thumbs = Rc::new(Thumbs::new(|p| {
            let f = rot_desktop::thumbs::fetch(p, rot_desktop::thumbs::Size::Normal)?;
            rot_ui::Image::from_rgba(f.w, f.h, f.rgba).ok()
        }));
        let thumbs_on = Rc::new(std::cell::Cell::new(cfg.explorer.thumbnails));
        let shared = Shared {
            thumbs: thumbs.clone(),
            thumbs_on: thumbs_on.clone(),
        };
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));

        let sort_items: Vec<MenuItem> = COLUMN_TITLES
            .iter()
            .enumerate()
            .map(|(i, n)| MenuItem::new(*n, format!("sort.{i}")).radio(1, i == sort.column))
            .collect();
        let group_items: Vec<MenuItem> = [
            ("No grouping", Group::None),
            ("Type", Group::Type),
            ("Date modified", Group::Date),
            ("Size", Group::Size),
        ]
        .iter()
        .map(|(n, g)| MenuItem::new(*n, format!("group.{}", g.name())).radio(4, *g == sort.group))
        .collect();
        let shown = cfg.columns();
        let column_items: Vec<MenuItem> = COLUMN_TITLES
            .iter()
            .enumerate()
            .map(|(i, n)| {
                MenuItem::new(*n, format!("col.{i}"))
                    .checkable(u8::try_from(i).is_ok_and(|i| shown.contains(&i)))
            })
            .collect();
        let toolbar_view = rot_ui::ToolbarView::load("explorer");
        let menu = ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                close: Some("Close tab"),
                zoom: true,
                toolbar: Some(toolbar_view.shown()),
                file: vec![
                    MenuItem::new("New folder", Command::NewFolder),
                    MenuItem::new("New file", Command::NewFile),
                    MenuItem::new("New window", Command::NewWindow),
                    MenuItem::new("New tab", Command::TabNew),
                    MenuItem::new("Reopen closed tab", Command::TabRestore),
                    MenuItem::separator(),
                    MenuItem::new("Open", Command::Open),
                    MenuItem::submenu_id("Open with", rot_ui::OPEN_WITH, Menu::new(Vec::new())),
                    MenuItem::new("Open terminal here", Command::Terminal),
                    MenuItem::separator(),
                    MenuItem::new("Rename…", Command::Rename),
                    MenuItem::new("Rename several…", Command::BatchRename),
                    MenuItem::new("Duplicate", Command::Duplicate),
                    MenuItem::new("Make link", Command::Link),
                    MenuItem::new("Copy to other pane", Command::PaneCopy),
                    MenuItem::new("Move to other pane", Command::PaneMove),
                    MenuItem::separator(),
                    MenuItem::new("Move to trash", Command::Trash),
                    MenuItem::new("Delete permanently…", Command::Delete),
                    MenuItem::new("Restore from trash", Command::Restore),
                    MenuItem::new("Empty trash…", Command::EmptyTrash),
                    MenuItem::separator(),
                    MenuItem::new("Extract here", Command::Extract),
                    MenuItem::new("Compress", Command::Compress),
                    MenuItem::new("Permissions…", Command::Permissions),
                    MenuItem::separator(),
                    MenuItem::new("Properties", Command::Properties),
                ],
                edit: vec![
                    MenuItem::new("Undo", Command::Undo),
                    MenuItem::new("Redo", Command::Redo),
                    MenuItem::separator(),
                    MenuItem::new("Cut", Command::Cut),
                    MenuItem::new("Copy", Command::Copy),
                    MenuItem::new("Paste", Command::Paste),
                    MenuItem::new("Copy path", Command::CopyPath),
                    MenuItem::separator(),
                    MenuItem::new("Select all", Command::SelectAll),
                    MenuItem::new("Select by pattern…", Command::SelectPattern),
                    MenuItem::new("Invert selection", Command::SelectInvert),
                    MenuItem::separator(),
                    MenuItem::new("Filter this folder", Command::Find),
                    MenuItem::new("Search subfolders…", Command::Search),
                ],
                view: vec![
                    MenuItem::new("Details", Command::ViewList).radio(3, view == View::List),
                    MenuItem::new("Icons", Command::ViewIcons).radio(3, view == View::Icons),
                    MenuItem::new("Compact", Command::ViewCompact).radio(3, view == View::Compact),
                    MenuItem::new("Split view", Command::PaneToggle).checkable(false),
                    MenuItem::new("Switch pane", Command::PaneSwitch),
                    MenuItem::separator(),
                    MenuItem::new("Show hidden files", Command::Hidden).checkable(show_hidden),
                    MenuItem::new("Folders first", Command::FoldersFirst)
                        .checkable(sort.folders_first),
                    MenuItem::submenu("Sort by", Menu::new(sort_items)),
                    MenuItem::submenu("Group by", Menu::new(group_items)),
                    MenuItem::submenu("Columns", Menu::new(column_items)),
                    MenuItem::new("Ascending", Command::SortAsc).radio(2, !sort.desc),
                    MenuItem::new("Descending", Command::SortDesc).radio(2, sort.desc),
                    MenuItem::separator(),
                    MenuItem::new("Refresh", Command::Refresh),
                ],
                menus: vec![(
                    "Go".into(),
                    vec![
                        MenuItem::new("Back", Command::Back),
                        MenuItem::new("Forward", Command::Forward),
                        MenuItem::new("Next tab", Command::TabNext),
                        MenuItem::new("Previous tab", Command::TabPrev),
                        MenuItem::new("Up", Command::Up),
                        MenuItem::new("Home", Command::Home),
                        MenuItem::new("Trash", Command::GoTrash),
                        MenuItem::new("Location…", Command::Location),
                        MenuItem::new("Connect to server…", Command::Connect),
                        MenuItem::new("Unmount or eject", Command::Eject),
                        MenuItem::separator(),
                        MenuItem::new("Add or remove bookmark", Command::Bookmark),
                    ],
                )],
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
                ToolItem::new(Command::Back, "Back")
                    .icon("go-previous")
                    .tooltip("Back"),
                ToolItem::new(Command::Forward, "Forward")
                    .icon("go-next")
                    .tooltip("Forward"),
                ToolItem::new(Command::Up, "Up")
                    .icon("go-up")
                    .tooltip("Parent folder"),
                ToolItem::new(Command::Home, "Home")
                    .icon("go-home")
                    .tooltip("Home folder"),
                ToolItem::separator(),
                ToolItem::new(Command::NewFolder, "New folder")
                    .icon("folder-new")
                    .tooltip("New folder"),
                ToolItem::new(Command::Refresh, "Refresh")
                    .icon("view-refresh")
                    .tooltip("Refresh"),
                ToolItem::separator(),
                ToolItem::new(Command::ViewList, "Details")
                    .icon("view-list-symbolic")
                    .tooltip("Details view")
                    .toggle(view != View::Icons),
                ToolItem::new(Command::ViewIcons, "Icons")
                    .icon("view-grid-symbolic")
                    .tooltip("Icon view")
                    .toggle(view == View::Icons),
            ]),
            Layout::default(),
        );
        toolbar_view.apply(ui, tools);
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

        let m = ui.theme().metrics;
        let body = ui.add(root, SplitPane::side(&m), Layout::default().grow(1.0));
        let sidebar = ui.add(body, List::new(Vec::new()), Layout::default());
        let content = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let first_title = loc_title(&loc);
        let tabs_bar = ui.add(
            content,
            Tabs::new([first_title]).closable(true).reorderable(true),
            Layout::default(),
        );
        ui.set_hidden(tabs_bar.id(), true);
        let body0 = ui.add(
            content,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let pane = Pane::build(
            ui,
            body0,
            &cfg,
            &shared,
            Spec {
                loc,
                view,
                sort,
                shown,
                show_hidden,
            },
        );
        ui.accept_drops(sidebar, &[crate::pane::URI_LIST]);
        ui.accept_drop_actions(sidebar, DragActions::ALL, DragAction::Move);
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let mut e = Explorer {
            cfg,
            component,
            preferences,
            env,
            mounts: None,
            db: Arc::new(db),
            waker: None,
            thumbs,
            menu,
            tools,
            crumbs: crumbs_w,
            crumb_paths: Vec::new(),
            loc_edit,
            editing_loc: false,
            search,
            sidebar,
            places: Vec::new(),
            tabs_bar,
            content,
            status,
            cur: pane,
            tabs: vec![Tab {
                body: body0,
                sep: None,
                slots: vec![None],
                active: 0,
            }],
            tab: 0,
            closed: Vec::new(),
            foreign: false,
            zoom: toolbar_view
                .zoom()
                .map_or(ZOOM_DEFAULT, |z| z.min(ZOOM_LEVELS - 1)),
            toolbar_view,
            next_rev: 0,
            drop_ask: None,
            spring: None,
            completions: Vec::new(),
            spring_token: 0,
            paste_into: None,
            apps: None,
            open_with: rot_ui::OpenWith::default(),
            ctx_target: None,
            ctx_mime: None,
            views: Views::load(),
            thumbs_on,
            devices: Vec::new(),
            mount_list: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            running: None,
            queue: VecDeque::new(),
            quitting: false,
            next_id: 0,
            conflict_dialog: None,
            quit_dialog: None,
            props: None,
        };
        e.bind_keys(ui);
        if let Some(p) = problem {
            e.problem(ui, p);
        }
        ui.set_focus(Some(e.view_id()));
        e.rebuild_places(ui);
        e.refresh_chrome(ui);
        e
    }

    fn trash_dir(&self) -> TrashDir {
        trash::home_trash(&self.env.data_home)
    }

    fn cur_dir(&self) -> Option<&Path> {
        match &self.cur.loc {
            Loc::Dir(p) => Some(p.as_path()),
            Loc::Trash | Loc::Search(_) => None,
        }
    }

    fn base_dir(&self) -> Option<&Path> {
        match &self.cur.loc {
            Loc::Dir(p) => Some(p.as_path()),
            Loc::Search(q) => Some(q.root.as_path()),
            Loc::Trash => None,
        }
    }

    fn remember(&mut self) {
        if self.foreign || !self.cfg.explorer.remember_view {
            return;
        }
        let Loc::Dir(p) = &self.cur.loc else { return };
        let entry = Entry {
            path: String::new(),
            view: self.cur.view.name().to_string(),
            sort: self.cur.sort.column,
            desc: self.cur.sort.desc,
            group: self.cur.sort.group.name().to_string(),
            columns: self.cur.shown.clone(),
        };
        let p = p.clone();
        self.views.set(&p, entry);
    }

    fn recall_view(&mut self, ui: &mut Ui) {
        let Loc::Dir(dir) = &self.cur.loc else { return };
        if !self.cfg.explorer.remember_view {
            return;
        }
        let stored = self.views.get(dir).cloned();
        let (view, column, desc, group, shown) = match stored {
            Some(e) => (
                View::parse(&e.view).unwrap_or_else(|| self.cfg.view()),
                e.sort.min(COLUMN_TITLES.len() - 1),
                e.desc,
                if e.group.is_empty() {
                    self.cfg.group()
                } else {
                    Group::parse(&e.group).unwrap_or_default()
                },
                if e.columns.is_empty() {
                    self.cfg.columns()
                } else {
                    e.columns
                },
            ),
            None => (
                self.cfg.view(),
                self.cfg.sort_column(),
                self.cfg.explorer.sort_desc,
                self.cfg.group(),
                self.cfg.columns(),
            ),
        };
        if view != self.cur.view {
            self.set_view(ui, view);
        }
        if shown != self.cur.shown {
            self.cur.shown = shown;
            self.apply_columns(ui);
        }
        let want = (column, desc, group);
        if want
            != (
                self.cur.sort.column,
                self.cur.sort.desc,
                self.cur.sort.group,
            )
        {
            self.cur.sort.column = column;
            self.cur.sort.desc = desc;
            self.cur.sort.group = group;
            self.resort(ui);
        }
    }

    fn in_trash(&self) -> bool {
        self.cur.loc == Loc::Trash
    }

    fn view_id(&self) -> rot_ui::WidgetId {
        self.cur.view_id()
    }

    fn is_view(&self, w: rot_ui::WidgetId) -> bool {
        w == self.cur.table.id() || w == self.cur.grid.id()
    }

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

    fn probe(&mut self, ui: &mut Ui, name: &str, job: impl FnOnce() -> Msg + Send + 'static) {
        if self.waker.is_some() {
            self.spawn(ui, name, move |_| job());
        } else {
            self.message(ui, Box::new(job()));
        }
    }

    fn selected_keys(&self, ui: &Ui) -> Vec<u64> {
        if self.cur.view == View::Icons {
            ui.get(self.cur.grid).map(DirGrid::selected_keys)
        } else {
            ui.get(self.cur.table).map(DirTable::selected_keys)
        }
        .unwrap_or_default()
    }

    fn select_keys(&self, ui: &mut Ui, keys: &[u64]) {
        ui.update(self.cur.table, |t| t.select_keys(keys));
        ui.update(self.cur.grid, |g| g.select_keys(keys));
    }

    fn selected(&self, ui: &Ui) -> Vec<Item> {
        let rows = self.cur.rows.borrow();
        self.selected_keys(ui)
            .into_iter()
            .filter_map(|k| rows.item_of(k).cloned())
            .collect()
    }

    fn selected_paths(&self, ui: &Ui) -> Vec<PathBuf> {
        self.selected(ui).into_iter().map(|i| i.path).collect()
    }

    fn edit_rows(&mut self, ui: &mut Ui, f: impl FnOnce(&mut Rows)) {
        f(&mut self.cur.rows.borrow_mut());
        self.sync_views(ui);
    }

    fn set_zoom(&mut self, ui: &mut Ui, level: u8) {
        let level = level.min(ZOOM_LEVELS - 1);
        if level == self.zoom {
            return;
        }
        self.zoom = level;
        self.toolbar_view.set_zoom(level);
        self.sync_views(ui);
    }

    fn sync_views(&self, ui: &mut Ui) {
        let m = ui.theme().metrics;
        let icon = [m.icon_md, m.icon_lg, m.icon_xl, m.icon_xl2]
            .get(usize::from(self.zoom))
            .copied();
        let row = (m.control_h + (f32::from(self.zoom) - f32::from(ZOOM_DEFAULT)) * m.sm).max(m.sm);
        ui.update(self.cur.table, |t| t.set_row_height(Some(row)));
        ui.update(self.cur.grid, |g| g.set_icon_size(icon));
        let note = self.cur.empty_note();
        if let Some(t) = ui.get_mut(self.cur.table) {
            t.update(|_| ());
        }
        if let Some(g) = ui.get_mut(self.cur.grid) {
            g.update(|_| ());
        }
        ui.update(self.cur.table, |t| t.set_empty(note.clone()));
        ui.update(self.cur.grid, |g| g.set_empty(note));
    }

    fn rebuild_places(&mut self, ui: &mut Ui) {
        let mut rows = Vec::new();
        let mut places = Vec::new();
        let mut add = |label: String,
                       detail: Option<String>,
                       icon: &str,
                       goto: Goto,
                       mount: Option<Mount>| {
            let r = ListRow::new(label).icon(icon);
            rows.push(match detail {
                Some(d) => r.detail(d),
                None => r,
            });
            places.push(Place { goto, mount });
        };
        add(
            "Home".into(),
            None,
            "user-home",
            Goto::Loc(Loc::Dir(self.env.home.clone())),
            None,
        );
        for (label, p) in places::user_dirs(&self.env.home, &self.env.config_home) {
            add(
                label.into(),
                None,
                place_icon(label),
                Goto::Loc(Loc::Dir(p)),
                None,
            );
        }
        add(
            "Trash".into(),
            None,
            "user-trash",
            Goto::Loc(Loc::Trash),
            None,
        );
        let mut mounts: Vec<Mount> = places::read_mounts(&self.env.home);
        mounts.extend(connect::gvfs_mounts());
        self.mount_list.clone_from(&mounts);
        for m in mounts {
            let dev = m.source.rsplit('/').next().unwrap_or("").to_string();
            let icon = if m.fstype == "gvfs" || m.fstype.starts_with("fuse.") || m.fstype == "cifs"
            {
                "folder-remote"
            } else if m.removable {
                "drive-removable-media-symbolic;drive-removable-media"
            } else {
                "drive-harddisk-symbolic;drive-harddisk"
            };
            add(
                m.label.clone(),
                Some(dev),
                icon,
                Goto::Loc(Loc::Dir(m.mountpoint.clone())),
                Some(m),
            );
        }
        for server in &self.cfg.servers {
            let Ok(t) = Target::parse(&server.url, "") else {
                continue;
            };
            if t.location().is_some_and(|l| {
                self.mount_list
                    .iter()
                    .any(|m| m.mountpoint != Path::new("/") && l.starts_with(&m.mountpoint))
            }) {
                continue;
            }
            let name = if server.name.is_empty() {
                t.label()
            } else {
                server.name.clone()
            };
            add(
                name,
                Some(t.host.clone()),
                "network-server",
                Goto::Server(server.clone()),
                None,
            );
        }
        for d in &self.devices {
            let (goto, sub) = if d.locked {
                (Goto::Locked(d.clone()), format!("Locked, {}", d.size))
            } else {
                (Goto::Device(d.path.clone()), d.size.clone())
            };
            add(
                d.label.clone(),
                Some(sub),
                "drive-removable-media-symbolic;drive-removable-media",
                goto,
                None,
            );
        }
        let marks: Vec<Bookmark> = places::read_bookmarks(&self.env.config_home);
        for b in marks {
            add(
                b.label,
                None,
                "folder-bookmarks",
                Goto::Loc(Loc::Dir(b.path)),
                None,
            );
        }
        self.places = places;
        ui.update(self.sidebar, |l| l.set_rows(rows));
        self.sync_sidebar(ui);
    }

    fn refresh_devices(&mut self, ui: &mut Ui) {
        self.probe(ui, "devices", || Msg::Devices(places::list_devices()));
    }

    fn sync_sidebar(&mut self, ui: &mut Ui) {
        if self.foreign {
            return;
        }
        let idx = self
            .places
            .iter()
            .position(|p| matches!(&p.goto, Goto::Loc(l) if *l == self.cur.loc));
        ui.update(self.sidebar, |l| l.set_value(idx));
    }

    fn refresh_chrome(&mut self, ui: &mut Ui) {
        if self.foreign {
            return;
        }
        self.end_location_edit(ui, false);
        let (labels, paths) = match &self.cur.loc {
            Loc::Trash => (vec!["Trash".to_string()], Vec::new()),
            Loc::Dir(p) => crumbs(p),
            Loc::Search(q) => {
                let (mut labels, paths) = crumbs(&q.root);
                labels.push(q.label());
                (labels, paths)
            }
        };
        self.crumb_paths = paths;
        ui.update(self.crumbs, |b| b.set_value(labels));
        let (can_back, can_fwd) = (
            self.cur.hpos > 0,
            self.cur.hpos + 1 < self.cur.history.len(),
        );
        let can_up = self
            .base_dir()
            .is_some_and(|p| p.parent().is_some() || self.cur_dir().is_none());
        ui.update(self.tools, |t| {
            let a = t.set_enabled(Command::Back.name(), can_back);
            let b = t.set_enabled(Command::Forward.name(), can_fwd);
            let c = t.set_enabled(Command::Up.name(), can_up);
            a | b | c
        });
        let hidden = self.cur.show_hidden;
        ui.update(self.menu, |m| m.set_checked(Command::Hidden.name(), hidden));
        let (at, title) = (self.tab, loc_title(&self.cur.loc));
        ui.update(self.tabs_bar, |t| t.set_title(at, title));
    }

    fn edit_location(&mut self, ui: &mut Ui) {
        if self.editing_loc {
            return;
        }
        let text = match &self.cur.loc {
            Loc::Dir(p) => p.display().to_string(),
            Loc::Trash => "trash:".to_string(),
            Loc::Search(q) => q.root.display().to_string(),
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

    fn set_view(&mut self, ui: &mut Ui, view: View) {
        let keys = self.selected_keys(ui);
        self.cur.view = view;
        self.ensure_mode(ui);
        self.cur.show_view(ui);
        self.select_keys(ui, &keys);
        if !self.foreign {
            ui.update(self.tools, |t| {
                let a = t.set_checked(Command::ViewList.name(), view != View::Icons);
                let b = t.set_checked(Command::ViewIcons.name(), view == View::Icons);
                a | b
            });
            ui.update(self.menu, |m| {
                m.set_checked(&format!("view.{}", view.name()), true)
            });
            ui.set_focus(Some(self.cur.view_id()));
        }
    }

    fn ensure_mode(&mut self, ui: &mut Ui) {
        let want = TableMode::of(self.cur.view, self.in_trash());
        if want != self.cur.mode {
            self.rebuild_table(ui, want);
        }
    }

    fn apply_columns(&mut self, ui: &mut Ui) {
        if self.cur.mode != TableMode::Details {
            return;
        }
        let shown = self.cur.shown.clone();
        let order = full_order(&shown);
        ui.update(self.cur.table, |t| {
            for i in 0..COLUMN_TITLES.len() {
                if u8::try_from(i).is_ok_and(|i| shown.contains(&i)) {
                    t.set_column_visible(i, true);
                }
            }
            for i in 0..COLUMN_TITLES.len() {
                if !u8::try_from(i).is_ok_and(|i| shown.contains(&i)) {
                    t.set_column_visible(i, false);
                }
            }
            t.set_column_order(&order);
            true
        });
        if !self.foreign {
            for (i, _) in COLUMN_TITLES.iter().enumerate() {
                let on = u8::try_from(i).is_ok_and(|i| shown.contains(&i));
                ui.update(self.menu, |m| m.set_checked(&format!("col.{i}"), on));
            }
        }
    }

    fn read_columns(&mut self, ui: &Ui) {
        if self.cur.mode != TableMode::Details {
            return;
        }
        let Some(t) = ui.get(self.cur.table) else {
            return;
        };
        let cols = t.columns();
        self.cur.shown = t
            .column_order()
            .iter()
            .filter(|i| cols.get(**i).is_some_and(|c| c.visible))
            .filter_map(|i| u8::try_from(*i).ok())
            .collect();
    }

    fn toggle_column(&mut self, ui: &mut Ui, col: u8) {
        if self.cur.mode != TableMode::Details {
            return;
        }
        if let Some(p) = self.cur.shown.iter().position(|c| *c == col) {
            if self.cur.shown.len() > 1 {
                self.cur.shown.remove(p);
            }
        } else {
            self.cur.shown.push(col);
        }
        self.apply_columns(ui);
        self.remember();
    }

    fn column_menu(&self) -> Menu {
        Menu::new(
            COLUMN_TITLES
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let on = u8::try_from(i).is_ok_and(|i| self.cur.shown.contains(&i));
                    MenuItem::new(*n, format!("col.{i}")).checkable(on)
                })
                .collect(),
        )
    }

    fn go(&mut self, ui: &mut Ui, loc: Loc, record: bool) {
        if record {
            self.cur.history.truncate(self.cur.hpos + 1);
            if self.cur.history.last() != Some(&loc) {
                self.cur.history.push(loc.clone());
            }
            self.cur.hpos = self.cur.history.len() - 1;
        }
        self.cur.loc = loc;
        self.recall_view(ui);
        self.cur.select_after.clear();
        self.cur.restore_keys.clear();
        self.cur.restore_scroll = 0.0;
        if !self.foreign {
            ui.update(self.status, |s| s.clear_message());
            ui.update(self.search, |s| s.set_value(""));
        }
        self.cur.rows.borrow_mut().set_filter("");
        self.refresh_chrome(ui);
        self.sync_sidebar(ui);
        self.load(ui);
        if !self.foreign {
            ui.set_focus(Some(self.view_id()));
        }
    }

    fn go_history(&mut self, ui: &mut Ui, pos: usize) {
        if let Some(l) = self.cur.history.get(pos).cloned() {
            self.cur.hpos = pos;
            self.go(ui, l, false);
        }
    }

    fn reload(&mut self, ui: &mut Ui) {
        self.cur.restore_keys = self.selected_keys(ui);
        self.cur.restore_scroll = ui.get(self.cur.table).map_or(0.0, DirTable::scroll_y);
        self.load(ui);
    }

    fn load(&mut self, ui: &mut Ui) {
        self.cur.stop.store(true, Ordering::Relaxed);
        self.cur.stop = Arc::new(AtomicBool::new(false));
        self.cur.watcher = None;
        self.next_rev += 1;
        self.cur.rev = self.next_rev;
        self.cur.loaded = false;
        self.cur.pending.clear();
        self.ensure_mode(ui);
        let (sort, show) = (self.cur.sort, self.cur.show_hidden);
        let filter = self.cur.rows.borrow().filter().to_string();
        self.edit_rows(ui, |r| {
            *r = Rows::new(show, &filter);
            r.resort(sort);
        });
        self.cur.space_text.clear();
        self.update_status(ui);
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let (rev, stop, db) = (self.cur.rev, self.cur.stop.clone(), self.db.clone());
        match self.cur.loc.clone() {
            Loc::Dir(dir) => {
                let (w, d, dbw) = (waker.clone(), dir.clone(), db.clone());
                self.cur.watcher = watch::watch(vec![dir.clone()], 0, move |b| {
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
                let uid = self.env.uid;
                self.spawn(ui, "list", move |w| {
                    let r =
                        crate::model::list_dir(&dir, &db, &|| stop.load(Ordering::Relaxed), |c| {
                            w.send(Msg::Chunk { rev, items: c });
                        });
                    if r.is_ok() {
                        crate::ops::sweep_stale(&dir, uid);
                    }
                    Msg::Listed {
                        rev,
                        error: r.err().map(|e| (e.kind(), e.to_string())),
                        space: space_of(&dir),
                    }
                });
            }
            Loc::Search(q) => {
                let show = self.cur.show_hidden;
                self.spawn(ui, "search", move |w| {
                    let r = search::run(&q, show, &db, &|| stop.load(Ordering::Relaxed), |c| {
                        w.send(Msg::Chunk { rev, items: c });
                    });
                    Msg::Listed {
                        rev,
                        error: r.err().map(|e| (e.kind(), e.to_string())),
                        space: None,
                    }
                });
            }
            Loc::Trash => {
                let home = self.trash_dir();
                let (uid, hm) = (self.env.uid, self.env.home.clone());
                let _ = trash::ensure(&home);
                let w = waker;
                self.cur.watcher =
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

    fn rebuild_table(&mut self, ui: &mut Ui, mode: TableMode) {
        ui.remove(self.cur.table);
        let model = DirModel {
            rows: self.cur.rows.clone(),
            thumbs: self.thumbs.clone(),
            thumbs_on: self.thumbs_on.clone(),
        };
        self.cur.table = ui.add(
            self.cur.holder,
            new_table(&self.cfg, model, mode, &self.cur.shown, self.cur.sort),
            Layout::default().grow(1.0),
        );
        self.cur.mode = mode;
        self.cur.show_view(ui);
        self.sync_views(ui);
        if !self.foreign {
            ui.set_focus(Some(self.cur.view_id()));
        }
    }

    fn update_status(&mut self, ui: &mut Ui) {
        if self.foreign {
            return;
        }
        let text = self.count_text(ui);
        let space = self.cur.space_text.clone();
        ui.update(self.status, |s| {
            let a = s.set_field("items", text);
            let b = s.set_field("space", space);
            a | b
        });
    }

    fn count_text(&self, ui: &Ui) -> String {
        let rows = self.cur.rows.borrow();
        if !self.cur.loaded {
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
        self.cur.space_text = space.map_or_else(String::new, |(free, total)| {
            format!("{} free of {}", fmt::bytes(free), fmt::bytes(total))
        });
        self.update_status(ui);
    }

    fn apply_changes(&mut self, ui: &mut Ui, removed: &[PathBuf], upserts: Vec<Item>) {
        let sort = self.cur.sort;
        self.edit_rows(ui, |r| r.apply(removed, upserts, sort));
        self.try_select_after(ui);
        self.update_status(ui);
    }

    fn try_select_after(&mut self, ui: &mut Ui) {
        if self.cur.select_after.is_empty() {
            return;
        }
        let keys: Vec<u64> = self.cur.select_after.iter().map(|p| key_of(p)).collect();
        let (found, first) = {
            let rows = self.cur.rows.borrow();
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
        if let Some(r) = first {
            ui.update(self.cur.table, |t| t.scroll_to_row(r));
        }
        if found.len() == keys.len() {
            self.cur.select_after.clear();
        }
    }

    fn listed(&mut self, ui: &mut Ui, error: Option<(std::io::ErrorKind, String)>) {
        self.cur.loaded = true;
        let sort = self.cur.sort;
        let pending = std::mem::take(&mut self.cur.pending);
        let (keys, scroll) = (
            std::mem::take(&mut self.cur.restore_keys),
            self.cur.restore_scroll,
        );
        self.edit_rows(ui, |r| {
            r.resort(sort);
            for (removed, upserts) in pending {
                r.apply(&removed, upserts, sort);
            }
        });
        if !keys.is_empty() {
            self.select_keys(ui, &keys);
            ui.update(self.cur.table, |t| t.set_scroll_y(scroll));
        }
        self.try_select_after(ui);
        if let Some((kind, why)) = error {
            let dir = self.cur_dir().map(Path::to_path_buf).unwrap_or_default();
            if kind == std::io::ErrorKind::NotADirectory
                && let Some(parent) = dir.parent()
            {
                let parent = parent.to_path_buf();
                self.go(ui, Loc::Dir(parent), true);
                self.cur.select_after.push(dir);
                return;
            }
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

    fn files_focused(&self, ui: &Ui) -> bool {
        let f = ui.focused();
        f != Some(self.sidebar.id()) && f != Some(self.search.id()) && f != Some(self.loc_edit.id())
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        } else if let Some(i) = c.strip_prefix("loc.pick.").and_then(|n| n.parse().ok()) {
            self.completion_picked(ui, i);
        } else if let Some(g) = c.strip_prefix("group.") {
            self.cur.sort.group = Group::parse(g).unwrap_or_default();
            self.resort(ui);
            self.remember();
        } else if let Some(i) = c.strip_prefix("col.").and_then(|n| n.parse::<u8>().ok()) {
            self.toggle_column(ui, i);
        } else if let Some(i) = c
            .strip_prefix("sort.")
            .and_then(|n| n.parse::<usize>().ok())
        {
            let last = if self.in_trash() {
                3
            } else {
                COLUMN_TITLES.len() - 1
            };
            self.cur.sort.column = i.min(last);
            self.resort(ui);
            self.remember();
        } else if let Some(i) = c.strip_prefix("action.").and_then(|n| n.parse().ok()) {
            self.run_action(ui, i);
        } else if let Some(i) = c.strip_prefix("default.").and_then(|n| n.parse().ok()) {
            self.set_default_app(ui, i);
        } else if rot_ui::open_with_choice(c).is_some() {
            self.open_with(ui, c);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        if matches!(
            cmd,
            Command::Copy
                | Command::Cut
                | Command::Trash
                | Command::Delete
                | Command::Rename
                | Command::Undo
                | Command::Redo
                | Command::Duplicate
                | Command::Link
                | Command::CopyPath
                | Command::BatchRename
                | Command::Extract
                | Command::Compress
                | Command::Permissions
                | Command::PaneCopy
                | Command::PaneMove
        ) && !self.files_focused(ui)
        {
            return;
        }
        match cmd {
            Command::Quit => self.request_quit(ui),
            Command::Close => {
                if self.tabs.len() > 1 {
                    self.close_tab(ui, self.tab);
                } else {
                    self.request_quit(ui);
                }
            }
            Command::TabNew => self.open_tab(ui),
            Command::TabRestore => self.restore_tab(ui),
            Command::TabNext => self.step_tab(ui, true),
            Command::TabPrev => self.step_tab(ui, false),
            Command::PaneToggle => self.toggle_split(ui),
            Command::PaneSwitch => self.switch_pane(ui),
            Command::PaneCopy => self.send_to_other_pane(ui, false),
            Command::PaneMove => self.send_to_other_pane(ui, true),
            Command::DropCopy => self.drop_chosen(ui, false),
            Command::DropMove => self.drop_chosen(ui, true),
            Command::Back => {
                if self.cur.hpos > 0 {
                    self.go_history(ui, self.cur.hpos - 1);
                }
            }
            Command::Forward => self.go_history(ui, self.cur.hpos + 1),
            Command::Up => {
                if matches!(self.cur.loc, Loc::Search(_)) {
                    if let Some(root) = self.base_dir().map(Path::to_path_buf) {
                        self.go(ui, Loc::Dir(root), true);
                    }
                } else if let Some(parent) = self.cur_dir().and_then(Path::parent) {
                    let from = self.cur_dir().map(Path::to_path_buf);
                    let parent = parent.to_path_buf();
                    self.go(ui, Loc::Dir(parent), true);
                    self.cur.select_after.extend(from);
                }
            }
            Command::Home => self.go(ui, Loc::Dir(self.env.home.clone()), true),
            Command::GoTrash => self.go(ui, Loc::Trash, true),
            Command::Location => self.edit_location(ui),
            Command::ZoomIn => self.set_zoom(ui, self.zoom.saturating_add(1)),
            Command::ZoomOut => self.set_zoom(ui, self.zoom.saturating_sub(1)),
            Command::ZoomReset => self.set_zoom(ui, ZOOM_DEFAULT),
            Command::Toolbar => self.toolbar_view.toggle(ui, self.tools, self.menu),
            Command::Find => ui.set_focus(Some(self.search.id())),
            Command::Hidden => self.set_hidden(ui, !self.cur.show_hidden),
            Command::FoldersFirst => {
                self.cur.sort.folders_first = !self.cur.sort.folders_first;
                self.resort(ui);
            }
            Command::ViewList => {
                self.set_view(ui, View::List);
                self.remember();
            }
            Command::ViewIcons => {
                self.set_view(ui, View::Icons);
                self.remember();
            }
            Command::ViewCompact => {
                self.set_view(ui, View::Compact);
                self.remember();
            }
            Command::Refresh => {
                self.rebuild_places(ui);
                self.refresh_devices(ui);
                self.reload(ui);
            }
            Command::Undo => self.undo_last(ui, Mode::Undoing),
            Command::Redo => self.undo_last(ui, Mode::Redoing),
            Command::NewFile => self.new_file(ui),
            Command::NewWindow => self.new_window(ui, None),
            Command::NewWindowItem => {
                let t = self.ctx_target.clone();
                self.new_window(ui, t);
            }
            Command::Duplicate => self.duplicate(ui),
            Command::Link => self.make_link(ui),
            Command::CopyPath => self.copy_path(ui),
            Command::SelectPattern => self.select_pattern(ui),
            Command::SelectInvert => self.select_invert(ui),
            Command::BatchRename => self.batch_rename(ui),
            Command::Extract => self.extract(ui),
            Command::Compress => self.compress(ui),
            Command::Permissions => self.permissions(ui),
            Command::Search => self.search(ui),
            Command::Eject => self.eject(ui),
            Command::Connect => self.connect_dialog(ui),
            Command::OpenParent => self.open_parent(ui),
            Command::SelectAll => {
                let keys = self.cur.rows.borrow().keys();
                self.select_keys(ui, &keys);
                self.update_status(ui);
            }
            Command::Copy => self.clip_selection(ui, ClipOp::Copy),
            Command::Cut => self.clip_selection(ui, ClipOp::Cut),
            Command::Paste => {
                self.paste_into = None;
                self.start_paste(ui);
            }
            Command::PasteInto => {
                self.paste_into = self.ctx_target.clone();
                self.start_paste(ui);
            }
            Command::NewFolder => self.new_folder(ui),
            Command::Rename => {
                if self.selected_keys(ui).len() > 1 {
                    self.batch_rename(ui);
                } else {
                    self.rename(ui);
                }
            }
            Command::Trash => self.trash_selection(ui),
            Command::Delete => self.delete_selection(ui),
            Command::Restore => self.restore_selection(ui),
            Command::EmptyTrash => self.ask_empty_trash(ui),
            Command::Open => self.open_selection(ui),
            Command::Terminal => self.open_terminal(ui, None),
            Command::TerminalItem => {
                let t = self.ctx_target.clone();
                self.open_terminal(ui, t);
            }
            Command::Properties => self.properties(ui),
            Command::Bookmark => self.toggle_bookmark(ui),
            Command::SortAsc | Command::SortDesc => {
                self.cur.sort.desc = cmd == Command::SortDesc;
                self.resort(ui);
                self.remember();
            }
        }
    }

    fn set_hidden(&mut self, ui: &mut Ui, on: bool) {
        self.cur.show_hidden = on;
        self.edit_rows(ui, |r| {
            r.show_hidden = on;
            r.reindex();
        });
        ui.update(self.menu, |m| m.set_checked(Command::Hidden.name(), on));
        self.update_status(ui);
    }

    fn resort(&mut self, ui: &mut Ui) {
        let sort = self.cur.sort;
        let grouped = sort.group != Group::None && self.cur.mode != TableMode::Trash;
        ui.update(self.cur.table, |t| {
            t.set_sort(Some((sort.column, sort_dir(sort))));
            t.set_grouped(grouped);
            true
        });
        self.edit_rows(ui, |r| r.resort(sort));
        if !self.foreign {
            ui.update(self.menu, |m| {
                let a = m.set_checked(&format!("sort.{}", sort.column), true);
                let b = m.set_checked(if sort.desc { "sort.desc" } else { "sort.asc" }, true);
                let c = m.set_checked(Command::FoldersFirst.name(), sort.folders_first);
                let d = m.set_checked(&format!("group.{}", sort.group.name()), true);
                a | b | c | d
            });
        }
    }

    fn filter_changed(&mut self, ui: &mut Ui) {
        let text = ui.get(self.search).map(|s| s.value().to_string());
        let Some(text) = text else { return };
        self.edit_rows(ui, |r| r.set_filter(&text));
        self.update_status(ui);
    }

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

    fn new_folder(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            self.say(ui, "Folders cannot be created in the Trash.");
            return;
        };
        self.probe(ui, "new-folder", move || {
            let mut name = "New folder".to_string();
            let mut n = 2;
            while dir.join(&name).symlink_metadata().is_ok() {
                name = format!("New folder {n}");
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
        if self.cur.view != View::Icons {
            let key = it.key();
            let started = ui.update(self.cur.table, |t| t.begin_edit(key, 0));
            if started {
                ui.set_focus(Some(self.cur.table.id()));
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

    fn renamed(&mut self, ui: &mut Ui, from: PathBuf, name: &str) {
        if let Err(why) = rot_ui::valid_file_name(name) {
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
        let d = MessageDialog::confirm(
            "Delete permanently",
            format!(
                "Permanently delete {}? This cannot be undone.",
                fmt::count(n, "item", "items")
            ),
            format!("Delete {}", fmt::count(n, "item", "items")),
        )
        .destructive();
        self.confirm(ui, d, lines, Tag::Delete(paths));
    }

    fn confirm(
        &mut self,
        ui: &mut Ui,
        mut d: MessageDialog,
        lines: Vec<String>,
        tag: Tag,
    ) -> DialogId {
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
            self.run(ui, Command::GoTrash);
            return;
        }
        let n = self.cur.rows.borrow().all.len();
        if n == 0 {
            self.say(ui, "The Trash is already empty.");
            return;
        }
        let d = MessageDialog::confirm(
            "Empty trash",
            format!(
                "Permanently delete all {} in the Trash? This cannot be undone.",
                fmt::count(n, "item", "items")
            ),
            "Empty trash",
        )
        .destructive();
        self.confirm(
            ui,
            d,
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

    fn open_with(&mut self, ui: &mut Ui, command: &str) {
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            return;
        }
        if let Some(Err(e)) = self.open_with.launch(command, &paths) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn fill_open_with(&mut self, item: Option<&Item>) {
        match (&self.apps, item) {
            (Some(apps), Some(it)) if !it.is_dir && !self.in_trash() => {
                self.open_with.set(&self.db, apps, &it.mime, &[]);
                self.ctx_mime = Some(it.mime.to_string());
            }
            _ => {
                self.open_with.clear();
                self.ctx_mime = None;
            }
        }
    }

    fn sync_open_with(&mut self, ui: &mut Ui) {
        let sel = self.selected(ui);
        let single = match sel.as_slice() {
            [one] => Some(one),
            _ => None,
        };
        self.fill_open_with(single);
        ui.update(self.menu, |m| self.open_with.sync(m));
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

    fn toggle_bookmark(&mut self, ui: &mut Ui) {
        let Some(dir) = self.cur_dir().map(Path::to_path_buf) else {
            return;
        };

        let text =
            rot_sys::fsutil::read_capped(&places::bookmarks_path(&self.env.config_home), 1 << 20)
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
        let can_chown = !self.in_trash();
        let dialog = ui.open_dialog_tagged(
            dialogs::properties(&title, first, &values, can_chown),
            Tag::Props,
        );
        self.props = Some(PropsOpen {
            paths: paths.clone(),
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

    fn action_items(&self, target: ActionTarget, sel: &[Item]) -> Vec<MenuItem> {
        self.cfg
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| actions::applies(a, target, sel))
            .map(|(i, a)| MenuItem::new(a.name.replace('&', "&&"), format!("action.{i}")))
            .collect()
    }

    fn context_menu(&mut self, ui: &mut Ui, key: Option<u64>) -> Menu {
        let sel = self.selected(ui);
        let trash = self.in_trash();
        let searching = matches!(self.cur.loc, Loc::Search(_));
        self.ctx_target = None;
        self.ctx_mime = None;
        self.open_with.clear();
        let mut v: Vec<MenuItem> = Vec::new();
        if key.is_none() || sel.is_empty() {
            if trash {
                v.push(MenuItem::new("&Empty trash…", Command::EmptyTrash));
                v.push(MenuItem::separator());
            } else if searching {
                v.push(MenuItem::new("&Search subfolders again…", Command::Search));
                v.push(MenuItem::separator());
                v.push(MenuItem::new("Select &all", Command::SelectAll));
            } else {
                v.push(MenuItem::new("New &folder", Command::NewFolder));
                v.push(MenuItem::new("New fi&le", Command::NewFile));
                v.push(MenuItem::new("&Paste", Command::Paste));
                v.push(MenuItem::new("&Undo", Command::Undo));
                v.push(MenuItem::separator());
                v.push(MenuItem::new("Open &terminal here", Command::Terminal));
                v.push(MenuItem::new("&Search subfolders…", Command::Search));
                let extra = self.action_items(ActionTarget::Empty, &[]);
                if !extra.is_empty() {
                    v.push(MenuItem::separator());
                    v.extend(extra);
                }
                v.push(MenuItem::separator());
                v.push(MenuItem::new("Select &all", Command::SelectAll));
                v.push(MenuItem::new("Select by &Pattern…", Command::SelectPattern));
                v.push(MenuItem::new("&Invert selection", Command::SelectInvert));
            }
            v.push(MenuItem::new("&Refresh", Command::Refresh));
            if !trash && !searching {
                v.push(MenuItem::separator());
                v.push(MenuItem::new("P&roperties", Command::Properties));
            }
            return Menu::new(v);
        }
        if trash {
            v.push(MenuItem::new("&Restore", Command::Restore));
            v.push(MenuItem::new("&Delete permanently…", Command::Delete));
            v.push(MenuItem::separator());
            v.push(MenuItem::new("P&roperties", Command::Properties));
            return Menu::new(v);
        }
        let single = match sel.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        v.push(MenuItem::new("&Open", Command::Open));
        if let Some(it) = &single
            && !it.is_dir
        {
            self.fill_open_with(Some(it));
            if !self.open_with.entries().is_empty() {
                v.push(MenuItem::submenu("Open &with", self.open_with.menu()));
                let defaults: Vec<MenuItem> = self
                    .open_with
                    .entries()
                    .iter()
                    .enumerate()
                    .map(|(i, e)| MenuItem::new(e.name.replace('&', "&&"), format!("default.{i}")))
                    .collect();
                v.push(MenuItem::submenu(
                    "Set default &application",
                    Menu::new(defaults),
                ));
            }
        }
        if let Some(it) = &single
            && it.is_dir
        {
            self.ctx_target = Some(it.path.clone());
            v.push(MenuItem::new("Open in new &window", Command::NewWindowItem));
            v.push(MenuItem::new("Open &terminal here", Command::TerminalItem));
        }
        if searching && single.is_some() {
            v.push(MenuItem::new(
                "Open containing &folder",
                Command::OpenParent,
            ));
        }
        let extra = self.action_items(ActionTarget::Selection, &sel);
        if !extra.is_empty() {
            v.push(MenuItem::separator());
            v.extend(extra);
        }
        v.push(MenuItem::separator());
        v.push(MenuItem::new("Cu&t", Command::Cut));
        v.push(MenuItem::new("&Copy", Command::Copy));
        if single.as_ref().is_some_and(|i| i.is_dir) {
            v.push(MenuItem::new("&Paste into folder", Command::PasteInto));
        }
        v.push(MenuItem::new("Copy pat&h", Command::CopyPath));
        v.push(MenuItem::separator());
        if single.is_some() {
            v.push(MenuItem::new("&Rename…", Command::Rename));
        } else {
            v.push(MenuItem::new("&Rename several…", Command::BatchRename));
        }
        v.push(MenuItem::new("D&uplicate", Command::Duplicate));
        v.push(MenuItem::new("Make &link", Command::Link));
        v.push(MenuItem::new("Move to &Trash", Command::Trash));
        v.push(MenuItem::new("&Delete permanently…", Command::Delete));
        v.push(MenuItem::separator());
        if sel
            .iter()
            .all(|i| !i.is_dir && archive::is_archive(&i.name))
        {
            v.push(MenuItem::new("E&xtract Here", Command::Extract));
        }
        v.push(MenuItem::new("Co&mpress", Command::Compress));
        v.push(MenuItem::new("Permissi&ons…", Command::Permissions));
        v.push(MenuItem::new("P&roperties", Command::Properties));
        Menu::new(v)
    }

    fn undo_last(&mut self, ui: &mut Ui, mode: Mode) {
        let task = if mode == Mode::Undoing {
            self.undo.pop()
        } else {
            self.redo.pop()
        };
        match task {
            Some(t) => self.enqueue_as(ui, t, mode),
            None => self.say(
                ui,
                if mode == Mode::Undoing {
                    "Nothing to undo."
                } else {
                    "Nothing to redo."
                },
            ),
        }
    }

    fn browse_only(&mut self, ui: &mut Ui, what: &str) -> Option<PathBuf> {
        let dir = self.cur_dir().map(Path::to_path_buf);
        if dir.is_none() {
            self.say(ui, format!("{what} needs a folder: open one first."));
        }
        dir
    }

    fn new_file(&mut self, ui: &mut Ui) {
        let Some(dir) = self.browse_only(ui, "New file") else {
            return;
        };
        self.probe(ui, "new-file", move || {
            let mut name = "New file".to_string();
            let mut n = 2;
            while dir.join(&name).symlink_metadata().is_ok() {
                name = format!("New file {n}");
                n += 1;
            }
            Msg::FreeFile { dir, name }
        });
    }

    fn ask_file_name(&mut self, ui: &mut Ui, dir: PathBuf, name: String) {
        let spec = dialogs::ask_name(
            "New file",
            format!("Create an empty file in {}.", dir.display()),
            &name,
            0..name.len(),
            "Create",
        );
        ui.open_dialog_tagged(spec, Tag::NewFile { dir });
    }

    fn duplicate(&mut self, ui: &mut Ui) {
        let Some(dir) = self.browse_only(ui, "Duplicate") else {
            return;
        };
        let paths = self.selected_paths(ui);
        if !paths.is_empty() {
            self.enqueue(
                ui,
                Task::Copy {
                    srcs: paths,
                    dest: dir,
                },
            );
        }
    }

    fn make_link(&mut self, ui: &mut Ui) {
        let Some(dir) = self.browse_only(ui, "Make link") else {
            return;
        };
        let targets = self.selected_paths(ui);
        if !targets.is_empty() {
            self.enqueue(ui, Task::Link { targets, dir });
        }
    }

    fn copy_path(&mut self, ui: &mut Ui) {
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            return;
        }
        ui.set_clipboard(clipboard::offer_text(&paths));
        self.say(ui, "Copied the path as text.");
    }

    fn select_pattern(&mut self, ui: &mut Ui) {
        ui.open_dialog_tagged(dialogs::pattern(), Tag::Pattern);
    }

    fn selected_by_pattern(&mut self, ui: &mut Ui, pattern: &str) {
        let keys: Vec<u64> = {
            let rows = self.cur.rows.borrow();
            (0..rows.len())
                .filter_map(|r| rows.get(r))
                .filter(|i| rot_ui::glob_match(pattern, &i.name))
                .map(Item::key)
                .collect()
        };
        self.select_keys(ui, &keys);
        self.update_status(ui);
    }

    fn select_invert(&mut self, ui: &mut Ui) {
        let chosen = self.selected_keys(ui);
        let keys: Vec<u64> = self
            .cur
            .rows
            .borrow()
            .keys()
            .into_iter()
            .filter(|k| !chosen.contains(k))
            .collect();
        self.select_keys(ui, &keys);
        self.update_status(ui);
    }

    fn batch_rename(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            self.say(ui, "Restore items before renaming them.");
            return;
        }
        let paths = self.selected_paths(ui);
        if paths.is_empty() {
            self.say(ui, "Select the items to rename.");
            return;
        }
        ui.open_dialog_tagged(crate::batch::dialog(paths.clone()), Tag::Batch { paths });
    }

    fn batch_renamed(&mut self, ui: &mut Ui, paths: Vec<PathBuf>, r: &DialogResult) {
        let plan = crate::batch::plan(&r.values);
        match rename::pairs(&plan, &paths) {
            Ok(p) if p.is_empty() => self.say(ui, "No names would change."),
            Ok(p) => self.enqueue(ui, Task::Renames(rename::ordered(p))),
            Err(why) => self.problem(ui, format!("Not renamed: {why}")),
        }
    }

    fn permissions(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            return;
        }
        let paths = self.selected_paths(ui);
        let Some(first) = paths.first() else {
            self.say(ui, "Select the items to change.");
            return;
        };
        let first = first.clone();
        self.probe(ui, "mode", move || {
            let mode = std::fs::metadata(first)
                .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
                .unwrap_or(0o644);
            Msg::Mode { paths, mode }
        });
    }

    fn permissions_set(&mut self, ui: &mut Ui, paths: Vec<PathBuf>, r: &DialogResult) {
        let mode = dialogs::mode_of(r);
        self.enqueue(
            ui,
            Task::Chmod {
                paths,
                set: mode,
                clear: 0o777,
                recursive: r.bool(dialogs::RECURSIVE).unwrap_or(false),
            },
        );
    }

    fn ask_owner(&mut self, ui: &mut Ui, paths: Vec<PathBuf>) {
        let Some(first) = paths.first().cloned() else {
            return;
        };
        self.probe(ui, "owner", move || {
            let (owner, group) = std::fs::metadata(first)
                .map(|m| {
                    (
                        props::user_name(std::os::unix::fs::MetadataExt::uid(&m)),
                        props::group_name(std::os::unix::fs::MetadataExt::gid(&m)),
                    )
                })
                .unwrap_or_default();
            Msg::Owner {
                paths,
                owner,
                group,
            }
        });
    }

    fn owner_set(&mut self, ui: &mut Ui, paths: Vec<PathBuf>, r: &DialogResult) {
        let owner = r
            .text(dialogs::OWNER)
            .unwrap_or_default()
            .trim()
            .to_string();
        let group = r
            .text(dialogs::GROUP)
            .unwrap_or_default()
            .trim()
            .to_string();
        let Some(spec) = crate::chown::spec(&owner, &group) else {
            self.problem(
                ui,
                "Owner not changed: give an owner, a group or both, without spaces or colons.",
            );
            return;
        };
        self.enqueue(
            ui,
            Task::Chown {
                paths,
                spec,
                recursive: r.bool(dialogs::RECURSIVE).unwrap_or(false),
            },
        );
    }

    fn extract(&mut self, ui: &mut Ui) {
        let sel = self.selected(ui);
        if sel.is_empty()
            || !sel
                .iter()
                .all(|i| !i.is_dir && archive::is_archive(&i.name))
        {
            self.say(ui, "Select one or more archives to extract.");
            return;
        }
        self.enqueue(ui, Task::Extract(sel.into_iter().map(|i| i.path).collect()));
    }

    fn compress(&mut self, ui: &mut Ui) {
        if self.in_trash() {
            return;
        }
        let paths = self.selected_paths(ui);
        let same = paths
            .first()
            .and_then(|f| f.parent())
            .is_some_and(|d| paths.iter().all(|p| p.parent() == Some(d)));
        if !same {
            self.say(ui, "Select items from one folder to compress.");
            return;
        }
        match archive::archive_path(&paths, &self.cfg.explorer.archive_format) {
            Some(archive) => self.enqueue(
                ui,
                Task::Compress {
                    srcs: paths,
                    archive,
                },
            ),
            None => self.say(ui, "Select items to compress."),
        }
    }

    fn search(&mut self, ui: &mut Ui) {
        let Some(root) = self.base_dir().map(Path::to_path_buf) else {
            self.say(ui, "Open a folder to search in.");
            return;
        };
        ui.open_dialog_tagged(
            dialogs::search(&root.display().to_string()),
            Tag::Search { root },
        );
    }

    fn search_started(&mut self, ui: &mut Ui, root: PathBuf, r: &DialogResult) {
        let text = r
            .text(dialogs::QUERY)
            .unwrap_or_default()
            .trim()
            .to_string();
        if text.is_empty() {
            return;
        }
        let q = search::Query {
            root,
            text,
            content: r.bool(dialogs::CONTENT).unwrap_or(false),
        };
        self.go(ui, Loc::Search(q), true);
    }

    fn connect_dialog(&mut self, ui: &mut Ui) {
        ui.open_dialog_tagged(dialogs::connect(), Tag::Connect);
    }

    fn connect_to(
        &mut self,
        ui: &mut Ui,
        target: Target,
        password: Option<rot_sys::secret::Secret>,
        remember: bool,
    ) {
        let mounts = self.mount_list.clone();
        let existing = self
            .cfg
            .servers
            .iter()
            .any(|s| Target::parse(&s.url, "").is_ok_and(|t| t == target));
        self.say(ui, format!("Connecting to {}…", target.label()));
        self.probe(ui, "connect", move || {
            let supplied = password.filter(|p| !p.is_empty());
            let password = supplied.clone().or_else(|| connect::recall(&target));
            let result = connect::connect(&target, password.as_ref(), &mounts);
            let mut save = None;
            if result.is_ok() && remember {
                if let Some(p) = &supplied {
                    let _ = connect::remember(&target, p);
                }
                if !existing {
                    save = Some(Server {
                        name: target.label(),
                        url: target.url(),
                    });
                }
            }
            Msg::Connected { result, save }
        });
    }

    fn save_server(&mut self, ui: &mut Ui, server: Server) {
        let mut all = self.cfg.servers.clone();
        all.push(server);
        let rows: Vec<toml::Value> = all
            .iter()
            .map(|s| {
                let mut t = toml::Table::new();
                t.insert("name".into(), toml::Value::String(s.name.clone()));
                t.insert("url".into(), toml::Value::String(s.url.clone()));
                toml::Value::Table(t)
            })
            .collect();
        match self
            .component
            .set_value("servers", toml::Value::Array(rows))
        {
            Ok(()) => self.cfg.servers = all,
            Err(e) => self.problem(ui, format!("The server could not be saved: {e:#}")),
        }
    }

    fn eject(&mut self, ui: &mut Ui) {
        let from_sidebar = if ui.focused() == Some(self.sidebar.id()) {
            ui.get(self.sidebar)
                .and_then(|l| l.value())
                .and_then(|i| self.places.get(i))
                .and_then(|p| p.mount.clone())
        } else {
            None
        };
        let here = self.base_dir().map(Path::to_path_buf);
        let found = from_sidebar.or_else(|| {
            let here = here?;
            self.mount_list
                .iter()
                .filter(|m| m.mountpoint != Path::new("/") && here.starts_with(&m.mountpoint))
                .max_by_key(|m| m.mountpoint.as_os_str().len())
                .cloned()
        });
        let Some(m) = found else {
            self.say(ui, "This folder is not on a drive that can be unmounted.");
            return;
        };
        if self
            .base_dir()
            .is_some_and(|d| d.starts_with(&m.mountpoint))
        {
            let home = self.env.home.clone();
            self.go(ui, Loc::Dir(home), true);
        }
        self.say(ui, format!("Unmounting {}…", m.label));
        self.probe(ui, "eject", move || Msg::Ejected(places::unmount(&m)));
    }

    fn run_action(&mut self, ui: &mut Ui, i: usize) {
        let Some(a) = self.cfg.actions.get(i).cloned() else {
            return;
        };
        let files = self.selected_paths(ui);
        let dir = self
            .base_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.env.home.clone());
        if let Err(e) = actions::run(&a, &files, &dir) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn new_window(&mut self, ui: &mut Ui, dir: Option<PathBuf>) {
        let Some(dir) = dir.or_else(|| self.base_dir().map(Path::to_path_buf)) else {
            return;
        };
        let argv = vec!["rot-explorer".to_string(), dir.display().to_string()];
        if let Err(e) = rot_desktop::launch::launch(&argv, None) {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn open_parent(&mut self, ui: &mut Ui) {
        let sel = self.selected_paths(ui);
        if let [one] = sel.as_slice()
            && let Some(parent) = one.parent()
        {
            self.go(ui, Loc::Dir(parent.to_path_buf()), true);
            self.cur.select_after.push(one.clone());
        }
    }

    fn set_default_app(&mut self, ui: &mut Ui, i: usize) {
        let (Some(entry), Some(mime)) = (
            self.open_with.entries().get(i).cloned(),
            self.ctx_mime.clone(),
        ) else {
            return;
        };
        match rot_desktop::mime::set_default(&entry.id, &[mime.as_str()]) {
            Ok(()) => self.say(ui, format!("{} now opens {mime} files.", entry.name)),
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn enqueue(&mut self, ui: &mut Ui, task: Task) {
        self.enqueue_as(ui, task, Mode::Fresh);
    }

    fn enqueue_as(&mut self, ui: &mut Ui, task: Task, mode: Mode) {
        if self.running.is_some() {
            self.queue.push_back((task, mode));
            let n = self.queue.len();
            self.say(ui, format!("Queued ({n} waiting)."));
        } else {
            self.spawn_task(ui, task, mode);
        }
    }

    fn spawn_task(&mut self, ui: &mut Ui, task: Task, mode: Mode) {
        self.next_id += 1;
        let id = self.next_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Answer>();
        self.running = Some(Running {
            id,
            task: task.clone(),
            mode,
            cancel: cancel.clone(),
            reply: tx,
        });
        let indefinite = matches!(
            task,
            Task::Extract(_) | Task::Compress { .. } | Task::Chown { .. }
        );
        self.set_progress(
            ui,
            format!("{}…", task.verb()),
            if indefinite { None } else { Some(0.0) },
        );
        let home = self.trash_dir();
        let (uid, hm) = (self.env.uid, self.env.home.clone());
        let started = self.spawn(ui, "operation", move |w| {
            let verb = task.verb();
            let c1 = cancel.clone();
            let cancelled = move || c1.load(Ordering::Relaxed);
            let c3 = cancel.clone();
            let stop = move || c3.load(Ordering::Relaxed);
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
            let e = Engine::new(verb, &cancelled, &mut progress, &mut ask, &home, uid);
            let out = match task {
                Task::Copy { srcs, dest } => e.copy(&srcs, &dest),
                Task::Move { srcs, dest } => e.move_to(&srcs, &dest),
                Task::Trash(p) => e.trash(&p),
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
                Task::Renames(p) => e.rename_many(&p),
                Task::Revert(steps) => e.revert(&steps),
                Task::Mkdir(p) => e.make_dir(&p),
                Task::MakeFile(p) => e.make_file(&p),
                Task::Link { targets, dir } => e.link(&targets, &dir),
                Task::Chmod {
                    paths,
                    set,
                    clear,
                    recursive,
                } => e.chmod(&paths, set, clear, recursive),
                Task::Chown {
                    paths,
                    spec,
                    recursive,
                } => crate::chown::run(&paths, &spec, recursive, &stop),
                Task::Extract(a) => archive::extract(&a, &stop),
                Task::Compress { srcs, archive } => archive::compress(&srcs, &archive, &stop),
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
        let Some(run) = self.running.take_if(|r| r.id == id) else {
            return;
        };
        let (stack, entry) = match (inverse(&run.task, &out), run.mode) {
            (Some(inv), Mode::Fresh) => {
                self.redo.clear();
                (Some(&mut self.undo), Some(inv))
            }
            (Some(inv), Mode::Undoing) => (Some(&mut self.redo), Some(inv)),
            (Some(inv), Mode::Redoing) => (Some(&mut self.undo), Some(inv)),
            (None, Mode::Undoing) if out.done == 0 => (Some(&mut self.undo), Some(run.task)),
            (None, Mode::Redoing) if out.done == 0 => (Some(&mut self.redo), Some(run.task)),
            (None, _) => (None, None),
        };
        if let (Some(stack), Some(entry)) = (stack, entry) {
            stack.push(entry);
            if stack.len() > UNDO_LIMIT {
                stack.remove(0);
            }
        }

        if let Some((d, _)) = self.conflict_dialog.take_if(|(_, op)| *op == id) {
            ui.close_dialog(d);
        }
        self.clear_progress(ui);
        let past = match verb {
            "Copying" => "Copied",
            "Moving" => "Moved",
            "Moving to Trash" => "Moved to Trash:",
            "Restoring" => "Restored",
            "Reverting" => "Reverted",
            "Renaming" => "Renamed",
            "Creating folder" | "Creating file" => "Created",
            "Linking" => "Linked",
            "Changing permissions" => "Changed permissions on",
            "Extracting" => "Extracted",
            "Compressing" => "Compressed",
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

        if let Some(dir) = self.cur_dir() {
            let here: Vec<PathBuf> = out
                .created
                .iter()
                .filter(|p| p.parent() == Some(dir))
                .cloned()
                .collect();
            if !here.is_empty() {
                self.cur.select_after = here;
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
        if verb == "Creating file" && self.cfg.explorer.open_new_file {
            for p in out.created.clone() {
                self.probe(ui, "open", move || {
                    Msg::Opened(
                        rot_desktop::launch::open_path(&p)
                            .err()
                            .map(|e| format!("{e:#}"))
                            .into_iter()
                            .collect(),
                    )
                });
            }
        }
        if let Some((next, mode)) = self.queue.pop_front() {
            self.spawn_task(ui, next, mode);
        } else if self.quitting {
            ui.quit();
        }
    }

    fn request_quit(&mut self, ui: &mut Ui) {
        let n = self.queue.len() + usize::from(self.running.is_some());
        if n == 0 {
            ui.quit();
            return;
        }
        if self.quit_dialog.is_some() {
            return;
        }
        let d = MessageDialog::confirm(
            "Quit",
            format!(
                "{} running. Quit anyway?",
                fmt::count(n, "operation is", "operations are")
            ),
            "Quit",
        );
        let d = self.confirm(
            ui,
            d,
            vec!["Cancel the running operations and remove their unfinished files".into()],
            Tag::Quit,
        );
        self.quit_dialog = Some(d);
    }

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
                if let Err(why) = rot_ui::valid_file_name(&name) {
                    self.problem(
                        ui,
                        format!("Folder not created: {why} Choose another name."),
                    );
                    return;
                }
                self.enqueue(ui, Task::Mkdir(dir.join(name)));
            }
            Tag::NewFile { dir } => {
                if !result.is(dialogs::OK) {
                    return;
                }
                let name = result.text(dialogs::NAME).unwrap_or_default().to_string();
                if let Err(why) = rot_ui::valid_file_name(&name) {
                    self.problem(ui, format!("File not created: {why} Choose another name."));
                    return;
                }
                self.enqueue(ui, Task::MakeFile(dir.join(name)));
            }
            Tag::Connect => {
                if result.is(dialogs::OK) {
                    let mut result = result;
                    let scheme = result
                        .text(dialogs::SCHEME)
                        .and_then(connect::Scheme::parse)
                        .unwrap_or(connect::Scheme::Sftp);
                    let port = result
                        .number(dialogs::PORT)
                        .and_then(|n| u16::try_from(n as i64).ok())
                        .filter(|p| *p > 0);
                    let target = Target::from_parts(
                        scheme,
                        result.text(dialogs::USER).unwrap_or_default(),
                        result.text(dialogs::HOST).unwrap_or_default(),
                        port,
                        result.text(dialogs::PATH).unwrap_or_default(),
                    );
                    let password = result
                        .take_text(dialogs::PASSWORD)
                        .map(rot_sys::secret::Secret::new);
                    let remember = result.bool(dialogs::REMEMBER).unwrap_or(false);
                    match target {
                        Ok(t) => self.connect_to(ui, t, password, remember),
                        Err(why) => self.problem(ui, why),
                    }
                }
            }
            Tag::Unlock { device } => {
                let mut result = result;
                if let (true, Some(pass)) = (
                    result.is(dialogs::OK),
                    result
                        .take_text(dialogs::PASSWORD)
                        .map(rot_sys::secret::Secret::new),
                ) {
                    self.say(ui, format!("Unlocking {device}…"));
                    self.probe(ui, "unlock", move || {
                        Msg::Mounted(places::unlock_and_mount(&device, &pass))
                    });
                }
            }
            Tag::Search { root } => {
                if result.is(dialogs::OK) {
                    self.search_started(ui, root, &result);
                }
            }
            Tag::Batch { paths } => {
                if result.is(dialogs::OK) {
                    self.batch_renamed(ui, paths, &result);
                }
            }
            Tag::Pattern => {
                if result.is(dialogs::OK) {
                    let p = result
                        .text(dialogs::PATTERN)
                        .unwrap_or_default()
                        .to_string();
                    self.selected_by_pattern(ui, &p);
                }
            }
            Tag::Chmod { paths } => {
                if result.is(dialogs::OK) {
                    self.permissions_set(ui, paths, &result);
                }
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
                    if result.is(dialogs::CHOWN) {
                        self.ask_owner(ui, p.paths);
                    }
                }
            }
            Tag::Chown { paths } => {
                if result.is(dialogs::OK) {
                    self.owner_set(ui, paths, &result);
                }
            }
        }
    }

    fn activated(&mut self, ui: &mut Ui, key: u64) {
        let Some(it) = self.cur.rows.borrow().item_of(key).cloned() else {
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
        self.cur.sort.column = col;
        self.cur.sort.desc = dir == SortDir::Desc;
        self.resort(ui);
        self.remember();
    }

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
            Some(loc) if loc != self.cur.loc => self.go(ui, loc, true),
            _ => {}
        }
    }

    fn complete_location(&mut self, ui: &mut Ui) {
        let text = ui
            .get(self.loc_edit)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let cwd = self
            .base_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.env.home.clone());
        let home = self.env.home.clone();
        self.probe(ui, "complete", move || {
            let done = crate::complete::complete(&text, &cwd, &home);
            Msg::Completed { asked: text, done }
        });
    }

    fn completed(&mut self, ui: &mut Ui, asked: &str, done: crate::complete::Completion) {
        let current = ui.get(self.loc_edit).map(|t| t.value().to_string());
        if current.as_deref() != Some(asked) {
            return;
        }
        let end = done.text.len();
        ui.update(self.loc_edit, |t| {
            t.set_value(done.text);
            t.select(end..end)
        });
        if done.matches.is_empty() {
            return;
        }
        let Some(b) = ui.bounds(self.loc_edit) else {
            return;
        };
        let items = done
            .matches
            .iter()
            .take(COMPLETIONS)
            .enumerate()
            .map(|(i, full)| {
                let name = full.trim_end_matches('/').rsplit('/').next().unwrap_or("");
                MenuItem::new(name.replace('&', "&&"), format!("loc.pick.{i}"))
            })
            .collect();
        self.completions = done.matches;
        ui.open_menu_at(rot_ui::Point { x: b.x0, y: b.y1 }, Menu::new(items), true);
    }

    fn completion_picked(&mut self, ui: &mut Ui, i: usize) {
        let Some(text) = self.completions.get(i).cloned() else {
            return;
        };
        let end = text.len();
        ui.update(self.loc_edit, |t| {
            t.set_value(text);
            t.select(end..end)
        });
        ui.set_focus(Some(self.loc_edit.id()));
    }

    fn located(&mut self, ui: &mut Ui, path: PathBuf, kind: Kind) {
        match kind {
            Kind::Folder => {
                let loc = Loc::Dir(path);
                if loc != self.cur.loc {
                    self.go(ui, loc, true);
                }
            }
            Kind::Other => {
                let parent = path
                    .parent()
                    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
                self.go(ui, Loc::Dir(parent), true);
                self.cur.select_after.push(path);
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

    fn apply_view_defaults(&mut self, ui: &mut Ui, old: &Config) {
        let (o, n) = (&old.explorer, &self.cfg.explorer);
        let hidden = (o.show_hidden != n.show_hidden).then_some(n.show_hidden);
        let view = (o.view != n.view).then(|| self.cfg.view());
        let columns = (o.columns != n.columns).then(|| self.cfg.columns());
        let column = (o.sort != n.sort).then(|| self.cfg.sort_column());
        let desc = (o.sort_desc != n.sort_desc).then_some(n.sort_desc);
        let first = (o.folders_first != n.folders_first).then_some(n.folders_first);
        let group = (o.group != n.group).then(|| self.cfg.group());
        if let Some(on) = hidden {
            self.set_hidden(ui, on);
        }
        if let Some(v) = view {
            self.set_view(ui, v);
        }
        if let Some(c) = columns {
            self.cur.shown = c;
            self.apply_columns(ui);
        }
        if column.is_some() || desc.is_some() || first.is_some() || group.is_some() {
            let sort = &mut self.cur.sort;
            sort.column = column.unwrap_or(sort.column);
            sort.desc = desc.unwrap_or(sort.desc);
            sort.folders_first = first.unwrap_or(sort.folders_first);
            sort.group = group.unwrap_or(sort.group);
            self.resort(ui);
        }
    }
}

impl App for Explorer {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        let mount_waker = waker.clone();
        self.mounts = MountWatch::spawn(move || mount_waker.send(Msg::Mounts)).ok();
        self.thumbs.set_waker(waker.clone());
        self.waker = Some(waker);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        self.spawn(ui, "apps", |_| {
            Msg::Apps(Arc::new(rot_desktop::load_apps()))
        });
        self.refresh_devices(ui);
        self.recall_view(ui);
        self.load(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Msg>() {
            Ok(m) => *m,
            Err(other) => {
                match other.downcast::<ThumbReady>() {
                    Ok(r) => {
                        self.thumbs.store(*r);
                        self.sync_views(ui);
                    }
                    Err(other) => {
                        if let Ok(f) = other.downcast::<rot_ui::JobFailed>() {
                            self.problem(ui, f.to_string());
                        }
                    }
                }
                return;
            }
        };
        match msg {
            Msg::Chunk { rev, items } => {
                self.on_pane(ui, rev, |e, ui| {
                    e.edit_rows(ui, |r| {
                        r.all.extend(items);
                        r.reindex();
                    });
                    e.update_status(ui);
                });
            }
            Msg::Listed { rev, error, space } => {
                self.on_pane(ui, rev, |e, ui| {
                    e.set_space(ui, space);
                    e.listed(ui, error);
                });
            }
            Msg::Changes {
                rev,
                removed,
                upserts,
                space,
            } => {
                self.on_pane(ui, rev, |e, ui| {
                    e.set_space(ui, space);
                    if e.cur.loaded {
                        e.apply_changes(ui, &removed, upserts);
                    } else {
                        e.cur.pending.push((removed, upserts));
                    }
                });
            }
            Msg::Relist { rev } => {
                self.on_pane(ui, rev, |e, ui| e.reload(ui));
            }
            Msg::Apps(a) => {
                self.apps = Some(a);
                self.sync_open_with(ui);
            }
            Msg::Spring { token } => self.spring_fired(ui, token),
            Msg::Mounts => {
                self.rebuild_places(ui);
                self.refresh_devices(ui);
            }
            Msg::Devices(d) => {
                self.devices = d;
                self.rebuild_places(ui);
            }
            Msg::Mounted(r) => match r {
                Ok(p) => self.go(ui, Loc::Dir(p), true),
                Err(why) => self.problem(ui, why),
            },
            Msg::Connected { result, save } => match result {
                Ok(path) => {
                    if let Some(server) = save {
                        self.save_server(ui, server);
                    }
                    self.rebuild_places(ui);
                    self.go(ui, Loc::Dir(path), true);
                }
                Err(why) => self.problem(ui, why),
            },
            Msg::Ejected(r) => {
                match r {
                    Ok(done) => self.say(ui, done),
                    Err(why) => self.problem(ui, why),
                }
                self.refresh_devices(ui);
            }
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
            Msg::FreeFile { dir, name } => self.ask_file_name(ui, dir, name),
            Msg::Located { path, kind } => self.located(ui, path, kind),
            Msg::Completed { asked, done } => self.completed(ui, &asked, done),
            Msg::Mode { paths, mode } => {
                ui.open_dialog_tagged(dialogs::permissions(mode), Tag::Chmod { paths });
            }
            Msg::Owner {
                paths,
                owner,
                group,
            } => {
                ui.open_dialog_tagged(dialogs::chown(&owner, &group), Tag::Chown { paths });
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

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        if ui.focused() == Some(self.loc_edit.id())
            && k.key == Key::Tab
            && k.mods == Default::default()
        {
            self.complete_location(ui);
            return true;
        }
        if ui.focused() == Some(self.search.id()) && k.key == Key::Down {
            ui.set_focus(Some(self.view_id()));
            return true;
        }
        false
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        let owner = match &e {
            Event::RowActivated(w, _)
            | Event::RowSelected(w, _)
            | Event::RowContext(w, ..)
            | Event::SortRequested(w, ..)
            | Event::HeaderContext(w, _)
            | Event::ColumnsChanged(w)
            | Event::CellEdited(w, ..)
            | Event::DragStarted(w, _)
            | Event::Dropped(w, ..) => Some(*w),
            _ => None,
        };
        if let Some(w) = owner {
            self.adopt(ui, w);
        }
        match e {
            Event::DragStarted(w, _) if self.is_view(w) => self.drag_started(ui),
            Event::Dropped(w, data, info) => self.dropped(ui, w, &data, info),
            Event::DragOver(w, at, _) => self.drag_over(ui, w, at),
            Event::DragLeave(_) => self.drag_left(ui),
            Event::HeaderContext(w, at) if w == self.cur.table.id() => {
                if self.cur.mode == TableMode::Details {
                    let menu = self.column_menu();
                    ui.open_menu_at(at, menu, false);
                }
            }
            Event::ColumnsChanged(w) if w == self.cur.table.id() => {
                self.read_columns(ui);
                self.sync_menus(ui);
                self.remember();
            }
            Event::TabCloseRequested(w, i) if w == self.tabs_bar.id() => self.close_tab(ui, i),
            Event::TabMoved(w, from, to) if w == self.tabs_bar.id() => self.tab_moved(from, to),
            Event::CloseRequested => self.request_quit(ui),
            Event::Cancel => {
                if self.editing_loc {
                    self.end_location_edit(ui, true);
                } else if matches!(self.cur.loc, Loc::Search(_)) && self.cur.hpos > 0 {
                    self.go_history(ui, self.cur.hpos - 1);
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
                self.sync_open_with(ui);
            }
            Event::SelectionChanged(w, i) if w == self.tabs_bar.id() => {
                let slot = self.tabs.get(i).map_or(0, |t| t.active);
                self.activate(ui, i, slot);
            }
            Event::SelectionChanged(w, i) => {
                if w == self.sidebar.id() {
                    match self.places.get(i).map(|p| &p.goto) {
                        Some(Goto::Loc(loc)) if *loc != self.cur.loc => {
                            let loc = loc.clone();
                            self.go(ui, loc, true);
                        }
                        Some(Goto::Server(server)) => {
                            let server = server.clone();
                            match Target::parse(&server.url, "") {
                                Ok(t) => self.connect_to(ui, t, None, false),
                                Err(why) => self.problem(ui, why),
                            }
                        }
                        Some(Goto::Locked(dev)) => {
                            let spec = dialogs::unlock(&dev.label);
                            let tag = Tag::Unlock {
                                device: dev.path.clone(),
                            };
                            ui.open_dialog_tagged(spec, tag);
                        }
                        Some(Goto::Device(dev)) => {
                            let dev = dev.clone();
                            self.say(ui, format!("Mounting {dev}…"));
                            self.probe(ui, "mount", move || {
                                Msg::Mounted(places::mount_device(&dev))
                            });
                        }
                        _ => {}
                    }
                } else if w == self.crumbs.id()
                    && let Some(p) = self.crumb_paths.get(i).cloned()
                {
                    self.go(ui, Loc::Dir(p), true);
                }
            }
            Event::SortRequested(w, c, d) if w == self.cur.table.id() => {
                self.sort_requested(ui, c, d)
            }
            Event::CellEdited(w, key, _, text) if w == self.cur.table.id() => {
                let from = self.cur.rows.borrow().item_of(key).map(|i| i.path.clone());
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

impl StatusReport for Explorer {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Explorer {
    type Command = Command;

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: rot_ui::about!("Explorer", "org.rot.Explorer"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let single_click = loaded.value.explorer.single_click != self.cfg.explorer.single_click;
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.apply_view_defaults(ui, &old);
        self.rebuild_places(ui);
        self.thumbs_on.set(self.cfg.explorer.thumbnails);
        self.sync_views(ui);
        self.bind_keys(ui);
        if single_click {
            let keys = self.selected_keys(ui);
            self.rebuild_table(ui, self.cur.mode);
            self.select_keys(ui, &keys);
            self.sync_views(ui);
        }
        match problem {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
    }
}
