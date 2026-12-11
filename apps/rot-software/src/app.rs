use crate::cmd::Command;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use rot_core::catalog::{Catalog, Selection, Source};
use rot_core::news;
use rot_core::pacman::{self, Package, Recorded, Transaction};
use rot_sys::cancel::CancelToken;
use rot_ui::StatusReport;
use rot_ui::standard::{Configured, Standard};
use rot_ui::{
    Align, App, Button, Checkbox, Column, ColumnWidth, Container, Empty, Event, Field, Finder, Id,
    JobFailed, Label, Layout, MenuBar, MenuItem, MenuSpec, Message, Progress, SearchField,
    SidebarStack, Space, StatusBar, Table, TableModel, Tone, ToolStrip, Ui, Waker, WidgetId,
};

use crate::config::Config;
use crate::firmware;
use crate::flatpak::{self, Verb};
use crate::model::{
    self, AUR_MARK, Change, Fields, Kind, State, field, group_packages, group_state,
};
use crate::work::{self, Msg};
use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::{Component, problem_line};

const TITLES: [&str; 5] = ["Groups", "Search", "Installed", "Updates", "Changes"];

const TXN_PAGE: usize = 4;

rot_ui::named! {
    pub enum View {
        Groups = "groups",
        Search = "search",
        Installed = "installed",
        Updates = "updates",
    }
}

impl View {
    fn index(self) -> usize {
        View::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

fn key_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Clone)]
struct Row {
    key: String,
    cells: Vec<String>,
    tone: Tone,
    marks: Vec<std::ops::Range<usize>>,
}

fn row(key: impl Into<String>, cells: Vec<String>) -> Row {
    Row {
        key: key.into(),
        cells,
        tone: Tone::Normal,
        marks: Vec::new(),
    }
}

#[derive(Default)]
struct Rows(Vec<Row>);

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn key(&self, r: usize) -> u64 {
        self.0.get(r).map_or(0, |row| key_of(&row.key))
    }
    fn cell(&self, r: usize, c: usize) -> rot_ui::Cell<'_> {
        let Some(row) = self.0.get(r) else {
            return rot_ui::Cell::text("");
        };
        let cell = rot_ui::Cell::text(row.cells.get(c).map_or("", String::as_str)).tone(row.tone);
        if c == 0 {
            cell.marks(row.marks.clone())
        } else {
            cell
        }
    }
}

type Tbl = Table<Rows>;

const FILL_MIN_CHARS: f32 = 24.0;

fn table(ui: &mut Ui, parent: Id<Container>, spec: &[(&str, ColumnWidth)], multi: bool) -> Id<Tbl> {
    let cols = spec
        .iter()
        .map(|(t, w)| {
            let column = Column::new(*t).width(*w);
            match w {
                ColumnWidth::Fr(_) => column.min_chars(FILL_MIN_CHARS),
                _ => column,
            }
        })
        .collect();
    ui.add(
        parent,
        Table::new(cols, Rows::default()).multi(multi),
        Layout::default().grow(1.0),
    )
}

fn details_table(ui: &mut Ui, parent: Id<Container>) -> Id<Tbl> {
    let cols = vec![
        Column::new("Details").chars(16.0),
        Column::new("").width(ColumnWidth::Fr(1.0)),
    ];
    ui.add(
        parent,
        Table::new(cols, Rows::default()).visible_rows(7),
        Layout::default(),
    )
}

fn set_empty(ui: &mut Ui, id: Id<Tbl>, note: Empty) {
    ui.update(id, |t| t.set_empty(Some(note)));
}

fn set_rows(ui: &mut Ui, id: Id<Tbl>, rows: Vec<Row>) {
    if let Some(t) = ui.get_mut(id) {
        t.update(|m| m.0 = rows);
    }
}

fn selected(ui: &Ui, id: Id<Tbl>) -> Vec<String> {
    let Some(t) = ui.get(id) else {
        return Vec::new();
    };
    let keys = t.selected_keys();
    t.model()
        .0
        .iter()
        .filter(|r| keys.contains(&key_of(&r.key)))
        .map(|r| r.key.clone())
        .collect()
}

fn cursor_name(ui: &Ui, id: Id<Tbl>) -> Option<String> {
    let t = ui.get(id)?;
    let k = t.cursor_key()?;
    t.model()
        .0
        .iter()
        .find(|r| key_of(&r.key) == k)
        .map(|r| r.key.clone())
}

fn name_of(ui: &Ui, id: Id<Tbl>, key: u64) -> Option<String> {
    ui.get(id)?
        .model()
        .0
        .iter()
        .find(|r| key_of(&r.key) == key)
        .map(|r| r.key.clone())
}

fn bar(ui: &mut Ui, parent: Id<Container>) -> ToolStrip {
    ToolStrip::new(ui, parent)
}

fn page(ui: &mut Ui, stack: Id<SidebarStack>) -> Id<Container> {
    ui.add(
        stack,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .gap(Space::Sm)
            .pad(Space::Sm)
            .grow(1.0),
    )
}

struct GroupsPage {
    list_box: Id<Container>,
    catalog_note: Id<Label>,
    list: Id<Tbl>,
    group_box: Id<Container>,
    back: Id<Button>,
    sel_all: Id<Button>,
    sel_none: Id<Button>,
    install: Id<Button>,
    remove: Id<Button>,
    title: Id<Label>,
    pkgs: Id<Tbl>,
    detail: Id<Tbl>,
}

struct SearchPage {
    field: Id<SearchField>,
    go: Id<Button>,
    install: Id<Button>,
    remove: Id<Button>,
    results: Id<Tbl>,
    detail: Id<Tbl>,
}

struct InstalledPage {
    filter: Id<SearchField>,
    orphans: Id<Checkbox>,
    remove: Id<Button>,
    remove_orphans: Id<Button>,
    list: Id<Tbl>,
    detail: Id<Tbl>,
}

struct UpdatesPage {
    news_line: Id<Label>,
    news: Id<Tbl>,
    info: Id<Label>,
    check: Id<Button>,
    update: Id<Button>,
    firmware_button: Id<Button>,
    list: Id<Tbl>,
    firmware: Id<Tbl>,
}

struct TxnPage {
    title: Id<Label>,
    note: Id<Label>,

    busy: Id<Progress>,
    changes: Id<Tbl>,
    log: Id<Tbl>,
    confirm: Id<Button>,
    cancel: Id<Button>,
    close: Id<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Previewing,
    Review,
    Authorizing,
    Running,
    Done(bool),
}

struct Txn {
    t: Transaction,
    stage: Stage,
    cancel: CancelToken,
    gen_id: u64,
    changes: Vec<Change>,

    note: String,
    log: Vec<String>,

    after_aur: Vec<String>,
    warning: Option<String>,
}

pub struct Software {
    view: View,
    menu: Id<MenuBar>,
    waker: Option<Waker>,
    stack: Id<SidebarStack>,
    status: Id<StatusBar>,
    groups: GroupsPage,
    search: SearchPage,
    inst_page: InstalledPage,
    updates: UpdatesPage,
    txn_page: TxnPage,

    catalog: Option<Catalog>,
    sync: Option<pacman::SyncDb>,
    platform: &'static str,
    installed: BTreeSet<String>,
    foreign: BTreeSet<String>,
    pending: Option<Recorded>,
    news: Option<Result<Vec<news::Item>, String>>,
    firmware: Option<Result<Vec<firmware::Update>, String>>,
    checking: bool,
    open_group: Option<String>,
    checks: BTreeSet<String>,
    query: String,
    results: Vec<Package>,
    inst: [Option<Vec<Fields>>; 2],
    orphans: bool,
    detail_for: String,
    txn: Option<Txn>,
    gen_counter: u64,
    config: Config,
    component: Component,
    preferences: Option<Option<String>>,
    start_query: Option<String>,
}

impl Software {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        view: Option<String>,
        query: Option<String>,
        preferences: Option<Option<String>>,
    ) -> Software {
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                edit: vec![
                    MenuItem::new("Copy names", Command::Copy),
                    MenuItem::new("Select all", Command::SelectAll),
                ],
                view: vec![
                    MenuItem::new("Groups", Command::ViewGroups),
                    MenuItem::new("Search", Command::ViewSearch),
                    MenuItem::new("Installed", Command::ViewInstalled),
                    MenuItem::new("Updates", Command::ViewUpdates),
                    MenuItem::separator(),
                    MenuItem::new("Search or filter", Command::Find),
                    MenuItem::new("Refresh", Command::Refresh),
                ],
                menus: vec![
                    ("Package".into(), package_menu()),
                    ("Tools".into(), tools_menu()),
                ],
                ..MenuSpec::default()
            }),
            Layout::default(),
        );
        let stack = ui.add(
            root,
            SidebarStack::new(TITLES).fixed_width(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let groups = Self::build_groups(ui, stack);
        let search = Self::build_search(ui, stack);
        let inst_page = Self::build_installed(ui, stack);
        let updates = Self::build_updates(ui, stack);
        let txn_page = Self::build_txn(ui, stack);
        ui.update(stack, |s| s.set_filter(Some(vec![0, 1, 2, 3])));
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        ui.update(groups.catalog_note, |l| {
            l.set_text("Reading the package catalog...")
        });
        let view = query.as_ref().map(|_| "search".to_string()).or(view);
        if let Some(q) = &query {
            ui.update(search.field, |f| f.set_value(q.clone()));
        }
        let v = view
            .as_deref()
            .or(Some(cfg.software.view.as_str()))
            .and_then(View::parse)
            .unwrap_or(View::Groups);
        let mut s = Software {
            view: v,
            menu,
            waker: None,
            stack,
            status,
            groups,
            search,
            inst_page,
            updates,
            txn_page,
            catalog: None,
            sync: None,
            platform: rot_sys::hw::system::Platform::Pc.id(),
            installed: BTreeSet::new(),
            foreign: BTreeSet::new(),
            pending: None,
            news: None,
            firmware: None,
            checking: false,
            open_group: None,
            checks: BTreeSet::new(),
            query: String::new(),
            results: Vec::new(),
            inst: [None, None],
            orphans: false,
            detail_for: String::new(),
            txn: None,
            gen_counter: 0,
            config: cfg,
            component,
            preferences,
            start_query: query,
        };
        s.bind_keys(ui);
        if let Some(p) = problem {
            s.problem(ui, p);
        }
        s.refresh_groups(ui);
        s.refresh_updates(ui);
        s.show(ui, v);
        s
    }

    fn build_groups(ui: &mut Ui, stack: Id<SidebarStack>) -> GroupsPage {
        let p = page(ui, stack);
        let list_box = ui.add(
            p,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .grow(1.0),
        );
        let catalog_note = ui.add(list_box, Label::new("").wrap(true), Layout::default());
        ui.add(
            list_box,
            Label::new("Enter opens a group.").tone(Tone::Muted),
            Layout::default(),
        );
        let list = table(
            ui,
            list_box,
            &[
                ("Group", ColumnWidth::Chars(24.0)),
                ("Category", ColumnWidth::Chars(16.0)),
                ("State", ColumnWidth::Chars(15.0)),
                ("Installed", ColumnWidth::Chars(9.0)),
                ("Description", ColumnWidth::Fr(1.0)),
            ],
            false,
        );
        let group_box = ui.add(
            p,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .grow(1.0),
        );
        let b = bar(ui, group_box);
        let back = ui.add(b, Button::new("Back"), Layout::default());
        let sel_all = ui.add(b, Button::new("Select missing"), Layout::default());
        let sel_none = ui.add(b, Button::new("Select none"), Layout::default());
        let install = ui.add(b, Button::new("Install selected"), Layout::default());
        let remove = ui.add(b, Button::new("Remove group"), Layout::default());
        let title = ui.add(group_box, Label::new("").wrap(true), Layout::default());
        let pkgs = table(
            ui,
            group_box,
            &[
                ("", ColumnWidth::Chars(4.0)),
                ("Package", ColumnWidth::Chars(28.0)),
                ("Source", ColumnWidth::Chars(10.0)),
                ("State", ColumnWidth::Chars(14.0)),
                ("Note", ColumnWidth::Fr(1.0)),
            ],
            false,
        );
        let detail = details_table(ui, group_box);
        ui.set_hidden(group_box, true);
        GroupsPage {
            list_box,
            catalog_note,
            list,
            group_box,
            back,
            sel_all,
            sel_none,
            install,
            remove,
            title,
            pkgs,
            detail,
        }
    }

    fn build_search(ui: &mut Ui, stack: Id<SidebarStack>) -> SearchPage {
        let p = page(ui, stack);
        let b = bar(ui, p);
        let field = b.search(ui, "Search the repositories");
        let go = ui.add(b, Button::new("Search"), Layout::default());
        let install = ui.add(b, Button::new("Install"), Layout::default());
        let remove = ui.add(b, Button::new("Remove"), Layout::default());
        let results = table(
            ui,
            p,
            &[
                ("Name", ColumnWidth::Chars(25.0)),
                ("Repository", ColumnWidth::Chars(11.0)),
                ("Version", ColumnWidth::Chars(16.0)),
                ("Installed", ColumnWidth::Chars(9.0)),
                ("Description", ColumnWidth::Fr(1.0)),
            ],
            true,
        );
        set_empty(
            ui,
            results,
            Empty::new("Search the repositories.").hint("Enter a package name and press Search."),
        );
        let detail = details_table(ui, p);
        SearchPage {
            field,
            go,
            install,
            remove,
            results,
            detail,
        }
    }

    fn build_installed(ui: &mut Ui, stack: Id<SidebarStack>) -> InstalledPage {
        let p = page(ui, stack);
        let b = bar(ui, p);
        let filter = b.search(ui, "Filter installed packages");
        let orphans = ui.add(b, Checkbox::new("Orphans", false), Layout::default());
        let remove = ui.add(b, Button::new("Remove selected"), Layout::default());
        let remove_orphans = ui.add(b, Button::new("Remove orphans"), Layout::default());
        ui.set_hidden(remove_orphans, true);
        let list = table(
            ui,
            p,
            &[
                ("Name", ColumnWidth::Chars(25.0)),
                ("Version", ColumnWidth::Chars(16.0)),
                ("Size", ColumnWidth::Chars(11.0)),
                ("Description", ColumnWidth::Fr(1.0)),
            ],
            true,
        );
        let detail = details_table(ui, p);
        InstalledPage {
            filter,
            orphans,
            remove,
            remove_orphans,
            list,
            detail,
        }
    }

    fn build_updates(ui: &mut Ui, stack: Id<SidebarStack>) -> UpdatesPage {
        let p = page(ui, stack);
        let news_line = ui.add(p, Label::new("").wrap(true), Layout::default());
        let news = ui.add(
            p,
            Table::new(
                vec![
                    Column::new("Arch news").chars(70.0),
                    Column::new("Published").chars(12.0),
                    Column::new("Link").width(ColumnWidth::Fr(1.0)),
                ],
                Rows::default(),
            )
            .visible_rows(4),
            Layout::default(),
        );
        let b = bar(ui, p);
        let info = ui.add(b, Label::new(""), Layout::default().grow(1.0));
        let check = ui.add(b, Button::new("Check now"), Layout::default());
        let update = ui.add(b, Button::new("Update system"), Layout::default());
        let firmware_button = ui.add(b, Button::new("Update firmware"), Layout::default());
        ui.set_hidden(firmware_button, !firmware::available());
        let list = table(
            ui,
            p,
            &[
                ("Package", ColumnWidth::Chars(32.0)),
                ("Installed", ColumnWidth::Chars(22.0)),
                ("Available", ColumnWidth::Chars(22.0)),
            ],
            false,
        );
        let firmware = table(
            ui,
            p,
            &[
                ("Firmware", ColumnWidth::Chars(32.0)),
                ("Installed", ColumnWidth::Chars(22.0)),
                ("Available", ColumnWidth::Chars(22.0)),
                ("Summary", ColumnWidth::Fr(1.0)),
            ],
            false,
        );
        ui.set_hidden(firmware, true);
        UpdatesPage {
            news_line,
            news,
            info,
            check,
            update,
            firmware_button,
            list,
            firmware,
        }
    }

    fn build_txn(ui: &mut Ui, stack: Id<SidebarStack>) -> TxnPage {
        let p = page(ui, stack);
        let title = ui.add(p, Label::new("").wrap(true), Layout::default());
        let note = ui.add(p, Label::new("").wrap(true), Layout::default());
        let busy = ui.add(p, Progress::new().indeterminate(true), Layout::default());
        let changes = table(
            ui,
            p,
            &[
                ("Action", ColumnWidth::Chars(11.0)),
                ("Package", ColumnWidth::Chars(30.0)),
                ("Version", ColumnWidth::Chars(20.0)),
                ("Repository", ColumnWidth::Chars(12.0)),
                ("Size", ColumnWidth::Chars(12.0)),
            ],
            false,
        );
        let log = table(ui, p, &[("pacman output", ColumnWidth::Fr(1.0))], false);
        let b = bar(ui, p);
        let confirm = ui.add(b, Button::new("Confirm"), Layout::default());
        let cancel = ui.add(b, Button::new("Cancel"), Layout::default());
        let close = ui.add(b, Button::new("Close"), Layout::default());
        TxnPage {
            title,
            note,
            busy,
            changes,
            log,
            confirm,
            cancel,
            close,
        }
    }

    fn main_table(&self) -> Option<Id<Tbl>> {
        match self.view {
            View::Groups if self.open_group.is_some() => Some(self.groups.pkgs),
            View::Groups => Some(self.groups.list),
            View::Search => Some(self.search.results),
            View::Installed => Some(self.inst_page.list),
            View::Updates => Some(self.updates.list),
        }
    }

    fn detail_table(&self) -> Option<Id<Tbl>> {
        match self.view {
            View::Groups if self.open_group.is_some() => Some(self.groups.detail),
            View::Search => Some(self.search.detail),
            View::Installed => Some(self.inst_page.detail),
            _ => None,
        }
    }

    fn show(&mut self, ui: &mut Ui, v: View) {
        self.view = v;
        let page = if self.txn.is_some() {
            TXN_PAGE
        } else {
            v.index()
        };
        ui.update(self.stack, |s| s.set_value(page));
        if self.txn.is_none() {
            let focus = match v {
                View::Search => Some(self.search.field.id()),
                _ => self.main_table().map(|t| t.id()),
            };
            ui.set_focus(focus);
            let hint = match v {
                View::Groups if self.open_group.is_some() => "Enter checks or unchecks a package.",
                View::Groups => "",
                View::Search => {
                    "AUR packages are included when paru is installed; they are installed in a terminal."
                }
                View::Installed if self.installed_loaded(self.orphans).is_none() => {
                    "Reading installed packages"
                }
                View::Installed if self.orphans => {
                    "Orphans: installed as dependencies and no longer required."
                }
                View::Installed => {
                    "Packages you installed explicitly; dependencies are not listed."
                }
                View::Updates => {
                    "Update system runs a full pacman -Syu; partial upgrades are never done."
                }
            };
            self.say(ui, hint);
        }
        let Some(w) = self.waker.clone() else { return };
        match v {
            View::Installed if self.installed_loaded(self.orphans).is_none() => {
                work::installed(&w, self.orphans);
            }
            View::Updates => {
                if self.news.is_none() {
                    work::fetch_news(&w);
                }
                if self.firmware.is_none() && firmware::available() {
                    work::check_firmware(&w);
                }
            }
            _ => {}
        }
    }

    fn request_details(&mut self, ui: &mut Ui, name: &str) {
        let Some(detail) = self.detail_table() else {
            return;
        };
        if name == self.detail_for {
            return;
        }
        self.detail_for = name.to_string();
        if self.foreign.contains(name) && self.catalog_aur(name) {
            let rows = vec![
                row("n", vec!["Name".into(), name.into()]),
                row("a", vec!["Source".into(), AUR_MARK.into()]),
            ];
            set_rows(ui, detail, rows);
            return;
        }
        if let Some(w) = &self.waker {
            work::details(w, name.to_string());
        }
    }

    fn catalog_aur(&self, name: &str) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|c| c.groups.iter().any(|g| g.aur.iter().any(|a| a == name)))
    }

    fn group_rows(&self) -> Vec<Row> {
        let Some(c) = &self.catalog else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for cat in &c.categories {
            for g in c
                .groups
                .iter()
                .filter(|g| g.category == cat.id && g.available_on(self.platform))
            {
                let (n, t, st) = group_state(g, self.platform, &self.installed);
                let mut r = row(
                    g.id.clone(),
                    vec![
                        g.name.clone(),
                        cat.name.clone(),
                        st.label().into(),
                        format!("{n}/{t}"),
                        g.description.clone(),
                    ],
                );
                if st == State::Installed {
                    r.tone = Tone::Muted;
                }
                rows.push(r);
            }
        }
        rows
    }

    fn group_pkg_rows(&self) -> Vec<Row> {
        let Some(g) = self
            .open_group
            .as_deref()
            .and_then(|id| self.catalog.as_ref()?.group(id))
        else {
            return Vec::new();
        };
        group_packages(g, self.platform)
            .into_iter()
            .map(|p| {
                let inst = self.installed.contains(&p.name);
                let mut r = row(
                    p.name.clone(),
                    vec![
                        if self.checks.contains(&p.name) {
                            "[x]".into()
                        } else {
                            "[ ]".into()
                        },
                        p.name,
                        p.source.to_string(),
                        if inst { "installed" } else { "not installed" }.into(),
                        if p.source == Source::Aur {
                            AUR_MARK.into()
                        } else {
                            String::new()
                        },
                    ],
                );
                if p.source == Source::Aur {
                    r.tone = Tone::Warning;
                } else if inst {
                    r.tone = Tone::Muted;
                }
                r
            })
            .collect()
    }

    fn refresh_groups(&mut self, ui: &mut Ui) {
        let open = self
            .open_group
            .as_deref()
            .and_then(|id| self.catalog.as_ref()?.group(id))
            .map(|g| (g.name.clone(), g.description.clone(), g.required));
        if self.open_group.is_some() && open.is_none() {
            self.open_group = None;
        }
        ui.set_hidden(self.groups.list_box, open.is_some());
        ui.set_hidden(self.groups.group_box, open.is_none());
        match open {
            Some((title, desc, required)) => {
                ui.update(self.groups.title, |l| {
                    l.set_text(format!("{title}: {desc}"))
                });
                ui.set_hidden(self.groups.remove, required);
                set_rows(ui, self.groups.pkgs, self.group_pkg_rows());
            }
            None => set_rows(ui, self.groups.list, self.group_rows()),
        }
    }

    fn open_group(&mut self, ui: &mut Ui, id: Option<String>) {
        self.open_group = id;
        self.checks = self.group_missing();
        self.detail_for.clear();
        set_rows(ui, self.groups.detail, Vec::new());
        self.refresh_groups(ui);
        self.show(ui, View::Groups);
    }

    fn search_rows(&self) -> Vec<Row> {
        self.results
            .iter()
            .map(|p| {
                row(
                    p.name.clone(),
                    vec![
                        p.name.clone(),
                        p.repo.clone(),
                        p.version.clone(),
                        if p.installed { "yes" } else { "no" }.into(),
                        if p.repo == model::AUR_REPO {
                            format!("{AUR_MARK}. {}", p.description)
                        } else if p.repo == flatpak::REPO {
                            format!("{}. {}", flatpak::MARK, p.description)
                        } else {
                            p.description.clone()
                        },
                    ],
                )
            })
            .collect()
    }

    fn installed_loaded(&self, orphans: bool) -> Option<&[Fields]> {
        self.inst.get(usize::from(orphans))?.as_deref()
    }

    fn installed_rows(&self, ui: &Ui) -> Vec<Row> {
        let query = ui
            .get(self.inst_page.filter)
            .map(|f| f.value().to_owned())
            .unwrap_or_default();
        let Some(blocks) = self.installed_loaded(self.orphans) else {
            return Vec::new();
        };
        let mut finder = Finder::new();
        for b in blocks {
            finder.add([
                (Field::Title, field(b, "Name")),
                (Field::Description, field(b, "Description")),
            ]);
        }
        finder
            .run(&query)
            .into_iter()
            .filter_map(|f| {
                let b = blocks.get(f.item)?;
                let mut r = row(
                    field(b, "Name"),
                    vec![
                        field(b, "Name").into(),
                        field(b, "Version").into(),
                        field(b, "Installed Size").into(),
                        field(b, "Description").into(),
                    ],
                );
                r.marks = f.marks;
                Some(r)
            })
            .collect()
    }

    fn refresh_installed(&mut self, ui: &mut Ui) {
        let rows = self.installed_rows(ui);
        let n = rows.len();
        let note = if self.installed_loaded(self.orphans).is_none() {
            Empty::new("Reading installed packages.")
        } else if self.orphans {
            Empty::new("No orphaned packages.")
        } else {
            Empty::new("No explicitly installed packages.")
        };
        set_empty(ui, self.inst_page.list, note);
        set_rows(ui, self.inst_page.list, rows);
        ui.set_hidden(self.inst_page.remove_orphans, !self.orphans);
        if self.installed_loaded(self.orphans).is_some() && self.view == View::Installed {
            self.say(ui, rot_core::fmt::count(n, "package", "packages"));
        }
    }

    fn update_info(&self) -> String {
        match &self.pending {
            None => "No update check is recorded yet. Check now, or enable the timer in Settings."
                .into(),
            Some(p) => {
                let when = if p.checked == 0 {
                    "unknown".to_string()
                } else {
                    rot_core::fmt::date(p.checked as i64)
                };
                if p.updates.is_empty() {
                    format!("The system is up to date (checked {when}).")
                } else {
                    format!("{} updates are pending (checked {when}).", p.updates.len())
                }
            }
        }
    }

    fn news_line(&self) -> String {
        match &self.news {
            None => "Reading Arch news".into(),
            Some(Err(e)) => format!("Arch news could not be read: {e}"),
            Some(Ok(v)) if v.is_empty() => "No unread Arch news since your last upgrade.".into(),
            Some(Ok(v)) => format!(
                "{} Arch news item(s) since your last upgrade. Read them before updating; Enter opens one.",
                v.len()
            ),
        }
    }

    fn refresh_updates(&mut self, ui: &mut Ui) {
        let line = self.news_line();
        ui.update(self.updates.news_line, |l| l.set_text(line));
        let news: Vec<Row> = match &self.news {
            Some(Ok(items)) => items
                .iter()
                .map(|i| {
                    let mut r = row(
                        i.link.clone(),
                        vec![
                            i.title.clone(),
                            rot_core::fmt::date(i.published),
                            i.link.clone(),
                        ],
                    );
                    r.tone = Tone::Warning;
                    r
                })
                .collect(),
            _ => Vec::new(),
        };
        ui.set_hidden(self.updates.news, news.is_empty());
        set_rows(ui, self.updates.news, news);
        let info = self.update_info();
        ui.update(self.updates.info, |l| l.set_text(info));
        ui.set_disabled(self.updates.check, self.checking);
        let rows = self
            .pending
            .as_ref()
            .map(|p| {
                p.updates
                    .iter()
                    .map(|u| {
                        row(
                            u.name.clone(),
                            vec![u.name.clone(), u.from.clone(), u.to.clone()],
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let note = match &self.pending {
            Some(_) => Empty::new("The system is up to date."),
            None => Empty::new("No update check is recorded yet.").hint("Choose Check now."),
        };
        set_empty(ui, self.updates.list, note);
        set_rows(ui, self.updates.list, rows);
        let firmware_rows: Vec<Row> = match &self.firmware {
            Some(Ok(list)) => list
                .iter()
                .map(|u| {
                    row(
                        u.device.clone(),
                        vec![
                            u.device.clone(),
                            u.from.clone(),
                            u.to.clone(),
                            u.summary.clone(),
                        ],
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        ui.set_hidden(self.updates.firmware, firmware_rows.is_empty());
        ui.set_disabled(self.updates.firmware_button, firmware_rows.is_empty());
        set_rows(ui, self.updates.firmware, firmware_rows);
    }

    fn begin(&mut self, ui: &mut Ui, t: Transaction, after_aur: Vec<String>) {
        if let Err(e) = t.validate() {
            self.problem(ui, format!("Refused: {e:#}"));
            return;
        }
        let Some(w) = self.waker.clone() else { return };
        self.gen_counter += 1;
        self.txn = Some(Txn {
            t: t.clone(),
            stage: Stage::Previewing,
            cancel: CancelToken::new(),
            gen_id: self.gen_counter,
            changes: Vec::new(),
            note: "Computing the preview".into(),
            log: Vec::new(),
            after_aur,
            warning: None,
        });
        match &t {
            Transaction::CleanCache { keep } => {
                if let Some(x) = self.txn.as_mut() {
                    x.stage = Stage::Review;
                    x.note = format!(
                        "Removes cached package files except the newest {keep} version(s) of each package."
                    );
                    x.changes = vec![Change {
                        kind: Kind::Remove,
                        name: "old cached package versions".into(),
                        version: format!("keep {keep}"),
                        repo: "cache".into(),
                        size: 0,
                    }];
                }
            }
            _ => work::preview(&w, self.gen_counter, t, self.installed.clone()),
        }
        self.refresh_txn(ui);
        self.show(ui, self.view);
    }

    fn install(&mut self, ui: &mut Ui, names: Vec<String>, aur: Vec<String>) {
        if names.is_empty() {
            if aur.is_empty() {
                self.say(ui, "Nothing selected.");
            } else {
                self.run_paru(ui, aur);
            }
            return;
        }
        self.begin(ui, Transaction::install(names), aur);
    }

    fn update_firmware(&mut self, ui: &mut Ui) {
        let argv =
            rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &firmware::argv());
        if let Some(w) = &self.waker {
            self.firmware = None;
            work::terminal(w, "firmware".into(), argv);
        }
        self.say(ui, "fwupdmgr opened in a terminal.");
    }

    fn is_flatpak(&self, name: &str, installed: bool) -> bool {
        self.results
            .iter()
            .any(|p| p.name == name && p.repo == flatpak::REPO && (!installed || p.installed))
    }

    fn run_flatpak(&mut self, ui: &mut Ui, verb: Verb, ids: Vec<String>) {
        match flatpak::argv(verb, &ids) {
            Ok(argv) => {
                let argv =
                    rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &argv);
                if let Some(w) = &self.waker {
                    work::terminal(w, format!("flatpak ({})", ids.join(" ")), argv);
                }
                self.say(ui, "flatpak opened in a terminal.");
            }
            Err(e) => self.problem(ui, format!("Refused: {e:#}")),
        }
    }

    fn run_paru(&mut self, ui: &mut Ui, names: Vec<String>) {
        match model::paru_argv(&names) {
            Ok(argv) => {
                let argv =
                    rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &argv);
                if let Some(w) = &self.waker {
                    work::terminal(w, format!("paru ({})", names.join(" ")), argv);
                }
                self.say(
                    ui,
                    format!(
                        "paru opened in a terminal for {}. {AUR_MARK}: review each PKGBUILD there.",
                        names.join(" ")
                    ),
                );
            }
            Err(e) => self.problem(ui, format!("Refused: {e:#}")),
        }
    }

    fn remove(&mut self, ui: &mut Ui, names: Vec<String>) {
        if names.is_empty() {
            self.say(ui, "Nothing selected.");
            return;
        }
        self.begin(ui, Transaction::Remove(names), Vec::new());
    }

    fn preview_done(&mut self, ui: &mut Ui, id: u64, r: Result<Vec<Change>, String>) {
        let Some(x) = self.txn.as_mut().filter(|x| x.gen_id == id) else {
            return;
        };
        match r {
            Ok(rows) => {
                let snapshot = matches!(x.t, Transaction::Upgrade { .. })
                    .then(pacman::snapshot_note)
                    .flatten();
                x.note = if rows.is_empty() {
                    "Nothing to do.".into()
                } else {
                    [
                        Some(model::summary(&rows)),
                        x.warning.clone(),
                        snapshot.map(String::from),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("\n")
                };
                x.changes = rows;
                x.stage = Stage::Review;
            }
            Err(e) => {
                x.note = e;
                x.changes.clear();
                x.stage = Stage::Done(false);
            }
        }
        self.refresh_txn(ui);
    }

    fn confirm(&mut self, ui: &mut Ui) {
        let Some(x) = self.txn.as_mut() else { return };
        if x.stage != Stage::Review || x.changes.is_empty() {
            return;
        }
        let t = x.t.clone();
        if pacman::is_locked() {
            x.note = work::LOCK_TEXT.into();
            x.stage = Stage::Done(false);
            return self.refresh_txn(ui);
        }
        if rot_sys::tools::find("pkexec").is_none() {
            let cmd = model::manual_command(&t).unwrap_or_default();
            x.log = vec![
                "pkexec (polkit) is not installed. Run this in a terminal:".into(),
                cmd,
            ];
            x.note = "pkexec is missing; nothing was changed.".into();
            x.stage = Stage::Done(false);
            return self.refresh_txn(ui);
        }
        let Some(w) = self.waker.clone() else { return };
        x.stage = Stage::Authorizing;
        x.note = "Waiting for authorization.".into();
        work::run_transaction(&w, t, x.cancel.clone());
        self.refresh_txn(ui);
    }

    fn txn_done(&mut self, ui: &mut Ui, r: Result<(), String>) {
        let Some(x) = self.txn.as_mut() else { return };
        let ok = r.is_ok();
        match r {
            Ok(()) => {
                x.note = "Done.".into();
                if matches!(x.t, Transaction::Upgrade { .. }) {
                    self.pending = Some(Recorded {
                        checked: rot_core::fmt::now().max(0) as u64,
                        updates: Vec::new(),
                    });
                    self.news = None;
                }
            }
            Err(e) => {
                x.log.push(String::new());
                x.log.extend(e.lines().map(String::from));
                x.note = e.lines().next().unwrap_or("Failed.").to_string();
            }
        }
        x.stage = Stage::Done(ok);
        let extras = ok && matches!(x.t, Transaction::Upgrade { .. });
        let aur = if ok {
            std::mem::take(&mut x.after_aur)
        } else {
            Vec::new()
        };
        self.inst = [None, None];
        if let Some(w) = &self.waker {
            work::inventory(w);
        }
        self.refresh_txn(ui);
        self.refresh_updates(ui);
        if !aur.is_empty() {
            self.run_paru(ui, aur);
        }
        if extras {
            self.run_extras(ui);
        }
    }

    fn run_extras(&mut self, ui: &mut Ui) {
        let cfg = rot_core::appearance::load_config().map(|c| c.updates);
        if cfg.is_ok_and(|c| rot_core::extras::steps(&c).is_empty()) {
            return;
        }
        let argv = ["rot", "update", "--extras"].map(String::from).to_vec();
        let argv = rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &argv);
        if let Some(w) = &self.waker {
            work::terminal(w, "extra updates".into(), argv);
        }
        self.say(ui, "Flatpak and AUR updates opened in a terminal.");
    }

    fn log_line(&mut self, ui: &mut Ui, l: String) {
        let Some(x) = self.txn.as_mut() else { return };
        x.log.push(l.clone());
        if x.stage == Stage::Authorizing {
            x.stage = Stage::Running;
            x.note = "Running pacman. Do not turn the computer off.".into();
            return self.refresh_txn(ui);
        }
        let n = x.log.len();
        ui.set_hidden(self.txn_page.log, false);
        ui.set_hidden(self.txn_page.changes, true);
        if let Some(t) = ui.get_mut(self.txn_page.log) {
            t.update(|m| m.0.push(row(format!("{n}"), vec![l])));
            t.scroll_to_row(n - 1);
        }
    }

    fn refresh_txn(&mut self, ui: &mut Ui) {
        let Some(x) = &self.txn else { return };
        let (stage, note) = (x.stage, x.note.clone());
        let title = match &x.t {
            Transaction::Upgrade { install } if install.is_empty() => "Update system".to_string(),
            Transaction::Upgrade { install } => {
                format!("Update system and install {}", install.join(" "))
            }
            Transaction::Remove(p) => format!("Remove {}", p.join(" ")),
            Transaction::CleanCache { .. } => "Clean cache".into(),
        };
        let action = match &x.t {
            Transaction::Upgrade { install } if install.is_empty() => "Update system",
            Transaction::Upgrade { .. } => "Update system and install",
            Transaction::Remove(_) => "Remove",
            Transaction::CleanCache { .. } => "Clean",
        };
        let changes: Vec<Row> = x
            .changes
            .iter()
            .map(|c| {
                let mut r = row(
                    format!("{}:{}", c.kind.label(), c.name),
                    vec![
                        c.kind.label().into(),
                        c.name.clone(),
                        c.version.clone(),
                        c.repo.clone(),
                        rot_core::fmt::bytes(c.size),
                    ],
                );
                if c.kind == Kind::Remove {
                    r.tone = Tone::Warning;
                }
                r
            })
            .collect();
        let log: Vec<Row> = x
            .log
            .iter()
            .enumerate()
            .map(|(i, l)| row(format!("{}", i + 1), vec![l.clone()]))
            .collect();
        let has_changes = !changes.is_empty();
        let show_log =
            matches!(stage, Stage::Running) || (!log.is_empty() && matches!(stage, Stage::Done(_)));
        let tp = &self.txn_page;
        ui.update(tp.title, |l| l.set_text(title));
        ui.update(tp.note, |l| l.set_text(note));
        ui.update(tp.confirm, |b| b.set_label(action));
        set_rows(ui, tp.changes, changes);
        let n = log.len();
        set_rows(ui, tp.log, log);
        if n > 0 {
            ui.update(tp.log, |t| t.scroll_to_row(n - 1));
        }
        ui.set_hidden(
            tp.busy,
            !matches!(
                stage,
                Stage::Previewing | Stage::Authorizing | Stage::Running
            ),
        );
        ui.set_hidden(tp.log, !show_log);
        ui.set_hidden(tp.changes, show_log || !has_changes);
        let review = stage == Stage::Review;
        ui.set_hidden(tp.confirm, !(review && has_changes));
        ui.set_hidden(
            tp.cancel,
            !matches!(
                stage,
                Stage::Previewing | Stage::Review | Stage::Authorizing
            ),
        );
        ui.set_hidden(tp.close, !matches!(stage, Stage::Done(_)));
        let focus = match stage {
            Stage::Review if has_changes => Some(tp.confirm.id()),
            Stage::Done(_) => Some(tp.close.id()),
            _ => None,
        };
        if focus.is_some() {
            ui.set_focus(focus);
        }
        if stage == Stage::Review {
            self.say(
                ui,
                "Review the changes above. Nothing happens until you confirm.",
            );
        }
    }

    fn end_txn(&mut self, ui: &mut Ui) {
        if let Some(x) = self.txn.take_if(|x| x.stage == Stage::Authorizing) {
            x.cancel.cancel();
        }
        self.txn = None;
        self.say(ui, "");
        self.refresh_groups(ui);
        self.show(ui, self.view);
    }

    fn recorded(&mut self, ui: &mut Ui, r: Result<Option<Recorded>, String>) {
        match r {
            Ok(Some(p)) => self.pending = Some(p),
            Ok(None) => {}
            Err(e) => self.problem(ui, e),
        }
        self.refresh_updates(ui);
    }

    fn msg(&mut self, ui: &mut Ui, m: Msg) {
        match m {
            Msg::Startup {
                catalog,
                sync,
                pending,
                platform,
            } => {
                self.platform = platform;
                self.sync = sync.ok();
                let note = match catalog {
                    Ok(c) => {
                        self.catalog = Some(c);
                        String::new()
                    }
                    Err(e) => format!("The package catalog is unreadable: {e}"),
                };
                ui.update(self.groups.catalog_note, |l| l.set_text(note));
                self.recorded(ui, pending);
                self.refresh_groups(ui);
            }
            Msg::Pending(r) => self.recorded(ui, r),
            Msg::Inventory(r) => match r {
                Ok((i, f)) => {
                    self.installed = i;
                    self.foreign = f;
                    self.refresh_groups(ui);
                    if self.view == View::Installed
                        && self.installed_loaded(self.orphans).is_none()
                        && let Some(w) = self.waker.clone()
                    {
                        work::installed(&w, self.orphans);
                    }
                }
                Err(e) => self.problem(ui, format!("Cannot read installed packages: {e}")),
            },
            Msg::Search(q, r) => {
                if q != self.query {
                    return;
                }
                match r {
                    Ok(v) => {
                        let n = v.len();
                        self.results = v;
                        set_empty(
                            ui,
                            self.search.results,
                            Empty::new(format!("No packages match \"{q}\".")),
                        );
                        set_rows(ui, self.search.results, self.search_rows());
                        self.say(ui, format!("{n} package(s) match \"{q}\"."));
                    }
                    Err(e) => self.problem(ui, format!("Search failed: {e}")),
                }
            }
            Msg::Installed(orphans, r) => match r {
                Ok(v) => {
                    if let Some(slot) = self.inst.get_mut(usize::from(orphans)) {
                        *slot = Some(v);
                    }
                    if orphans == self.orphans {
                        self.refresh_installed(ui);
                    }
                }
                Err(e) => self.problem(ui, format!("Cannot list packages: {e}")),
            },
            Msg::Updates(r) => {
                self.checking = false;
                match r {
                    Ok(u) => {
                        let n = u.len();
                        self.pending = Some(Recorded {
                            checked: rot_core::fmt::now().max(0) as u64,
                            updates: u,
                        });
                        self.say(ui, format!("Checked: {n} update(s) pending."));
                    }
                    Err(e) => self.problem(ui, format!("Update check failed: {e}")),
                }
                self.refresh_updates(ui);
            }
            Msg::Firmware(r) => {
                match &r {
                    Ok(list) if !list.is_empty() => {
                        self.say(ui, format!("{} firmware update(s) available.", list.len()));
                    }
                    Ok(_) => {}
                    Err(e) => self.problem(ui, format!("Firmware check failed: {e}")),
                }
                self.firmware = Some(r);
                self.refresh_updates(ui);
            }
            Msg::News(r) => {
                self.news = Some(r);
                self.refresh_updates(ui);
            }
            Msg::Details(name, r) => {
                if name != self.detail_for {
                    return;
                }
                let rows = match r {
                    Ok(f) => model::detail_rows(&f)
                        .into_iter()
                        .map(|(k, v)| row(k.clone(), vec![k, v]))
                        .collect(),
                    Err(e) => vec![row("e", vec!["Error".into(), e])],
                };
                if let Some(d) = self.detail_table() {
                    set_rows(ui, d, rows);
                }
            }
            Msg::Preview(id, r) => self.preview_done(ui, id, r),
            Msg::Line(l) => self.log_line(ui, l),
            Msg::TxnDone(r) => self.txn_done(ui, r),
            Msg::Terminal(what, r) => {
                if what == "firmware"
                    && let Some(w) = &self.waker
                {
                    work::check_firmware(w);
                }
                match r {
                    Ok(()) => self.say(ui, format!("{what} finished.")),
                    Err(e) => self.problem(ui, format!("{what}: {e}")),
                }
                self.inst = [None, None];
                if let Some(w) = &self.waker {
                    work::inventory(w);
                }
            }
        }
    }

    fn clicked(&mut self, ui: &mut Ui, w: WidgetId) {
        let (g, s, i, u, t) = (
            &self.groups,
            &self.search,
            &self.inst_page,
            &self.updates,
            &self.txn_page,
        );
        if w == g.back {
            self.open_group(ui, None);
        } else if w == g.sel_all || w == g.sel_none {
            self.checks = if w == g.sel_all {
                self.group_missing()
            } else {
                BTreeSet::new()
            };
            set_rows(ui, self.groups.pkgs, self.group_pkg_rows());
        } else if w == g.install {
            match self.group_checked() {
                Ok(sel) => {
                    let note = sel.unavailable_note();
                    self.install(
                        ui,
                        sel.repo.into_iter().collect(),
                        sel.aur.into_iter().collect(),
                    );
                    if let Some(n) = note {
                        self.say(ui, n);
                    }
                }
                Err(e) => self.problem(ui, e),
            }
        } else if w == g.remove {
            let group = self
                .open_group
                .as_deref()
                .and_then(|id| self.catalog.as_ref()?.group(id));
            let warning = group
                .and_then(|g| g.removal_warning.as_deref())
                .map(str::to_owned);
            let names: Vec<String> = group
                .map(|g| {
                    group_packages(g, self.platform)
                        .into_iter()
                        .filter(|p| p.source != Source::Aur && self.installed.contains(&p.name))
                        .map(|p| p.name)
                        .collect()
                })
                .unwrap_or_default();
            self.remove(ui, names);
            if let Some(x) = self.txn.as_mut() {
                x.warning = warning;
            }
        } else if w == s.go {
            self.run_search(ui);
        } else if w == s.install {
            let (apps, rest): (Vec<String>, Vec<String>) = selected(ui, self.search.results)
                .into_iter()
                .partition(|n| self.is_flatpak(n, false));
            let only_apps = rest.is_empty() && !apps.is_empty();
            if !apps.is_empty() {
                self.run_flatpak(ui, Verb::Install, apps);
            }
            let (aur, names): (Vec<String>, Vec<String>) = rest
                .into_iter()
                .filter(|n| !self.installed.contains(n))
                .partition(|n| {
                    self.results
                        .iter()
                        .any(|p| p.name == *n && p.repo == model::AUR_REPO)
                });
            if !only_apps {
                self.install(ui, names, aur);
            }
        } else if w == s.remove || w == i.remove {
            let table = if w == s.remove { s.results } else { i.list };
            let (apps, rest): (Vec<String>, Vec<String>) = selected(ui, table)
                .into_iter()
                .partition(|n| self.is_flatpak(n, true));
            let only_apps = rest.is_empty() && !apps.is_empty();
            if !apps.is_empty() {
                self.run_flatpak(ui, Verb::Remove, apps);
            }
            let names = rest
                .into_iter()
                .filter(|n| self.installed.contains(n))
                .collect();
            if !only_apps {
                self.remove(ui, names);
            }
        } else if w == i.remove_orphans {
            let names = self.inst[1]
                .as_deref()
                .map(model::names_of)
                .unwrap_or_default();
            self.remove(ui, names);
        } else if w == u.check {
            if let Some(w) = &self.waker {
                self.checking = true;
                work::check_updates(w);
                work::fetch_news(w);
                if firmware::available() {
                    work::check_firmware(w);
                }
                self.news = None;
                self.refresh_updates(ui);
                self.say(ui, "Checking for updates with checkupdates");
            }
        } else if w == u.firmware_button {
            self.update_firmware(ui);
        } else if w == u.update {
            self.begin(
                ui,
                Transaction::Upgrade {
                    install: Vec::new(),
                },
                Vec::new(),
            );
        } else if w == t.confirm {
            self.confirm(ui);
        } else if w == t.cancel || w == t.close {
            self.end_txn(ui);
        }
    }

    fn group_missing(&self) -> BTreeSet<String> {
        self.open_group
            .as_deref()
            .and_then(|id| self.catalog.as_ref()?.group(id))
            .map(|g| {
                group_packages(g, self.platform)
                    .into_iter()
                    .filter(|p| !self.installed.contains(&p.name))
                    .map(|p| p.name)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn group_checked(&self) -> Result<Selection, String> {
        let Some((c, g)) = self
            .catalog
            .as_ref()
            .zip(self.open_group.as_deref())
            .and_then(|(c, id)| Some((c, c.group(id)?)))
        else {
            return Ok(Selection::default());
        };
        let excluded: BTreeSet<String> = g
            .all_packages()
            .map(|(p, _)| p.to_string())
            .filter(|p| !self.checks.contains(p) || self.installed.contains(p))
            .collect();
        let sel = c
            .resolve(
                std::slice::from_ref(&g.id),
                None,
                &excluded,
                self.platform,
                pacman::multilib_enabled(),
                self.sync.as_ref(),
            )
            .map_err(|e| format!("{e:#}"))?;
        match sel.skipped.get(&g.id) {
            Some(why) => Err(format!("{}: {why}", g.name)),
            None => Ok(sel),
        }
    }

    fn run_search(&mut self, ui: &mut Ui) {
        let q = ui
            .get(self.search.field)
            .map(|t| t.value().trim().to_string())
            .unwrap_or_default();
        if q.is_empty() {
            return;
        }
        if let Some(w) = &self.waker {
            work::search(w, q.clone());
        }
        self.query = q.clone();
        self.say(ui, format!("Searching for \"{q}\""));
    }

    fn activated(&mut self, ui: &mut Ui, w: WidgetId, key: u64) {
        if w == self.updates.news {
            if let Some(l) = name_of(ui, self.updates.news, key) {
                work::open_url(l);
            }
            return;
        }
        if w == self.groups.list {
            if let Some(id) = name_of(ui, self.groups.list, key) {
                self.open_group(ui, Some(id));
            }
        } else if w == self.groups.pkgs {
            let Some(name) = name_of(ui, self.groups.pkgs, key) else {
                return;
            };
            if !self.checks.remove(&name) {
                self.checks.insert(name.clone());
            }
            set_rows(ui, self.groups.pkgs, self.group_pkg_rows());
            self.request_details(ui, &name);
        } else if (w == self.search.results || w == self.inst_page.list)
            && let Some(name) = name_of(ui, self.main_table().unwrap_or(self.search.results), key)
        {
            self.detail_for.clear();
            self.request_details(ui, &name);
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::Quit | Command::Close => self.quit(ui),
            Command::UpdateFlatpak => self.run_flatpak(ui, Verb::Update, Vec::new()),
            Command::UpdateFirmware => self.update_firmware(ui),
            Command::CleanCache => {
                if self.txn.is_none() {
                    let keep = self.config.software.cache_keep;
                    self.begin(ui, Transaction::CleanCache { keep }, Vec::new());
                }
            }
            Command::Refresh => {
                if self.txn.is_some() {
                    return;
                }
                self.inst = [None, None];
                self.news = None;
                if let Some(w) = self.waker.clone() {
                    work::inventory(&w);
                }
                if let Some(w) = self.waker.clone() {
                    work::load_pending(&w);
                }
                self.show(ui, self.view);
            }
            Command::Find => {
                let f = match self.view {
                    View::Installed => self.inst_page.filter.id(),
                    _ => {
                        self.goto(ui, View::Search);
                        self.search.field.id()
                    }
                };
                ui.set_focus(Some(f));
            }
            Command::Copy => {
                if let Some(t) = self.main_table() {
                    let names = selected(ui, t);
                    if !names.is_empty() {
                        ui.set_clipboard(names.join("\n"));
                    }
                }
            }
            Command::SelectAll => {
                if let Some(t) = self.main_table() {
                    ui.update(t, |tb| {
                        let keys: Vec<u64> =
                            (0..tb.model().len()).map(|r| tb.model().key(r)).collect();
                        tb.select_keys(&keys)
                    });
                }
            }
            Command::Install => {
                if let Some(w) = self.page_button(false) {
                    self.clicked(ui, w);
                }
            }
            Command::Remove => {
                if let Some(w) = self.page_button(true) {
                    self.clicked(ui, w);
                }
            }
            Command::UpdateSystem => self.clicked(ui, self.updates.update.id()),
            Command::CheckUpdates => self.clicked(ui, self.updates.check.id()),
            Command::ViewGroups => self.goto(ui, View::Groups),
            Command::ViewSearch => self.goto(ui, View::Search),
            Command::ViewInstalled => self.goto(ui, View::Installed),
            Command::ViewUpdates => self.goto(ui, View::Updates),
        }
    }

    fn page_button(&self, remove: bool) -> Option<WidgetId> {
        match (self.view, remove) {
            (View::Groups, false) => Some(self.groups.install.id()),
            (View::Groups, true) => Some(self.groups.remove.id()),
            (View::Search, false) => Some(self.search.install.id()),
            (View::Search | View::Installed, true) => Some(if self.view == View::Search {
                self.search.remove.id()
            } else {
                self.inst_page.remove.id()
            }),
            _ => None,
        }
    }

    fn goto(&mut self, ui: &mut Ui, v: View) {
        if self
            .txn
            .as_ref()
            .is_some_and(|x| matches!(x.stage, Stage::Authorizing | Stage::Running))
        {
            self.problem(
                ui,
                "A transaction is in progress; wait for it to finish or cancel the authorization.",
            );
            ui.update(self.stack, |s| s.set_value(TXN_PAGE));
            return;
        }
        self.txn = None;
        if v != self.view && self.open_group.is_some() {
            self.open_group = None;
            self.refresh_groups(ui);
        }
        self.show(ui, v);
    }

    fn quit(&mut self, ui: &mut Ui) {
        if let Some(x) = self.txn.take_if(|x| x.stage == Stage::Authorizing) {
            x.cancel.cancel();
        }
        if self.txn.as_ref().is_some_and(|x| x.stage == Stage::Running) {
            self.problem(
                ui,
                "A transaction is running; quit after it finishes so pacman is not interrupted.",
            );
        } else {
            ui.quit();
        }
    }
}

impl App for Software {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        work::startup(&waker);
        work::inventory(&waker);
        if self.view == View::Installed {
            work::installed(&waker, false);
        }
        work::fetch_news(&waker);
        self.waker = Some(waker);
        if self.start_query.take().is_some() {
            self.run_search(ui);
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        match msg.downcast::<Msg>() {
            Ok(m) => self.msg(ui, *m),
            Err(msg) => {
                if let Ok(f) = msg.downcast::<JobFailed>() {
                    self.problem(ui, f.to_string());
                }
            }
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::Clicked(w) => self.clicked(ui, w),
            Event::SelectionChanged(w, i) if w == self.stack.id() => {
                if let Some(v) = View::ALL.get(i) {
                    self.goto(ui, *v);
                }
            }
            Event::RowSelected(w, Some(_)) => {
                let in_list = [self.groups.pkgs, self.search.results, self.inst_page.list]
                    .iter()
                    .any(|t| w == *t);
                if in_list
                    && let Some(k) =
                        cursor_name(ui, self.main_table().unwrap_or(self.search.results))
                {
                    self.request_details(ui, &k);
                }
            }
            Event::RowActivated(w, key) => self.activated(ui, w, key),
            Event::Submitted(w) if w == self.search.field.id() => self.run_search(ui),
            Event::Changed(w) if w == self.inst_page.filter.id() => self.refresh_installed(ui),
            Event::Toggled(w, on) if w == self.inst_page.orphans.id() => {
                self.orphans = on;
                ui.update(self.inst_page.filter, |f| f.set_value(""));
                self.refresh_installed(ui);
                self.show(ui, View::Installed);
            }
            _ => {}
        }
    }
}

fn package_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Install", Command::Install),
        MenuItem::new("Remove", Command::Remove),
        MenuItem::separator(),
        MenuItem::new("Update system", Command::UpdateSystem),
        MenuItem::new("Check now", Command::CheckUpdates),
    ]
}

fn tools_menu() -> Vec<MenuItem> {
    let mut items = vec![MenuItem::new("Clean package cache", Command::CleanCache)];
    if flatpak::available() {
        items.push(MenuItem::new("Update Flatpak apps", Command::UpdateFlatpak));
    }
    if firmware::available() {
        items.push(MenuItem::new("Update firmware", Command::UpdateFirmware));
    }
    items
}

impl StatusReport for Software {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl Configured for Software {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> Standard<'_> {
        Standard {
            component: &self.component,
            keys: &self.config.keys,
            menu: self.menu,
            about: rot_ui::about!("Software", "org.rot.Software"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        self.config = loaded.value;
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
    }
}
