use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::{
    Align, App, Column, ColumnWidth, Container, DialogId, DialogResult, Empty, Event, Id,
    JobFailed, Layout, List, MenuBar, Message, Separator, SplitPane, StatusBar, Table, Tabs,
    TextArea, Toolbar, Tree, TreeData, Ui, Waker,
};

use crate::chrome::{self, Toggles};
use crate::config::Config;
use crate::encoding::Charset;
use crate::files::Entries;
use crate::page::{Page, Split};
use crate::search::{self, Hits};
use crate::session;
use crate::syntax::{self, Sets};
use crate::watch::DiskChanged;
use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::{Component, problem_line};

pub type FileTree = Tree<Entries>;
pub type ResultTable = Table<Hits>;

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub path: PathBuf,
    pub line: Option<usize>,
    pub col: Option<usize>,
    pub top: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct OpenReq {
    pub target: Target,
    pub forced: Option<Charset>,
    pub confirmed: bool,
    pub create: bool,
}

impl OpenReq {
    pub fn new(target: Target) -> OpenReq {
        OpenReq {
            target,
            forced: None,
            confirmed: false,
            create: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    Close(Vec<u64>),
    Quit,
}

#[derive(Debug)]
pub struct Chain {
    pub remaining: Vec<u64>,
    pub then: After,
}

pub enum Pending {
    SaveAs { id: u64, encoding: bool },
    Overwrite(u64),
    Lossy(u64),
    OpenAnyway(OpenReq),
    DiscardReload { id: u64, forced: Option<Charset> },
    Open,
    OpenFolder,
    Goto,
    Print(PathBuf),
    Symbol(Vec<usize>),
    QuickOpen(Vec<PathBuf>),
    Palette(Vec<String>),
    Language,
    Reopen,
    SaveEncoding,
    Indentation,
    FindInFiles,
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub wrap: bool,
    pub wrap_touched: bool,
    pub line_numbers: bool,
    pub whitespace: bool,
    pub side: bool,
    pub fullscreen: bool,
}

pub struct Editor {
    pub cfg: Config,
    pub component: Component,
    pub state: session::State,
    pub sets: Arc<Sets>,
    pub pages: Vec<Page>,
    pub active: usize,
    pub next_id: u64,
    pub next_untitled: u32,
    pub tabs: Id<Tabs>,
    pub menu: Id<MenuBar>,
    pub toolbar: Id<Toolbar>,
    pub tview: rot_ui::ToolbarView,
    pub status: Id<StatusBar>,
    pub side: Id<SplitPane>,
    pub files: Id<FileTree>,
    pub docs: Id<List>,
    pub results: Id<ResultTable>,
    pub waker: Option<Waker>,
    pub watch_tx: Option<Sender<PathBuf>>,
    pub watched: HashSet<PathBuf>,
    pub dialogs: Vec<(DialogId, Pending)>,
    pub unsaved: rot_ui::DirtyGuard<(Vec<u64>, After)>,
    pub chain: Option<Chain>,
    pub folder: PathBuf,
    pub view: View,
    pub zoom: i8,
    pub search_run: u64,
    pub search_cancel: Option<Arc<AtomicBool>>,
    pub last_query: String,
    pub last_globs: String,
    pub toolbar_key: (bool, bool, bool),
    pub quitting: bool,
    pub results_open: bool,
}

impl Editor {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        targets: Vec<Target>,
        preferences: Option<Option<String>>,
    ) -> Editor {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let state = session::load();
        let tview = rot_ui::ToolbarView::load("editor");
        let view = View {
            wrap: cfg.editor.wrap,
            wrap_touched: false,
            line_numbers: cfg.editor.line_numbers,
            whitespace: cfg.editor.show_whitespace,

            side: cfg.editor.side_panel,
            fullscreen: false,
        };
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let toggles = Toggles {
            side_panel: view.side,
            wrap: view.wrap,
            line_numbers: view.line_numbers,
            whitespace: view.whitespace,
            toolbar: tview.shown(),
            ..Toggles::default()
        };
        let menu = ui.add(
            root,
            chrome::menu_bar(state.recent.iter(), toggles),
            Layout::default(),
        );
        let toolbar = ui.add(
            root,
            Toolbar::new(chrome::toolbar_items(false, false, false)),
            Layout::default(),
        );
        tview.apply(ui, toolbar);
        ui.add(root, Separator::horizontal(), Layout::default());
        let m = ui.theme().metrics;
        let side = ui.add(
            root,
            SplitPane::side(&m).collapsed(!view.side),
            Layout::default().grow(1.0),
        );
        let side_tabs = ui.add(side, Tabs::new(["Files", "Documents"]), Layout::default());
        let files = ui.add(
            side_tabs,
            Table::new(
                vec![Column::new("Name").width(ColumnWidth::Fr(1.0))],
                TreeData::new(Entries::default()),
            ),
            Layout::default().grow(1.0),
        );
        let docs = ui.add(
            side_tabs,
            List::new(Vec::new()).activate_on_click(true),
            Layout::default().grow(1.0),
        );
        ui.update(files, |t| {
            t.set_empty(Some(Empty::new("No files in this folder.")))
        });
        ui.update(docs, |l| {
            l.set_empty(Some(Empty::new("No documents are open.")))
        });
        let main = ui.add(
            side,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let tabs = ui.add(
            main,
            Tabs::new(Vec::<String>::new()).closable(true),
            Layout::default().grow(1.0),
        );
        let results = ui.add(
            main,
            Table::new(
                vec![
                    Column::new("File").chars(36.0),
                    Column::new("Line").chars(7.0).numeric(true),
                    Column::new("Text").width(ColumnWidth::Fr(1.0)),
                ],
                Hits::default(),
            )
            .visible_rows(8),
            Layout::default(),
        );
        ui.set_hidden(results, true);
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.accept_drops(root, &["text/uri-list"]);

        let folder = state
            .folder
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let mut ed = Editor {
            zoom: state.zoom,
            cfg,
            component,
            state,
            sets: syntax::sets(),
            pages: Vec::new(),
            active: 0,
            next_id: 1,
            next_untitled: 1,
            tabs,
            menu,
            toolbar,
            tview,
            status,
            side,
            files,
            docs,
            results,
            waker: None,
            watch_tx: None,
            watched: HashSet::new(),
            dialogs: Vec::new(),
            unsaved: rot_ui::DirtyGuard::new(),
            chain: None,
            folder,
            view,
            search_run: 0,
            search_cancel: None,
            last_query: String::new(),
            last_globs: String::new(),
            toolbar_key: (false, false, false),
            quitting: false,
            results_open: false,
        };
        ed.bind_keys(ui);
        ed.load_folder(ui);
        if let Some(p) = problem {
            ed.problem(ui, p);
        }
        ed.start_documents(ui, targets);
        if let Some(focus) = preferences {
            ed.preferences(ui, focus.as_deref());
        }
        ed
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.pages.iter().position(|p| p.id == id)
    }

    pub fn page(&self) -> Option<&Page> {
        self.pages.get(self.active)
    }

    pub fn view_id(&self, ui: &Ui, idx: usize) -> Option<Id<TextArea>> {
        let p = self.pages.get(idx)?;
        let second = p.split != Split::None && ui.focused().is_some_and(|f| f == p.views[1]);
        Some(if second { p.views[1] } else { p.views[0] })
    }

    pub fn with_view<R>(&mut self, ui: &mut Ui, f: impl FnOnce(&mut TextArea) -> R) -> Option<R> {
        let id = self.view_id(ui, self.active)?;
        ui.get_mut(id).map(f)
    }

    pub fn read_view<R>(&self, ui: &Ui, idx: usize, f: impl FnOnce(&TextArea) -> R) -> Option<R> {
        let id = self.view_id(ui, idx)?;
        ui.get(id).map(f)
    }

    pub fn toggles(&self) -> Toggles {
        Toggles {
            side_panel: self.view.side,
            wrap: self.view.wrap,
            line_numbers: self.view.line_numbers,
            whitespace: self.view.whitespace,
            toolbar: self.tview.shown(),
            read_only: self.page().is_some_and(|p| p.read_only),
            eol: self.page().map(|p| p.eol).unwrap_or_default(),
        }
    }

    pub fn find_pending(&mut self, id: DialogId) -> Option<Pending> {
        let i = self.dialogs.iter().position(|(d, _)| *d == id)?;
        Some(self.dialogs.swap_remove(i).1)
    }

    pub fn dialog(&mut self, ui: &mut Ui, spec: rot_ui::DialogSpec, p: Pending) {
        let id = ui.open_dialog(spec);
        self.dialogs.push((id, p));
    }

    pub fn file_dialog(&mut self, ui: &mut Ui, spec: rot_ui::FileDialog, p: Pending) {
        let id = ui.open_file_dialog(spec);
        self.dialogs.push((id, p));
    }

    fn event_message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<DiskChanged>() {
            Ok(d) => return self.disk_changed(ui, &d.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<search::Batch>() {
            Ok(b) => return self.search_batch(ui, *b),
            Err(m) => m,
        };
        let msg = match msg.downcast::<search::Done>() {
            Ok(d) => return self.search_done(ui, *d),
            Err(m) => m,
        };
        let msg = match msg.downcast::<rot_desktop::printers::Printed>() {
            Ok(printed) => {
                match printed.into_report() {
                    Ok(done) => self.say(ui, done),
                    Err(e) => self.problem(ui, e),
                }
                return;
            }
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    pub fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        if let Some((verdict, (dirty, then))) = self.unsaved.answer(id, &r) {
            match verdict {
                Some(rot_ui::Verdict::Save) => self.start_chain(ui, dirty, then),
                Some(rot_ui::Verdict::Discard) => self.run_after(ui, then),
                None => {}
            }
            return;
        }
        let Some(p) = self.find_pending(id) else {
            return;
        };
        self.dialog_result(ui, p, r);
    }
}

impl App for Editor {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.watch_tx = crate::watch::spawn(&waker).ok();
        if self.watch_tx.is_none() {
            self.problem(
                ui,
                "Cannot watch files for changes: inotify is unavailable.",
            );
        }
        self.waker = Some(waker);
        let dirs: Vec<PathBuf> = self
            .pages
            .iter()
            .filter_map(|p| p.path.as_deref()?.parent().map(PathBuf::from))
            .collect();
        for d in dirs {
            self.watch_dir(&d);
        }
        self.refresh_all(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        self.event_message(ui, msg);
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.handle(ui, e);
    }
}

impl StatusReport for Editor {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Editor {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<crate::cmd::Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: rot_ui::about!("Editor", "org.rot.Editor"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<crate::config::Config>(texts);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        let (o, n) = (&old.editor, &self.cfg.editor);
        if o.wrap != n.wrap {
            self.view.wrap = n.wrap;
            self.view.wrap_touched = true;
        }
        if o.line_numbers != n.line_numbers {
            self.view.line_numbers = n.line_numbers;
        }
        if o.show_whitespace != n.show_whitespace {
            self.view.whitespace = n.show_whitespace;
        }
        if o.side_panel != n.side_panel {
            self.view.side = n.side_panel;
            let collapsed = !self.view.side;
            ui.update(self.side, |s| s.set_collapsed(collapsed));
        }
        match rot_ui::standard::problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
        for i in 0..self.pages.len() {
            self.apply_options(ui, i);
            self.apply_highlighter(ui, i);
        }
        self.refresh_status(ui);
    }
}
