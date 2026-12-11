use crate::cmd::Command;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rot_base::{Lru, round_step};
use rot_core::fmt;
use rot_desktop::Entry as AppEntry;
use rot_desktop::mime::MimeDb;
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, ButtonRole, Canvas, Cell, Change, ClipData, Column, ColumnWidth, ComboBox,
    Container, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, Event, FILE_OK,
    FileActions, FileDialog, FileOutcome, FindBar, Fit, IconGrid, Id, Image, JobFailed, KeyPress,
    Label, Layout, List, ListRow, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, MenuSpec, Message,
    Separator, Space, SpinBox, SplitPane, StatusBar, Table, TableModel, Tabs, Tone, ToolItem,
    Toolbar, ToolbarView, TreeCells, TreeData, TreeNode, Ui, Waker, WidgetId,
};

use crate::Start;
use crate::config::{self, Config};
use crate::engine::{
    self, Body, Field, FieldKind, Handle, Info, OutlineItem, PageEdit, Quarter, Rc4, Reply,
    Request, Target,
};
use crate::state::{self, Entry, State};
use crate::view::{ACTIVATED, ADVANCE, Action, Context, Mode, View};

const SELF_IDS: &[&str] = &["org.rot.Reader.desktop", "org.rot.Reader"];
const POLL: Duration = Duration::from_millis(150);
const MAX_PAGES: f64 = 1_000_000.0;
const MAX_ATTEMPTS: u8 = 3;
const CANCEL: u32 = 0;
const OK: u32 = 1;
const KEY_PAGE: &str = "page";
const KEY_PASSWORD: &str = "password";
const KEY_TEXT: &str = "text";
const NOTE_MARGIN: f32 = 36.0;
const EXTENSIONS: [&str; 17] = [
    "*.pdf", "*.epub", "*.mobi", "*.fb2", "*.xps", "*.oxps", "*.cbz", "*.svg", "*.html", "*.htm",
    "*.xhtml", "*.txt", "*.zip", "*.djvu", "*.djv", "*.ps", "*.eps",
];

const ZOOMS: [(&str, Fit); 10] = [
    ("Fit width", Fit::Width),
    ("Fit page", Fit::Fill),
    ("50%", Fit::Zoom(0.5)),
    ("75%", Fit::Zoom(0.75)),
    ("100%", Fit::Zoom(1.0)),
    ("125%", Fit::Zoom(1.25)),
    ("150%", Fit::Zoom(1.5)),
    ("200%", Fit::Zoom(2.0)),
    ("300%", Fit::Zoom(3.0)),
    ("400%", Fit::Zoom(4.0)),
];

const DOC_COMMANDS: [&str; 26] = [
    "refresh",
    "properties",
    "next_page",
    "previous_page",
    "first_page",
    "last_page",
    "goto_page",
    "zoom_in",
    "zoom_out",
    "zoom_reset",
    "fit_width",
    "fit_page",
    "rotate_left",
    "rotate_right",
    "dual",
    "layout.continuous",
    "layout.single",
    "night",
    "presentation",
    "find",
    "find_next",
    "find_previous",
    "bookmark",
    "copy",
    "select_all",
    "sidebar",
];

#[derive(Clone, Debug)]
enum Then {
    Nothing,
    Quit,
    Open(PathBuf),
    Reload,
    Print,
}

enum Tag {
    Goto,
    Print,
    Password,
    Field { page: usize, field: Field },
    Mark { page: usize, index: usize },
    DeletePages(Vec<usize>),
    Note { page: usize, at: (f32, f32) },
}

enum Msg {
    Apps(Arc<Vec<AppEntry>>),
    Poll(u64),
}

struct Flat {
    title: String,
    page: Option<usize>,
    uri: Option<String>,
    children: Vec<u64>,
}

#[derive(Default)]
struct OutlineCells {
    items: Vec<Flat>,
}

impl OutlineCells {
    fn load(&mut self, items: &[OutlineItem]) -> Vec<TreeNode> {
        self.items.clear();
        self.push(items).into_iter().map(|k| self.node(k)).collect()
    }

    fn push(&mut self, items: &[OutlineItem]) -> Vec<u64> {
        let mut keys = Vec::new();
        for it in items {
            let key = self.items.len() as u64;
            self.items.push(Flat {
                title: it.title.clone(),
                page: it.page,
                uri: it.uri.clone(),
                children: Vec::new(),
            });
            let kids = self.push(&it.children);
            if let Some(f) = self.items.get_mut(key as usize) {
                f.children = kids;
            }
            keys.push(key);
        }
        keys
    }

    fn node(&self, key: u64) -> TreeNode {
        if self
            .items
            .get(key as usize)
            .is_some_and(|f| !f.children.is_empty())
        {
            TreeNode::branch(key)
        } else {
            TreeNode::leaf(key)
        }
    }

    fn children(&self, key: u64) -> Vec<TreeNode> {
        self.items
            .get(key as usize)
            .map(|f| f.children.iter().map(|k| self.node(*k)).collect())
            .unwrap_or_default()
    }

    fn get(&self, key: u64) -> Option<&Flat> {
        self.items.get(key as usize)
    }
}

impl TreeCells for OutlineCells {
    fn cell(&self, key: u64, _column: usize) -> Cell<'_> {
        Cell::text(
            self.items
                .get(key as usize)
                .map_or("", |f| f.title.as_str()),
        )
    }
}

struct ThumbData {
    count: usize,
    images: Lru<usize, Image>,
    asked: RefCell<HashSet<usize>>,
    engine: Option<Handle>,
    edge: f32,
}

#[derive(Clone)]
struct ThumbModel(Rc<RefCell<ThumbData>>);

impl ThumbData {
    fn new(edge: f32, budget: usize) -> ThumbData {
        ThumbData {
            count: 0,
            images: Lru::new(budget),
            asked: RefCell::new(HashSet::new()),
            engine: None,
            edge,
        }
    }
}

impl TableModel for ThumbModel {
    fn len(&self) -> usize {
        self.0.borrow().count
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        Cell::number(row + 1)
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        let mut d = self.0.borrow_mut();
        if let Some(i) = d.images.get(&row) {
            return Some(i.clone());
        }
        if d.asked.borrow_mut().insert(row)
            && let Some(e) = &d.engine
        {
            e.send(Request::Thumb {
                page: row,
                edge: d.edge,
            });
        }
        None
    }
}

type Stamp = (u64, Option<std::time::SystemTime>);

fn stamp_of(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

struct Open {
    id: u64,
    path: PathBuf,
    name: String,
    size: u64,
    handle: Handle,
    info: Option<Info>,
    dirty: bool,
    attempts: u8,
    stamp: Option<Stamp>,
    pending: Option<Stamp>,
}

#[derive(Clone)]
struct PageState {
    page: usize,
    bookmarks: Vec<usize>,
    history: Vec<usize>,
    forward: Vec<usize>,
}

enum PageCommand {
    Earlier,
    Later,
    Turn(Quarter),
}

struct Searching {
    id: u64,
    hits: BTreeMap<usize, Vec<Rc4>>,
    order: Vec<(usize, usize)>,
    cur: Option<usize>,
    done: bool,
}

struct Saved {
    mode: Mode,
    dual: bool,
    fit: Fit,
    fullscreen: bool,
}

pub struct Reader {
    cfg: Config,
    component: Component,
    waker: Option<Waker>,
    start: Option<Start>,
    state: State,
    doc: Option<Open>,
    seq: u64,
    poll_token: u64,
    menu: Id<MenuBar>,
    tools: Id<Toolbar>,
    spin: Id<SpinBox>,
    total: Id<Label>,
    zoom_box: Id<ComboBox>,
    canvas: Id<Canvas<View>>,
    side: Id<SplitPane>,
    tree: Id<Table<TreeData<OutlineCells>>>,
    grid: Id<IconGrid<ThumbModel>>,
    marks: Id<List>,
    find: Id<FindBar>,
    status: Id<StatusBar>,
    notice: Id<Label>,
    recent: Id<List>,
    chrome: Vec<WidgetId>,
    thumbs: Rc<RefCell<ThumbData>>,
    search: Option<Searching>,
    search_seq: u64,
    history: Vec<usize>,
    forward: Vec<usize>,
    restore: Option<usize>,
    resume: Option<f32>,
    fullscreen: bool,
    presenting: bool,
    saved: Option<Saved>,
    side_on: bool,
    find_on: bool,
    em: f32,
    last_page: usize,
    last_level: f32,
    last_link: Option<Target>,
    unsaved: rot_ui::DirtyGuard<Then>,
    file_dialog: Option<DialogId>,
    save_dialog: Option<DialogId>,
    toolbar_view: ToolbarView,
    after_save: Option<Then>,
    ctx: Option<Context>,
    bookmarks: Vec<usize>,
    page_undo: Vec<PageState>,
    page_redo: Vec<PageState>,
    editing: bool,
    can_print: bool,
    files: FileActions,
    db: MimeDb,
    apps: Option<Arc<Vec<AppEntry>>>,
}

fn percent(level: f32) -> String {
    format!("{}%", round_step(f64::from(level) * 100.0, 1.0))
}

fn target_text(t: &Target) -> String {
    match t {
        Target::Page(p) => format!("Go to page {}", p + 1),
        Target::Uri(u) => u.clone(),
    }
}

fn fit_name(fit: Fit, level: f32) -> String {
    match fit {
        Fit::Width => config::ZOOM_FIT_WIDTH.to_string(),
        Fit::Fill => config::ZOOM_FIT_PAGE.to_string(),
        _ => format!("{}", round_step(f64::from(level) * 100.0, 0.1)),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn menu_bar(state: &State, cfg: &Config, toolbar: bool) -> MenuBar {
    let fit = cfg.fit();
    rot_ui::standard_menu_bar(MenuSpec {
        close: Some("Close document"),
        toolbar: Some(toolbar),
        zoom: true,
        fullscreen: true,
        file: vec![
            MenuItem::new("Open\u{2026}", Command::Open),
            rot_ui::recent_item(state.docs.iter().map(|e| e.path.as_str())),
            MenuItem::separator(),
            MenuItem::new("Save changes", Command::Save),
            MenuItem::new("Save as\u{2026}", Command::SaveAs),
            MenuItem::new("Refresh", Command::Refresh),
            MenuItem::new("Print\u{2026}", Command::Print),
            MenuItem::new("Properties", Command::Properties),
        ]
        .into_iter()
        .chain([MenuItem::separator()])
        .chain(FileActions::items())
        .collect(),
        edit: vec![
            MenuItem::new("Undo page change", Command::Undo),
            MenuItem::new("Redo page change", Command::Redo),
            MenuItem::separator(),
            MenuItem::new("Copy", Command::Copy),
            MenuItem::new("Select all", Command::SelectAll),
            MenuItem::separator(),
            MenuItem::new("Find\u{2026}", Command::Find),
            MenuItem::new("Find next", Command::FindNext),
            MenuItem::new("Find previous", Command::FindPrevious),
            MenuItem::separator(),
            MenuItem::new("Highlight selection", Command::Highlight),
            MenuItem::new("Add note\u{2026}", Command::AddNote),
            MenuItem::new("Delete annotation", Command::DeleteMark),
            MenuItem::separator(),
            MenuItem::submenu(
                "Page",
                Menu::new(vec![
                    MenuItem::new("Move earlier", Command::PageEarlier),
                    MenuItem::new("Move later", Command::PageLater),
                    MenuItem::new("Turn left", Command::PageTurnLeft),
                    MenuItem::new("Turn right", Command::PageTurnRight),
                    MenuItem::new("Delete\u{2026}", Command::PageDelete),
                ]),
            ),
        ],
        view: vec![
            MenuItem::new("Fit width", Command::FitWidth).radio(1, fit == Some(Fit::Width)),
            MenuItem::new("Fit page", Command::FitPage).radio(1, fit == Some(Fit::Fill)),
            MenuItem::separator(),
            MenuItem::new("Rotate left", Command::RotateLeft),
            MenuItem::new("Rotate right", Command::RotateRight),
            MenuItem::separator(),
            MenuItem::new("Continuous", Command::LayoutContinuous).radio(2, !cfg.paged()),
            MenuItem::new("Single page", Command::LayoutSingle).radio(2, cfg.paged()),
            MenuItem::new("Two pages", Command::Dual).checkable(cfg.reader.dual),
            MenuItem::separator(),
            MenuItem::new("Night mode", Command::Night).checkable(cfg.reader.night),
            MenuItem::new("Sidebar", Command::Sidebar).checkable(cfg.reader.sidebar),
            MenuItem::new("Presentation", Command::Presentation),
            MenuItem::separator(),
            MenuItem::new("Larger text", Command::TextLarger),
            MenuItem::new("Smaller text", Command::TextSmaller),
        ],
        menus: vec![(
            "Go".into(),
            vec![
                MenuItem::new("Next page", Command::NextPage),
                MenuItem::new("Previous page", Command::PreviousPage),
                MenuItem::new("First page", Command::FirstPage),
                MenuItem::new("Last page", Command::LastPage),
                MenuItem::new("Go to page\u{2026}", Command::GotoPage),
                MenuItem::separator(),
                MenuItem::new("Back", Command::Back),
                MenuItem::new("Forward", Command::Forward),
                MenuItem::separator(),
                MenuItem::new("Add bookmark", Command::Bookmark),
            ],
        )],
        ..MenuSpec::default()
    })
}

fn toolbar(cfg: &Config) -> Toolbar {
    let fit = cfg.fit();
    Toolbar::new(vec![
        ToolItem::new(Command::Open, "Open")
            .icon("document-open")
            .tooltip("Open a document"),
        ToolItem::new(Command::Sidebar, "Sidebar")
            .icon("sidebar-show-symbolic")
            .tooltip("Show or hide the sidebar")
            .toggle(cfg.reader.sidebar),
        ToolItem::separator(),
        ToolItem::new(Command::PreviousPage, "Previous")
            .icon("go-previous")
            .tooltip("Previous page"),
        ToolItem::new(Command::NextPage, "Next")
            .icon("go-next")
            .tooltip("Next page"),
        ToolItem::separator(),
        ToolItem::new(Command::ZoomOut, "Zoom out")
            .icon("zoom-out")
            .tooltip("Zoom out"),
        ToolItem::new(Command::ZoomIn, "Zoom in")
            .icon("zoom-in")
            .tooltip("Zoom in"),
        ToolItem::new(Command::FitWidth, "Fit width")
            .icon("format-justify-fill-symbolic")
            .tooltip("Fit the page width")
            .toggle(fit == Some(Fit::Width)),
        ToolItem::new(Command::FitPage, "Fit page")
            .icon("zoom-fit-best")
            .tooltip("Fit the whole page")
            .toggle(fit == Some(Fit::Fill)),
        ToolItem::new(Command::RotateRight, "Rotate")
            .icon("object-rotate-right")
            .tooltip("Rotate clockwise"),
        ToolItem::separator(),
        ToolItem::new(Command::Find, "Find")
            .icon("edit-find")
            .tooltip("Find in the document"),
        ToolItem::new(Command::Night, "Night")
            .icon("weather-clear-night")
            .tooltip("Night mode")
            .toggle(cfg.reader.night),
        ToolItem::new(Command::Presentation, "Present")
            .icon("x-office-presentation-symbolic")
            .tooltip("Presentation"),
    ])
}

impl Reader {
    pub fn build(
        ui: &mut Ui,
        loaded: rot_core::config::Loaded<Config>,
        component: Component,
        start: Start,
    ) -> Reader {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let state = state::load();
        let m = ui.theme().metrics;
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let toolbar_view = ToolbarView::load("reader");
        let menu = ui.add(
            root,
            menu_bar(&state, &cfg, toolbar_view.shown()),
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
        toolbar_view.apply(ui, tools);
        let spin = ui.add(bar, SpinBox::new(1.0, MAX_PAGES, 1.0), Layout::default());
        let total = ui.add(bar, Label::new("").tone(Tone::Muted), Layout::default());
        let zoom_box = ui.add(
            bar,
            ComboBox::new(ZOOMS.iter().map(|z| z.0), Some(0)),
            Layout::default(),
        );
        let sep = ui.add(root, Separator::horizontal(), Layout::default());
        let side = ui.add(
            root,
            SplitPane::side(&m).collapsed(!cfg.reader.sidebar),
            Layout::default().grow(1.0),
        );
        let side_tabs = ui.add(
            side,
            Tabs::new(["Outline", "Pages", "Bookmarks"]),
            Layout::default(),
        );
        let tree = ui.add(
            side_tabs,
            Table::new(
                vec![Column::new("Title").width(ColumnWidth::Fr(1.0))],
                TreeData::new(OutlineCells::default()),
            ),
            Layout::default().grow(1.0),
        );
        let thumbs = Rc::new(RefCell::new(ThumbData::new(m.icon_hero, cfg.cache_bytes())));
        let grid = ui.add(
            side_tabs,
            IconGrid::new(ThumbModel(thumbs.clone()))
                .multi(true)
                .icon_size(m.icon_xl2),
            Layout::default().grow(1.0),
        );
        let marks = ui.add(
            side_tabs,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default().grow(1.0),
        );
        let main = ui.add(
            side,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let stage = ui.add(main, Container::new(), Layout::overlay().grow(1.0));
        let canvas = ui.add(
            stage,
            Canvas::new(View::new(m.md, cfg.cache_bytes())).focusable(true),
            Layout::default(),
        );
        let notice = ui.add(
            stage,
            Label::new("Open a document to start reading.")
                .tone(Tone::Muted)
                .wrap(true),
            Layout::anchor(Align::Center, Align::Start).pad(Space::Lg),
        );
        let recent = ui.add(
            stage,
            List::new(Vec::new()).activate_on_click(true),
            Layout::anchor(Align::Center, Align::Center)
                .width(m.dialog_normal)
                .pad(Space::Lg),
        );
        let find = ui.add(main, FindBar::new(), Layout::default());
        ui.set_hidden(find, true);
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.accept_drops(root, &["text/uri-list"]);
        let mut r = Reader {
            em: cfg.reader.reflow_em,
            cfg,
            component,
            waker: None,
            start: Some(start),
            state,
            doc: None,
            seq: 0,
            poll_token: 0,
            menu,
            tools,
            spin,
            total,
            zoom_box,
            canvas,
            side,
            tree,
            grid,
            marks,
            find,
            status,
            notice,
            recent,
            chrome: vec![menu.id(), bar.id(), sep.id(), status.id(), side_tabs.id()],
            thumbs,
            search: None,
            search_seq: 0,
            history: Vec::new(),
            forward: Vec::new(),
            restore: None,
            resume: None,
            fullscreen: false,
            presenting: false,
            saved: None,
            side_on: false,
            find_on: false,
            last_page: 0,
            last_level: 0.0,
            last_link: None,
            unsaved: rot_ui::DirtyGuard::new(),
            file_dialog: None,
            save_dialog: None,
            toolbar_view,
            after_save: None,
            ctx: None,
            bookmarks: Vec::new(),
            page_undo: Vec::new(),
            page_redo: Vec::new(),
            editing: false,
            can_print: rot_desktop::printers::can_submit(),
            files: FileActions::new(SELF_IDS),
            db: MimeDb::load_system(),
            apps: None,
        };
        r.side_on = r.cfg.reader.sidebar;
        r.apply_config(ui);
        r.bind_keys(ui);
        r.sync_recent(ui);
        ui.set_focus(Some(r.canvas.id()));
        r.sync_all(ui);
        if let Some(p) = problem {
            r.problem(ui, p);
        }
        r
    }

    fn apply_config(&mut self, ui: &mut Ui) {
        let mode = if self.cfg.paged() {
            Mode::Single
        } else {
            Mode::Continuous
        };
        let (dual, first, night, fit, bytes) = (
            self.cfg.reader.dual,
            self.cfg.reader.dual_first_single,
            self.cfg.reader.night,
            self.cfg.fit().unwrap_or(Fit::Width),
            self.cfg.cache_bytes(),
        );
        self.with_view(ui, |v| {
            v.set_cache_bytes(bytes);
            v.configure(mode, dual, first);
            v.set_night(night);
            v.set_fit(fit);
        });
    }

    fn with_view<R>(&self, ui: &mut Ui, f: impl FnOnce(&mut View) -> R) -> Option<R> {
        let mut out = None;
        ui.update(self.canvas, |c| {
            out = Some(c.update(f));
            Change::Paint
        });
        out
    }

    fn read_view<R>(&self, ui: &Ui, f: impl FnOnce(&View) -> R) -> Option<R> {
        ui.get(self.canvas).map(|c| f(c.delegate()))
    }

    fn spawn<T, F>(&mut self, ui: &mut Ui, name: &str, job: F)
    where
        T: std::any::Any + Send,
        F: FnOnce() -> T + Send + 'static,
    {
        let Some(w) = self.waker.clone() else {
            return;
        };
        if let Err(e) = w.spawn_job(name, job) {
            self.problem(ui, format!("Cannot start the {name} worker: {e}."));
        }
    }

    fn schedule_poll(&mut self) {
        if let Some(w) = &self.waker {
            w.send_after(POLL, Msg::Poll(self.poll_token));
        }
    }

    fn has_doc(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.info.is_some())
    }

    fn pages(&self) -> usize {
        self.doc
            .as_ref()
            .and_then(|d| d.info.as_ref())
            .map_or(0, |i| i.pages)
    }

    fn is_pdf(&self) -> bool {
        self.doc
            .as_ref()
            .and_then(|d| d.info.as_ref())
            .is_some_and(|i| i.pdf)
    }

    fn page_state(&self, ui: &Ui) -> PageState {
        PageState {
            page: self.current(ui),
            bookmarks: self.bookmarks.clone(),
            history: self.history.clone(),
            forward: self.forward.clone(),
        }
    }

    fn restore_state(&mut self, ui: &mut Ui, state: PageState) {
        self.restore = Some(state.page);
        self.bookmarks = state.bookmarks;
        self.history = state.history;
        self.forward = state.forward;
        self.sync_bookmarks(ui);
    }

    fn selected_pages(&self, ui: &Ui) -> Vec<usize> {
        let mut pages: Vec<usize> = ui
            .get(self.grid)
            .map(|g| g.selected_keys().into_iter().map(|k| k as usize).collect())
            .unwrap_or_default();
        if pages.is_empty() {
            pages.push(self.current(ui));
        }
        pages.sort_unstable();
        pages
    }

    fn page_command(&mut self, ui: &mut Ui, command: PageCommand) {
        let selected = self.selected_pages(ui);
        let edit = match command {
            PageCommand::Earlier => selected
                .first()
                .filter(|p| **p > 0)
                .map(|p| PageEdit::Move {
                    from: *p,
                    to: p - 1,
                }),
            PageCommand::Later => {
                selected
                    .last()
                    .filter(|p| **p + 1 < self.pages())
                    .map(|p| PageEdit::Move {
                        from: *p,
                        to: p + 1,
                    })
            }
            PageCommand::Turn(toward) => Some(PageEdit::Turn {
                pages: selected,
                toward,
            }),
        };
        if let Some(edit) = edit {
            self.edit_pages(ui, edit);
        }
    }

    fn confirm_delete_pages(&mut self, ui: &mut Ui) {
        let pages = self.selected_pages(ui);
        if pages.len() >= self.pages() {
            self.problem(ui, "A document needs at least one page.");
            return;
        }
        let what = rot_core::fmt::count(pages.len(), "page", "pages");
        let spec = rot_ui::MessageDialog::confirm(
            "Delete pages",
            format!("Delete {what} from this document?"),
            "Delete",
        )
        .destructive()
        .change("The change can be undone until the document is closed.")
        .spec();
        ui.open_dialog_tagged(spec, Tag::DeletePages(pages));
    }

    fn edit_pages(&mut self, ui: &mut Ui, edit: PageEdit) {
        let state = self.page_state(ui);
        let target = edit.lands_on(state.page, self.pages());
        let Some(d) = &self.doc else { return };
        if !d.handle.send(Request::EditPage(edit.clone())) {
            return;
        }
        self.page_undo.push(state);
        self.page_redo.clear();
        self.remap_pages(ui, &edit);
        self.restore = Some(target);
        self.editing = true;
    }

    fn undo_pages(&mut self, ui: &mut Ui) {
        let Some(prior) = self.page_undo.pop() else {
            return;
        };
        let now = self.page_state(ui);
        if self
            .doc
            .as_ref()
            .is_some_and(|d| d.handle.send(Request::UndoPages))
        {
            self.page_redo.push(now);
            self.restore_state(ui, prior);
            self.editing = true;
        }
    }

    fn redo_pages(&mut self, ui: &mut Ui) {
        let Some(next) = self.page_redo.pop() else {
            return;
        };
        let now = self.page_state(ui);
        if self
            .doc
            .as_ref()
            .is_some_and(|d| d.handle.send(Request::RedoPages))
        {
            self.page_undo.push(now);
            self.restore_state(ui, next);
            self.editing = true;
        }
    }

    fn remap_pages(&mut self, ui: &mut Ui, edit: &PageEdit) {
        let map = |v: &mut Vec<usize>| *v = v.iter().filter_map(|p| edit.map(*p)).collect();
        map(&mut self.bookmarks);
        self.bookmarks.sort_unstable();
        self.bookmarks.dedup();
        map(&mut self.history);
        map(&mut self.forward);
        if let Some(s) = self.search.take()
            && s.done
        {
            let hits = s
                .hits
                .into_iter()
                .filter_map(|(p, r)| edit.map(p).map(|n| (n, r)))
                .collect();
            let order = s
                .order
                .into_iter()
                .filter_map(|(p, i)| edit.map(p).map(|n| (n, i)))
                .collect();
            self.search = Some(Searching { hits, order, ..s });
        }
        self.sync_bookmarks(ui);
    }

    fn current(&self, ui: &Ui) -> usize {
        self.read_view(ui, View::current).unwrap_or(0)
    }

    fn open_path(&mut self, ui: &mut Ui, path: PathBuf, page: Option<usize>) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        self.remember(ui);
        self.seq += 1;
        self.poll_token += 1;
        let handle = match engine::spawn(self.seq, path.clone(), waker) {
            Ok(h) => h,
            Err(e) => {
                self.problem(ui, format!("Cannot start the document engine: {e}."));
                return;
            }
        };
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        let name = file_name(&path);
        self.doc = Some(Open {
            id: self.seq,
            path: path.clone(),
            name: name.clone(),
            size,
            handle,
            info: None,
            dirty: false,
            attempts: 0,
            stamp: stamp_of(&path),
            pending: None,
        });
        self.with_view(ui, View::close);
        self.search = None;
        self.history.clear();
        self.page_undo.clear();
        self.page_redo.clear();
        self.forward.clear();
        self.restore = page;
        self.resume = None;
        let entry = self.state.find(&path).cloned();
        self.bookmarks = entry
            .as_ref()
            .map(|e| e.bookmarks.clone())
            .unwrap_or_default();
        if page.is_none()
            && self.cfg.reader.restore_position
            && let Some(e) = &entry
        {
            self.restore = Some(e.page);
        }
        if let Some(e) = &entry {
            if self.cfg.reader.restore_position || page.is_some() {
                let fit = config::parse_fit(&e.zoom);
                let rot = e.rotation;
                self.with_view(ui, |v| {
                    v.set_rotation(rot);
                    if let Some(f) = fit {
                        v.set_fit(f);
                    }
                });
            }
        } else {
            let fit = self.cfg.fit().unwrap_or(Fit::Width);
            self.with_view(ui, |v| {
                v.set_rotation(0);
                v.set_fit(fit);
            });
        }
        self.state.remember(Entry {
            path: path.to_string_lossy().into_owned(),
            page: self.restore.unwrap_or(0),
            zoom: entry.as_ref().map(|e| e.zoom.clone()).unwrap_or_default(),
            rotation: entry.as_ref().map_or(0, |e| e.rotation),
            bookmarks: self.bookmarks.clone(),
        });
        self.sync_recent(ui);
        ui.set_hidden(self.notice, false);
        ui.update(self.notice, |l| {
            l.set_text(format!("Opening {name}\u{2026}"))
        });
        ui.set_hidden(self.recent, true);
        self.sync_all(ui);
    }

    fn remember(&mut self, ui: &mut Ui) {
        let Some(d) = &self.doc else { return };
        if d.info.is_none() {
            return;
        }
        let path = d.path.to_string_lossy().into_owned();
        let Some((page, fit, level, rot)) =
            self.read_view(ui, |v| (v.current(), v.fit(), v.level(), v.rotation()))
        else {
            return;
        };
        self.state.remember(Entry {
            path,
            page,
            zoom: fit_name(fit, level),
            rotation: rot,
            bookmarks: self.bookmarks.clone(),
        });
        if let Err(e) = self.state.save() {
            self.problem(ui, format!("{e:#}"));
        }
    }

    fn close_doc(&mut self, ui: &mut Ui) {
        self.remember(ui);
        self.poll_token += 1;
        self.doc = None;
        self.search = None;
        self.with_view(ui, View::close);
        {
            let mut t = self.thumbs.borrow_mut();
            t.count = 0;
            t.images.clear();
            t.asked.borrow_mut().clear();
            t.engine = None;
        }
        ui.update(self.tree, |t| {
            t.update(|m| {
                m.set_roots(&[]);
            })
        });
        ui.update(self.marks, |l| l.set_rows(Vec::new()));
        ui.set_hidden(self.notice, false);
        ui.update(self.notice, |l| {
            l.set_text("Open a document to start reading.")
        });
        ui.set_hidden(self.recent, false);
        self.hide_find(ui);
        self.sync_recent(ui);
        self.sync_all(ui);
    }

    fn fail(&mut self, ui: &mut Ui, text: String) {
        let path = self.doc.as_ref().map(|d| d.path.clone());
        self.poll_token += 1;
        self.doc = None;
        self.with_view(ui, View::close);
        if let Some(p) = path {
            self.state.forget(&p);
            self.sync_recent(ui);
        }
        ui.set_hidden(self.notice, false);
        ui.update(self.notice, |l| l.set_text(text));
        ui.set_hidden(self.recent, false);
        self.sync_all(ui);
    }

    fn sync_recent(&mut self, ui: &mut Ui) {
        let rows: Vec<ListRow> = self
            .state
            .docs
            .iter()
            .map(|e| ListRow::new(file_name(Path::new(&e.path))).detail(e.path.clone()))
            .collect();
        ui.update(self.recent, |l| l.set_rows(rows));
        let docs = &self.state.docs;
        ui.update(self.menu, |m| {
            rot_ui::set_recent(m, docs.iter().map(|e| e.path.as_str()))
        });
    }

    fn engine_reply(&mut self, ui: &mut Ui, r: Reply) {
        if self.doc.as_ref().map(|d| d.id) != Some(r.doc) {
            return;
        }
        match r.body {
            Body::Locked => self.ask_password(ui),
            Body::Failed(e) => {
                let name = self
                    .doc
                    .as_ref()
                    .map(|d| d.name.clone())
                    .unwrap_or_default();
                self.fail(ui, format!("{name} cannot be opened: {e}"));
            }
            Body::Opened(info) => self.opened(ui, *info),
            Body::Sizes { start, sizes } => {
                self.with_view(ui, |v| v.set_sizes(start, sizes));
            }
            Body::Tile(key, img) => {
                self.with_view(ui, |v| v.tile_arrived(key, img));
            }
            Body::TileFailed(key) => {
                self.with_view(ui, |v| v.tile_failed(key));
            }
            Body::Page(data) => {
                self.with_view(ui, |v| v.set_data(data));
            }
            Body::Thumb(page, img) => {
                let cost = img.width() as usize * img.height() as usize * 4;
                let mut t = self.thumbs.borrow_mut();
                t.asked.borrow_mut().remove(&page);
                t.images.insert(page, img, cost);
                drop(t);
                ui.update(self.grid, |g| {
                    g.update(|_| ());
                    Change::Paint
                });
            }
            Body::Hits { id, page, rects } => self.hits(ui, id, page, rects),
            Body::SearchDone(id) => {
                if let Some(s) = &mut self.search
                    && s.id == id
                {
                    s.done = true;
                }
                self.sync_find(ui);
            }
            Body::Edited(result) => self.edited(ui, result),
            Body::PageEditFailed(e) => {
                self.editing = false;
                self.restore = None;
                self.page_undo.clear();
                self.page_redo.clear();
                self.problem(ui, e);
            }
            Body::Saved(result) => self.saved(ui, result),
        }
    }

    fn opened(&mut self, ui: &mut Ui, info: Info) {
        let Some(d) = &mut self.doc else { return };
        let handle = d.handle.clone();
        let pages = info.pages;
        let first = info.first;
        let reflow = d.info.is_some();
        let mut cells = OutlineCells::default();
        let roots = cells.load(&info.outline);
        d.info = Some(info);
        if self.editing {
            d.dirty = true;
            self.editing = false;
        }
        if !reflow && self.restore.is_none() {
            self.restore = Some(0);
        }
        if let Some(f) = self.resume.take() {
            self.restore = Some(((f * pages as f32) as usize).min(pages.saturating_sub(1)));
        }
        let h = handle.clone();
        self.with_view(ui, |v| v.open(h, pages, first));
        ui.update(self.tree, |t| {
            t.update(|m| {
                *m.cells_mut() = cells;
                m.set_roots(&roots);
            })
        });
        {
            let mut t = self.thumbs.borrow_mut();
            t.count = pages;
            t.images.clear();
            t.asked.borrow_mut().clear();
            t.engine = Some(handle);
        }
        ui.update(self.grid, |g| {
            g.update(|_| ());
            Change::Paint
        });
        ui.set_hidden(self.notice, true);
        ui.set_hidden(self.recent, true);
        ui.set_focus(Some(self.canvas.id()));
        self.last_page = usize::MAX;
        self.last_level = 0.0;
        self.sync_bookmarks(ui);
        self.sync_all(ui);
        self.schedule_poll();
    }

    fn ask_password(&mut self, ui: &mut Ui) {
        let Some(d) = &mut self.doc else { return };
        d.attempts += 1;
        if d.attempts > MAX_ATTEMPTS {
            let name = d.name.clone();
            self.fail(
                ui,
                format!("{name} is password protected and could not be unlocked."),
            );
            return;
        }
        let spec = DialogSpec::new(
            "Password required",
            DialogBody::Text(format!(
                "{} is protected. Enter the password to open it.",
                d.name
            )),
        )
        .password_field(KEY_PASSWORD, "Password")
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Open", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Password);
    }

    fn hits(&mut self, ui: &mut Ui, id: u64, page: usize, rects: Vec<Rc4>) {
        let Some(s) = &mut self.search else { return };
        if s.id != id {
            return;
        }
        for i in 0..rects.len() {
            s.order.push((page, i));
        }
        s.hits.insert(page, rects.clone());
        let focus = if s.cur.is_none() {
            s.cur = Some(s.order.len().saturating_sub(rects.len()));
            s.cur.and_then(|c| s.order.get(c).copied())
        } else {
            None
        };
        self.with_view(ui, |v| {
            v.set_hits(page, rects);
            if focus.is_some() {
                v.focus_hit(focus);
            }
        });
        self.sync_find(ui);
    }

    fn sync_find(&mut self, ui: &mut Ui) {
        let (count, error) = match &self.search {
            Some(s) if !s.order.is_empty() => {
                (Some((s.cur.map_or(0, |c| c + 1), s.order.len())), None)
            }
            Some(s) if s.done => (None, Some("No matches".to_string())),
            _ => (None, None),
        };
        ui.update(self.find, |f| {
            let a = f.set_count(count);
            let b = f.set_error(error.clone());
            a | b
        });
    }

    fn new_search(&mut self, ui: &mut Ui) {
        let needle = ui
            .get(self.find)
            .map(|f| f.query().to_string())
            .unwrap_or_default();
        self.search_seq += 1;
        let id = self.search_seq;
        self.with_view(ui, View::clear_hits);
        let Some(d) = &self.doc else { return };
        if needle.trim().is_empty() {
            d.handle.send(Request::CancelSearch);
            self.search = None;
        } else {
            d.handle.send(Request::Search { id, needle });
            self.search = Some(Searching {
                id,
                hits: BTreeMap::new(),
                order: Vec::new(),
                cur: None,
                done: false,
            });
        }
        self.sync_find(ui);
    }

    fn step_find(&mut self, ui: &mut Ui, dir: isize) {
        let Some(s) = &mut self.search else { return };
        let n = s.order.len();
        if n == 0 {
            return;
        }
        let cur = s.cur.unwrap_or(0) as isize;
        let next = (cur + dir).rem_euclid(n as isize) as usize;
        s.cur = Some(next);
        let focus = s.order.get(next).copied();
        self.with_view(ui, |v| v.focus_hit(focus));
        self.sync_find(ui);
    }

    fn show_find(&mut self, ui: &mut Ui) {
        if !self.has_doc() {
            return;
        }
        self.find_on = true;
        ui.set_hidden(self.find, false);
        ui.update(self.find, |f| {
            f.focus_query();
            true
        });
        ui.set_focus(Some(self.find.id()));
    }

    fn hide_find(&mut self, ui: &mut Ui) {
        if !self.find_on {
            return;
        }
        self.find_on = false;
        ui.set_hidden(self.find, true);
        if let Some(d) = &self.doc {
            d.handle.send(Request::CancelSearch);
        }
        self.search = None;
        self.with_view(ui, View::clear_hits);
        ui.set_focus(Some(self.canvas.id()));
    }

    fn goto(&mut self, ui: &mut Ui, page: usize) {
        self.with_view(ui, |v| v.goto(page));
        self.sync_all(ui);
    }

    fn jump(&mut self, ui: &mut Ui, page: usize) {
        let cur = self.current(ui);
        if page != cur {
            self.history.push(cur);
            self.forward.clear();
        }
        self.goto(ui, page);
    }

    fn step(&mut self, ui: &mut Ui, by: isize) {
        let n = self.pages();
        if n == 0 {
            return;
        }
        let step = if self.read_view(ui, View::dual).unwrap_or(false) {
            2
        } else {
            1
        };
        let cur = self.current(ui) as isize;
        let next = (cur + by * step).clamp(0, n as isize - 1) as usize;
        self.goto(ui, next);
    }

    fn back(&mut self, ui: &mut Ui) {
        if let Some(p) = self.history.pop() {
            self.forward.push(self.current(ui));
            self.goto(ui, p);
        }
    }

    fn forward(&mut self, ui: &mut Ui) {
        if let Some(p) = self.forward.pop() {
            self.history.push(self.current(ui));
            self.goto(ui, p);
        }
    }

    fn set_fit(&mut self, ui: &mut Ui, fit: Fit) {
        self.with_view(ui, |v| v.set_fit(fit));
        self.sync_all(ui);
    }

    fn zoom_step(&mut self, ui: &mut Ui, dir: i32) {
        self.with_view(ui, |v| v.zoom_step(dir));
        self.sync_all(ui);
    }

    fn rotate(&mut self, ui: &mut Ui, turns: i8) {
        self.with_view(ui, |v| v.rotate(turns));
        self.sync_all(ui);
    }

    fn set_layout(&mut self, ui: &mut Ui, mode: Option<Mode>, dual: Option<bool>) {
        let (m, d) = self
            .read_view(ui, |v| (v.mode(), v.dual()))
            .unwrap_or((Mode::Continuous, false));
        let (m, d) = (mode.unwrap_or(m), dual.unwrap_or(d));
        let first = self.cfg.reader.dual_first_single;
        self.with_view(ui, |v| v.configure(m, d, first));
        self.sync_all(ui);
    }

    fn set_night(&mut self, ui: &mut Ui) {
        let on = !self.read_view(ui, View::night).unwrap_or(false);
        self.with_view(ui, |v| v.set_night(on));
        self.sync_all(ui);
    }

    fn set_sidebar(&mut self, ui: &mut Ui, on: bool) {
        self.side_on = on;
        ui.update(self.side, |s| s.set_collapsed(!on));
        self.sync_all(ui);
    }

    fn set_fullscreen(&mut self, ui: &mut Ui, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        ui.set_fullscreen(on);
        self.sync_all(ui);
    }

    fn set_presenting(&mut self, ui: &mut Ui, on: bool) {
        if on == self.presenting || (on && !self.has_doc()) {
            return;
        }
        if on {
            let Some((mode, dual, fit)) = self.read_view(ui, |v| (v.mode(), v.dual(), v.fit()))
            else {
                return;
            };
            self.saved = Some(Saved {
                mode,
                dual,
                fit,
                fullscreen: self.fullscreen,
            });
            self.presenting = true;
            let first = self.cfg.reader.dual_first_single;
            self.with_view(ui, |v| {
                v.set_presenting(true);
                v.configure(Mode::Single, false, first);
                v.set_fit(Fit::Fill);
            });
            self.set_fullscreen(ui, true);
            ui.inhibit_idle(true);
        } else {
            self.presenting = false;
            ui.inhibit_idle(false);
            if let Some(s) = self.saved.take() {
                let first = self.cfg.reader.dual_first_single;
                self.with_view(ui, |v| {
                    v.set_presenting(false);
                    v.configure(s.mode, s.dual, first);
                    v.set_fit(s.fit);
                });
                self.set_fullscreen(ui, s.fullscreen);
            }
        }
        for id in self.chrome.clone() {
            ui.set_hidden(id, on);
        }
        if on {
            ui.set_hidden(self.find, true);
        } else if self.find_on {
            ui.set_hidden(self.find, false);
        }
        ui.set_focus(Some(self.canvas.id()));
        self.sync_all(ui);
    }

    fn sync_files(&mut self, ui: &mut Ui) {
        let path = self.doc.as_ref().map(|d| d.path.clone());
        let apps = self.apps.clone();
        self.files.set_target(
            ui,
            self.menu,
            &self.db,
            apps.as_deref().map(Vec::as_slice),
            path.as_deref(),
        );
    }

    fn file_command(&mut self, ui: &mut Ui, cmd: &str) -> bool {
        if matches!(
            rot_ui::FileAction::parse(cmd),
            Some(rot_ui::FileAction::Rename | rot_ui::FileAction::Trash)
        ) && self.doc.as_ref().is_some_and(|d| d.dirty)
        {
            self.problem(
                ui,
                "Save the annotations first, or the changes would be lost.",
            );
            return true;
        }
        let path = self.doc.as_ref().map(|d| d.path.clone());
        let Some(out) = self.files.command(ui, cmd, path.as_deref(), true) else {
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
            FileOutcome::Renamed { from, to } => {
                if self.doc.as_ref().is_some_and(|d| d.path == from) {
                    let page = self.last_page;
                    self.open_path(ui, to, Some(page));
                }
            }
            FileOutcome::Trashed(path) => {
                if self.doc.as_ref().is_some_and(|d| d.path == path) {
                    self.close_doc(ui);
                }
                self.say(ui, "Moved to the trash.");
            }
        }
    }

    fn check(&self, ui: &mut Ui, cmd: &str, on: bool) {
        ui.update(self.menu, |m| m.set_checked(cmd, on));
        ui.update(self.tools, |t| t.set_checked(cmd, on));
    }

    fn enable(&self, ui: &mut Ui, cmd: &str, on: bool) {
        ui.update(self.menu, |m| m.set_enabled(cmd, on));
        ui.update(self.tools, |t| t.set_enabled(cmd, on));
    }

    fn sync_all(&mut self, ui: &mut Ui) {
        let has = self.has_doc();
        let n = self.pages();
        let (page, fit, level, mode, dual, night) = self
            .read_view(ui, |v| {
                (
                    v.current(),
                    v.fit(),
                    v.level(),
                    v.mode(),
                    v.dual(),
                    v.night(),
                )
            })
            .unwrap_or((0, Fit::Width, 1.0, Mode::Continuous, false, false));
        for c in DOC_COMMANDS {
            self.enable(ui, c, has);
        }
        let dirty = self.doc.as_ref().is_some_and(|d| d.dirty);
        let pdf = has && self.is_pdf();
        self.sync_files(ui);
        self.enable(ui, "save", dirty);
        self.enable(ui, "save_as", pdf);
        self.enable(ui, "print", has && pdf && self.can_print);
        self.enable(ui, "highlight", pdf);
        self.enable(ui, "add_note", pdf);
        self.enable(ui, "delete_mark", pdf);
        let (at, count) = (self.current(ui), self.pages());
        self.enable(ui, "page_earlier", pdf && at > 0);
        self.enable(ui, "page_later", pdf && at + 1 < count);
        self.enable(ui, "page_turn_left", pdf);
        self.enable(ui, "page_turn_right", pdf);
        self.enable(ui, "page_delete", pdf && count > 1);
        self.enable(ui, "undo", pdf && !self.page_undo.is_empty());
        self.enable(ui, "redo", pdf && !self.page_redo.is_empty());
        self.enable(ui, "back", !self.history.is_empty());
        self.enable(ui, "forward", !self.forward.is_empty());
        self.enable(
            ui,
            "text_larger",
            self.doc
                .as_ref()
                .and_then(|d| d.info.as_ref())
                .is_some_and(|i| i.reflowable),
        );
        self.enable(
            ui,
            "text_smaller",
            self.doc
                .as_ref()
                .and_then(|d| d.info.as_ref())
                .is_some_and(|i| i.reflowable),
        );
        self.check(ui, "fit_width", fit == Fit::Width);
        self.check(ui, "fit_page", fit == Fit::Fill);
        self.check(ui, "layout.continuous", mode == Mode::Continuous);
        self.check(ui, "layout.single", mode == Mode::Single);
        self.check(ui, "dual", dual);
        self.check(ui, "night", night);
        self.check(ui, "sidebar", self.side_on);
        self.check(ui, "fullscreen", self.fullscreen);
        let zoom_index = ZOOMS.iter().position(|z| z.1 == fit);
        ui.update(self.zoom_box, |c| c.set_value(zoom_index));
        ui.update(self.spin, |s| s.set_value((page + 1) as f64));
        ui.update(self.total, |l| {
            l.set_text(if has {
                format!("of {n}")
            } else {
                String::new()
            })
        });
        ui.update(self.status, |s| {
            let a = s.set_field(
                "page",
                if has {
                    format!("{} / {n}", page + 1)
                } else {
                    String::new()
                },
            );
            let b = s.set_field("zoom", if has { percent(level) } else { String::new() });
            a | b
        });
        let key = page as u64;
        ui.update(self.grid, |g| g.select_keys(&[key]));
        let title = match &self.doc {
            Some(d) => format!(
                "{}{} \u{2013} Reader",
                if d.dirty { "*" } else { "" },
                d.name
            ),
            None => "Reader".to_string(),
        };
        ui.set_title(title);
        self.last_page = page;
        self.last_level = level;
    }

    fn sync_bookmarks(&mut self, ui: &mut Ui) {
        let rows: Vec<ListRow> = self
            .bookmarks
            .iter()
            .map(|p| ListRow::new(format!("Page {}", p + 1)))
            .collect();
        ui.update(self.marks, |l| l.set_rows(rows));
    }

    fn changed_on_disk(&mut self) -> bool {
        let Some(d) = &mut self.doc else {
            return false;
        };
        if d.info.is_none() || d.dirty {
            return false;
        }
        let now = stamp_of(&d.path);
        if now.is_none() || now == d.stamp {
            d.pending = None;
            return false;
        }
        if d.pending == now {
            return true;
        }
        d.pending = now;
        false
    }

    fn poll(&mut self, ui: &mut Ui, token: u64) {
        if token != self.poll_token || self.doc.is_none() {
            return;
        }
        if self.changed_on_disk() {
            self.run_then(ui, Then::Reload);
            return;
        }
        if self.restore.is_some() && self.read_view(ui, View::ready).unwrap_or(false) {
            if let Some(p) = self.restore.take() {
                self.goto(ui, p);
            }
        } else if let Some(off) = ui.get(self.canvas).map(Canvas::offset) {
            let (page, level, link) = self
                .read_view(ui, |v| {
                    (v.peek_page(off), v.level(), v.hover_link().cloned())
                })
                .unwrap_or((0, 1.0, None));
            if page != self.last_page {
                self.with_view(ui, |v| v.set_current(page));
            }
            if page != self.last_page || (level - self.last_level).abs() > f32::EPSILON {
                self.sync_all(ui);
            }
            if link != self.last_link {
                match &link {
                    Some(t) => self.say(ui, target_text(t)),
                    None => {
                        self.clear_status(ui);
                    }
                }
                self.last_link = link;
            }
        }
        self.schedule_poll();
    }

    fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty)
    }

    fn guard(&mut self, ui: &mut Ui, then: Then) -> bool {
        if !self.dirty() {
            return true;
        }
        let name = self
            .doc
            .as_ref()
            .map(|d| d.name.clone())
            .unwrap_or_default();
        self.unsaved.ask(ui, &[name], then);
        false
    }

    fn run_then(&mut self, ui: &mut Ui, then: Then) {
        match then {
            Then::Nothing => {}
            Then::Quit => {
                self.remember(ui);
                ui.quit();
            }
            Then::Open(p) => self.open_path(ui, p, None),
            Then::Reload => {
                if let Some(d) = &self.doc {
                    let p = d.path.clone();
                    let page = self.current(ui);
                    self.open_path(ui, p, Some(page));
                }
            }
            Then::Print => self.print_dialog(ui),
        }
    }

    fn save(&mut self, ui: &mut Ui, then: Then) {
        let Some(d) = &self.doc else { return };
        if !d.dirty {
            self.run_then(ui, then);
            return;
        }
        d.handle.send(Request::Save);
        self.after_save = Some(then);
        self.say(ui, "Saving\u{2026}");
    }

    fn saved(&mut self, ui: &mut Ui, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if let Some(d) = &mut self.doc {
                    d.dirty = false;
                }
                self.say(ui, "Annotations saved.");
                self.sync_all(ui);
                if let Some(t) = self.after_save.take() {
                    self.run_then(ui, t);
                }
            }
            Err(e) => {
                self.after_save = None;
                self.problem(ui, format!("Not saved: {e}"));
            }
        }
    }

    fn edited(&mut self, ui: &mut Ui, result: Result<usize, String>) {
        match result {
            Ok(page) => {
                if let Some(d) = &mut self.doc {
                    d.dirty = true;
                }
                self.with_view(ui, |v| {
                    v.invalidate();
                    v.page_refresh(page);
                });
                self.sync_all(ui);
            }
            Err(e) => self.problem(ui, e),
        }
    }

    fn save_as_dialog(&mut self, ui: &mut Ui) {
        let Some(d) = &self.doc else { return };
        let mut dlg = FileDialog::save(file_name(&d.path)).filter("PDF documents", &["*.pdf"]);
        if let Some(dir) = d.path.parent() {
            dlg = dlg.start(dir.to_path_buf());
        }
        self.save_dialog = Some(ui.open_file_dialog(dlg));
    }

    fn open_dialog(&mut self, ui: &mut Ui) {
        let mut dlg = FileDialog::open().multiple(false);
        if let Some(d) = self.doc.as_ref().and_then(|d| d.path.parent()) {
            dlg = dlg.start(d.to_path_buf());
        }
        dlg = dlg
            .filter("Documents", &EXTENSIONS)
            .filter("All files", &[]);
        self.file_dialog = Some(ui.open_file_dialog(dlg));
    }

    fn goto_dialog(&mut self, ui: &mut Ui) {
        let n = self.pages();
        if n == 0 {
            return;
        }
        let cur = (self.current(ui) + 1) as f64;
        let spec = DialogSpec::new("Go to page", DialogBody::Text(format!("Page 1 to {n}.")))
            .number_field(KEY_PAGE, "Page", 1.0..=n as f64, cur)
            .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(OK, "Go", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Goto);
    }

    fn print_dialog(&mut self, ui: &mut Ui) {
        if !self.has_doc() {
            return;
        }
        if !self.is_pdf() {
            self.problem(ui, "Printing is available for PDF documents.");
            return;
        }
        if !self.can_print {
            self.problem(
                ui,
                "No print system found: install CUPS so that lp is available.",
            );
            return;
        }
        let spec = rot_ui::print_dialog(true);
        ui.open_dialog_tagged(spec, Tag::Print);
    }

    fn properties(&mut self, ui: &mut Ui) {
        let Some(d) = &self.doc else { return };
        let Some(info) = &d.info else { return };
        let mut lines: Vec<String> = info.meta.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        lines.push(format!("Pages: {}", info.pages));
        let size = self
            .read_view(ui, |v| v.size_of(v.current()))
            .unwrap_or(info.first);
        lines.push(format!("Page size: {:.0} \u{d7} {:.0} pt", size.0, size.1));
        lines.push(format!("File size: {}", fmt::bytes(d.size)));
        lines.push(format!("File: {}", d.path.display()));
        let spec = DialogSpec::new("Properties", DialogBody::Text(lines.join("\n")))
            .button(DialogButton::new(OK, "Close", ButtonRole::Primary));
        ui.open_dialog(spec);
    }

    fn copy(&mut self, ui: &mut Ui) {
        match self.read_view(ui, View::selected_text).flatten() {
            Some(t) => {
                ui.set_clipboard(ClipData::text(t));
                self.say(ui, "Copied.");
            }
            None => self.say(ui, "Select some text first."),
        }
    }

    fn highlight(&mut self, ui: &mut Ui) {
        if !self.is_pdf() {
            self.problem(ui, "Only PDF documents can be annotated.");
            return;
        }
        let Some(rects) = self.read_view(ui, View::selection_rects) else {
            return;
        };
        if rects.is_empty() {
            self.say(ui, "Select some text to highlight.");
            return;
        }
        if let Some(d) = &self.doc {
            for (page, r) in rects {
                d.handle.send(Request::Highlight { page, rects: r });
            }
        }
        self.with_view(ui, View::clear_selection);
    }

    fn add_note(&mut self, ui: &mut Ui) {
        if !self.is_pdf() {
            self.problem(ui, "Only PDF documents can be annotated.");
            return;
        }
        let (page, at) = match self.ctx.take() {
            Some(c) => (c.page, c.at),
            None => (self.current(ui), (NOTE_MARGIN, NOTE_MARGIN)),
        };
        let spec = DialogSpec::new(
            "Add note",
            DialogBody::Text("The note is saved in the file.".into()),
        )
        .text_field(KEY_TEXT, "Note", "")
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Add", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Tag::Note { page, at });
    }

    fn delete_mark(&mut self, ui: &mut Ui) {
        let Some(c) = self.ctx.take() else {
            self.say(ui, "Right-click an annotation to delete it.");
            return;
        };
        match (c.mark, &self.doc) {
            (Some(index), Some(d)) => {
                d.handle.send(Request::DeleteMark {
                    page: c.page,
                    index,
                });
            }
            _ => self.say(ui, "There is no annotation there."),
        }
    }

    fn toggle_bookmark(&mut self, ui: &mut Ui) {
        let p = self.current(ui);
        if let Some(i) = self.bookmarks.iter().position(|b| *b == p) {
            self.bookmarks.remove(i);
            self.say(ui, format!("Bookmark removed from page {}.", p + 1));
        } else {
            self.bookmarks.push(p);
            self.bookmarks.sort_unstable();
            self.say(ui, format!("Bookmarked page {}.", p + 1));
        }
        self.sync_bookmarks(ui);
    }

    fn resize_text(&mut self, ui: &mut Ui, dir: f32) {
        let reflow = self
            .doc
            .as_ref()
            .and_then(|d| d.info.as_ref())
            .is_some_and(|i| i.reflowable);
        if !reflow {
            self.say(ui, "Text size applies to reflowable documents.");
            return;
        }
        let em = (self.em + dir * config::EM_STEP).clamp(config::EM_MIN, config::EM_MAX);
        self.set_em(ui, em);
        self.say(ui, format!("Text size {} pt.", self.em));
    }

    fn set_em(&mut self, ui: &mut Ui, em: f32) {
        self.em = em.clamp(config::EM_MIN, config::EM_MAX);
        let reflow = self
            .doc
            .as_ref()
            .and_then(|d| d.info.as_ref())
            .is_some_and(|i| i.reflowable);
        if !reflow {
            return;
        }
        let n = self.pages().max(1);
        self.resume = Some(self.current(ui) as f32 / n as f32);
        if let Some(d) = &self.doc {
            d.handle.send(Request::Reflow { em: self.em });
        }
    }

    fn context_menu(&mut self, ui: &mut Ui) -> Menu {
        self.ctx = self.read_view(ui, |v| v.context().cloned()).flatten();
        let has_sel = self.read_view(ui, View::has_selection).unwrap_or(false);
        let pdf = self.is_pdf();
        let mark = self.ctx.as_ref().is_some_and(|c| c.mark.is_some());
        let mut items = vec![
            MenuItem::new("Copy", Command::Copy),
            MenuItem::new("Select all", Command::SelectAll),
            MenuItem::separator(),
            MenuItem::new("Highlight selection", Command::Highlight),
            MenuItem::new("Add note here\u{2026}", Command::AddNote),
            MenuItem::new("Delete annotation", Command::DeleteMark),
        ];
        let enabled = [has_sel, true, true, has_sel && pdf, pdf, mark];
        for (item, on) in items.iter_mut().zip(enabled) {
            item.enabled = on;
        }
        let mut menu = Menu::new(items);
        menu.auto_mnemonics();
        menu
    }

    fn action(&mut self, ui: &mut Ui) {
        let Some(a) = self.with_view(ui, View::take_action).flatten() else {
            return;
        };
        match a {
            Action::Link(Target::Page(p)) => self.jump(ui, p),
            Action::Link(Target::Uri(u)) => {
                if let Err(e) = rot_desktop::launch::open_uri(&u) {
                    self.problem(ui, format!("Cannot open {u}: {e:#}"));
                }
            }
            Action::Field { page, field } => self.field(ui, page, field),
            Action::Mark { page, index, text } => {
                let spec = DialogSpec::new("Note", DialogBody::Text(text))
                    .button(DialogButton::new(CANCEL, "Close", ButtonRole::Cancel))
                    .button(DialogButton::new(OK, "Delete", ButtonRole::Secondary).destructive());
                ui.open_dialog_tagged(spec, Tag::Mark { page, index });
            }
        }
    }

    fn field(&mut self, ui: &mut Ui, page: usize, field: Field) {
        match field.kind {
            FieldKind::Check | FieldKind::Radio => {
                let on = !(field.value.is_empty() || field.value == "Off");
                let value = if on && field.kind == FieldKind::Check {
                    "Off"
                } else {
                    "Yes"
                };
                if let Some(d) = &self.doc {
                    d.handle.send(Request::SetField {
                        page,
                        xref: field.xref,
                        value: value.into(),
                    });
                }
            }
            FieldKind::Text | FieldKind::Choice => {
                let len = field.value.len();
                let label = if field.label.is_empty() {
                    "Field".to_string()
                } else {
                    field.label.clone()
                };
                let spec = DialogSpec::new("Form field", DialogBody::Text(label))
                    .text_field_selected(KEY_TEXT, "Value", field.value.clone(), 0..len)
                    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
                    .button(DialogButton::new(OK, "Set", ButtonRole::Primary));
                ui.open_dialog_tagged(spec, Tag::Field { page, field });
            }
        }
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, mut result: DialogResult) {
        if let Some((verdict, then)) = self.unsaved.answer(id, &result) {
            match verdict {
                Some(rot_ui::Verdict::Discard) => {
                    if let Some(d) = &mut self.doc {
                        d.dirty = false;
                    }
                    self.run_then(ui, then);
                }
                Some(rot_ui::Verdict::Save) => self.save(ui, then),
                None => {}
            }
            return;
        }
        if self.file_dialog == Some(id) {
            self.file_dialog = None;
            if result.is(FILE_OK)
                && let Some(p) = result.paths().into_iter().next()
                && self.guard(ui, Then::Open(p.clone()))
            {
                self.open_path(ui, p, None);
            }
            return;
        }
        if self.save_dialog == Some(id) {
            self.save_dialog = None;
            if result.is(FILE_OK)
                && let Some(p) = result.paths().into_iter().next()
                && let Some(d) = &self.doc
            {
                d.handle.send(Request::SaveAs(p.clone()));
                self.after_save = Some(Then::Open(p));
                self.say(ui, "Saving\u{2026}");
            }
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
            Tag::Goto => {
                if result.is(OK)
                    && let Some(n) = result.number(KEY_PAGE)
                {
                    let p = (n as usize)
                        .saturating_sub(1)
                        .min(self.pages().saturating_sub(1));
                    self.jump(ui, p);
                }
            }
            Tag::Print => {
                if result.is(rot_ui::PRINT_OK) {
                    let job = rot_ui::PrintJob::from_result(&result);
                    if let Some(d) = &self.doc {
                        let path = d.path.clone();
                        self.say(ui, "Printing\u{2026}");
                        self.spawn(ui, "print", move || {
                            rot_desktop::printers::submit(&path, &job.pages, job.copies)
                        });
                    }
                }
            }
            Tag::Password => {
                let pw = result.take_text(KEY_PASSWORD);
                if result.is(OK) {
                    if let (Some(pw), Some(d)) = (pw, &self.doc) {
                        d.handle.send(Request::Authenticate(pw));
                    }
                } else {
                    if let Some(pw) = pw {
                        rot_ui::wipe(pw);
                    }
                    let name = self
                        .doc
                        .as_ref()
                        .map(|d| d.name.clone())
                        .unwrap_or_default();
                    self.fail(ui, format!("{name} was not opened."));
                }
            }
            Tag::Field { page, field } => {
                if result.is(OK)
                    && let (Some(v), Some(d)) = (result.text(KEY_TEXT), &self.doc)
                {
                    d.handle.send(Request::SetField {
                        page,
                        xref: field.xref,
                        value: v.to_string(),
                    });
                }
            }
            Tag::DeletePages(pages) => {
                if result.is(MESSAGE_CONFIRM) {
                    self.edit_pages(ui, PageEdit::Delete(pages));
                }
            }
            Tag::Mark { page, index } => {
                if result.is(OK)
                    && let Some(d) = &self.doc
                {
                    d.handle.send(Request::DeleteMark { page, index });
                }
            }
            Tag::Note { page, at } => {
                if result.is(OK)
                    && let (Some(t), Some(d)) = (result.text(KEY_TEXT), &self.doc)
                    && !t.trim().is_empty()
                {
                    d.handle.send(Request::Note {
                        page,
                        at,
                        text: t.to_string(),
                    });
                }
            }
        }
    }

    fn command(&mut self, ui: &mut Ui, cmd: &str) {
        match rot_ui::recent_choice(cmd) {
            Some(rot_ui::RecentChoice::Open(i)) => {
                if let Some(e) = self.state.docs.get(i) {
                    let p = PathBuf::from(&e.path);
                    if self.guard(ui, Then::Open(p.clone())) {
                        self.open_path(ui, p, None);
                    }
                }
                return;
            }
            Some(rot_ui::RecentChoice::Clear) => {
                self.state.docs.clear();
                if let Err(e) = self.state.save() {
                    self.problem(ui, format!("{e:#}"));
                }
                self.sync_recent(ui);
                return;
            }
            None => {}
        }
        if self.file_command(ui, cmd) || self.handle_standard(ui, cmd) {
            return;
        }
        if let Some(cmd) = Command::parse(cmd) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::Quit => {
                if self.guard(ui, Then::Quit) {
                    self.remember(ui);
                    ui.quit();
                }
            }
            Command::Close => {
                if self.has_doc() {
                    if self.guard(ui, Then::Nothing) {
                        self.close_doc(ui);
                    }
                } else {
                    ui.quit();
                }
            }
            Command::Open => self.open_dialog(ui),
            Command::Save => self.save(ui, Then::Nothing),
            Command::SaveAs => self.save_as_dialog(ui),
            Command::Toolbar => self.toolbar_view.toggle(ui, self.tools, self.menu),
            Command::Refresh => {
                if self.guard(ui, Then::Reload) {
                    self.run_then(ui, Then::Reload);
                }
            }
            Command::Print => {
                if self.guard(ui, Then::Print) {
                    self.print_dialog(ui);
                }
            }
            Command::Properties => self.properties(ui),
            Command::NextPage => self.step(ui, 1),
            Command::PreviousPage => self.step(ui, -1),
            Command::FirstPage => self.goto(ui, 0),
            Command::LastPage => {
                let n = self.pages();
                self.goto(ui, n.saturating_sub(1));
            }
            Command::GotoPage => self.goto_dialog(ui),
            Command::Back => self.back(ui),
            Command::Forward => self.forward(ui),
            Command::ZoomIn => self.zoom_step(ui, 1),
            Command::ZoomOut => self.zoom_step(ui, -1),
            Command::ZoomReset => self.set_fit(ui, Fit::Zoom(1.0)),
            Command::FitWidth => self.set_fit(ui, Fit::Width),
            Command::FitPage => self.set_fit(ui, Fit::Fill),
            Command::RotateLeft => self.rotate(ui, -1),
            Command::RotateRight => self.rotate(ui, 1),
            Command::Dual => {
                let d = !self.read_view(ui, View::dual).unwrap_or(false);
                self.set_layout(ui, None, Some(d));
            }
            Command::Continuous | Command::LayoutContinuous => {
                self.set_layout(ui, Some(Mode::Continuous), None)
            }
            Command::LayoutSingle => self.set_layout(ui, Some(Mode::Single), None),
            Command::Night => self.set_night(ui),
            Command::Sidebar => {
                let on = !self.side_on;
                self.set_sidebar(ui, on);
            }
            Command::Presentation => {
                let on = !self.presenting;
                self.set_presenting(ui, on);
            }
            Command::Fullscreen => {
                let on = !self.fullscreen;
                self.set_fullscreen(ui, on);
            }
            Command::TextLarger => self.resize_text(ui, 1.0),
            Command::TextSmaller => self.resize_text(ui, -1.0),
            Command::Bookmark => self.toggle_bookmark(ui),
            Command::Find => self.show_find(ui),
            Command::FindNext => self.step_find(ui, 1),
            Command::FindPrevious => self.step_find(ui, -1),
            Command::FindClose => self.hide_find(ui),
            Command::Copy => self.copy(ui),
            Command::SelectAll => {
                self.with_view(ui, View::select_all_page);
            }
            Command::Highlight => self.highlight(ui),
            Command::AddNote => self.add_note(ui),
            Command::DeleteMark => self.delete_mark(ui),
            Command::PageEarlier => self.page_command(ui, PageCommand::Earlier),
            Command::PageLater => self.page_command(ui, PageCommand::Later),
            Command::PageTurnLeft => self.page_command(ui, PageCommand::Turn(Quarter::Left)),
            Command::PageTurnRight => self.page_command(ui, PageCommand::Turn(Quarter::Right)),
            Command::PageDelete => self.confirm_delete_pages(ui),
            Command::Undo => self.undo_pages(ui),
            Command::Redo => self.redo_pages(ui),
        }
    }

    fn dropped(&mut self, ui: &mut Ui, data: &ClipData) {
        let Some(bytes) = data.produce("text/uri-list") else {
            return;
        };
        if let Some(p) = rot_ui::uri_list_paths(&bytes).into_iter().next()
            && self.guard(ui, Then::Open(p.clone()))
        {
            self.open_path(ui, p, None);
        }
    }

    fn escape(&mut self, ui: &mut Ui) {
        if self.presenting {
            self.set_presenting(ui, false);
        } else if self.find_on {
            self.hide_find(ui);
        } else if self.fullscreen {
            self.set_fullscreen(ui, false);
        } else {
            self.with_view(ui, View::clear_selection);
        }
    }

    fn row_event(&mut self, ui: &mut Ui, w: WidgetId, key: u64) {
        if w == self.tree.id() {
            let target = ui
                .get(self.tree)
                .and_then(|t| t.model().cells().get(key).map(|f| (f.page, f.uri.clone())));
            match target {
                Some((Some(p), _)) => self.jump(ui, p),
                Some((None, Some(u))) => {
                    if let Err(e) = rot_desktop::launch::open_uri(&u) {
                        self.problem(ui, format!("Cannot open {u}: {e:#}"));
                    }
                }
                _ => {}
            }
        } else if w == self.grid.id() {
            self.jump(ui, key as usize);
        }
    }

    fn expand(&mut self, ui: &mut Ui, key: u64) {
        ui.update(self.tree, |t| {
            t.update(|m| {
                let kids = m.cells().children(key);
                m.set_children(key, &kids);
            })
        });
    }
}

impl App for Reader {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        let _ = waker.spawn_job("apps", || Msg::Apps(Arc::new(rot_desktop::load_apps())));
        self.waker = Some(waker);
        if let Some(start) = self.start.take() {
            if let Some(p) = start.path {
                self.open_path(ui, p, start.page);
            }
            if let Some(focus) = start.preferences
                && let Some(e) = self.component.open_preferences(ui, focus.as_deref())
            {
                self.problem(ui, e);
            }
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Reply>() {
            Ok(r) => {
                self.engine_reply(ui, *r);
                return;
            }
            Err(m) => m,
        };
        match msg.downcast::<Msg>() {
            Ok(m) => match *m {
                Msg::Apps(a) => {
                    self.apps = Some(a);
                    self.sync_files(ui);
                }
                Msg::Poll(t) => self.poll(ui, t),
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
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: rot_core::config::LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> bool {
        if !self.presenting {
            return false;
        }
        use rot_ui::Key;
        match k.key {
            Key::Right | Key::Down | Key::Enter => self.step(ui, 1),
            Key::Left | Key::Up | Key::Backspace => self.step(ui, -1),
            _ => return false,
        }
        true
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => {
                if self.guard(ui, Then::Quit) {
                    self.remember(ui);
                    ui.quit();
                }
            }
            Event::Cancel => self.escape(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::WindowState { fullscreen, .. } => {
                if fullscreen != self.fullscreen {
                    self.fullscreen = fullscreen;
                    self.sync_all(ui);
                }
            }
            Event::Activated(w, ACTIVATED) if w == self.canvas.id() => self.action(ui),
            Event::Activated(w, ADVANCE) if w == self.canvas.id() => self.step(ui, 1),
            Event::Activated(w, i) if w == self.recent.id() => {
                if let Some(e) = self.state.docs.get(i) {
                    let p = PathBuf::from(&e.path);
                    self.open_path(ui, p, None);
                }
            }
            Event::Activated(w, i) if w == self.marks.id() => {
                if let Some(p) = self.bookmarks.get(i).copied() {
                    self.jump(ui, p);
                }
            }
            Event::RowActivated(w, key) => self.row_event(ui, w, key),
            Event::TreeExpandRequested(w, key) if w == self.tree.id() => self.expand(ui, key),
            Event::Changed(w) if w == self.spin.id() => {
                let v = ui.get(self.spin).map_or(1.0, SpinBox::value);
                let p = (v as usize)
                    .saturating_sub(1)
                    .min(self.pages().saturating_sub(1));
                if p != self.current(ui) {
                    self.jump(ui, p);
                }
            }
            Event::Changed(w) if w == self.find.id() => self.new_search(ui),
            Event::SelectionChanged(w, i) if w == self.zoom_box.id() => {
                if let Some((_, fit)) = ZOOMS.get(i) {
                    self.set_fit(ui, *fit);
                }
            }
            Event::RowContext(w, _, at) if w == self.canvas.id() => {
                let menu = self.context_menu(ui);
                ui.open_menu_at(at, menu, false);
            }
            Event::Dropped(_, data, _) => self.dropped(ui, &data),
            _ => {}
        }
    }
}

impl StatusReport for Reader {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Reader {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>().and::<rot_ui::FileAction>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: rot_ui::about!("Reader", "org.rot.Reader"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        if old.reader != self.cfg.reader {
            if old.reader.cache_mb != self.cfg.reader.cache_mb {
                let bytes = self.cfg.cache_bytes();
                self.with_view(ui, |v| v.set_cache_bytes(bytes));
            }
            if (
                old.reader.layout.as_str(),
                old.reader.dual,
                old.reader.dual_first_single,
            ) != (
                self.cfg.reader.layout.as_str(),
                self.cfg.reader.dual,
                self.cfg.reader.dual_first_single,
            ) {
                let mode = if self.cfg.paged() {
                    Mode::Single
                } else {
                    Mode::Continuous
                };
                let (dual, first) = (self.cfg.reader.dual, self.cfg.reader.dual_first_single);
                self.with_view(ui, |v| v.configure(mode, dual, first));
            }
            if old.reader.reflow_em != self.cfg.reader.reflow_em {
                let em = self.cfg.reader.reflow_em;
                self.set_em(ui, em);
            }
            if old.reader.night != self.cfg.reader.night {
                let n = self.cfg.reader.night;
                self.with_view(ui, |v| v.set_night(n));
            }
            if old.reader.sidebar != self.cfg.reader.sidebar {
                let on = self.cfg.reader.sidebar;
                self.set_sidebar(ui, on);
            }
        }
        self.sync_all(ui);
        match problem {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
    }
}
