//! The window: menu bar, view sidebar, the view shown (or the transaction
//! pane that replaces it while a change is previewed and run) and the
//! status line. A view's widgets exist only while it is shown; its data
//! lives here.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use rot_core::catalog::{Catalog, Source};
use rot_core::news;
use rot_core::pacman::{self, Package, Transaction};
use rot_ui::{
    Align, App, Button, Checkbox, Column, Container, Event, Id, Label, Layout, List, ListRow, Menu,
    MenuBar, MenuItem, Message, Rgba, Scope, Separator, Space, Table, TableModel, TextInput, Ui,
    Waker, WidgetId,
};

use crate::model::{
    self, AUR_MARK, Change, Fields, Kind, Pending, State, field, group_packages, group_state,
};
use crate::work::{self, Msg};

pub const VIEWS: [&str; 4] = ["groups", "search", "installed", "updates"];
const TITLES: [&str; 4] = ["Groups", "Search", "Installed", "Updates"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Groups,
    Search,
    Installed,
    Updates,
}

const ALL: [View; 4] = [View::Groups, View::Search, View::Installed, View::Updates];

impl View {
    fn index(self) -> usize {
        ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

// ── table rows ──────────────────────────────────────────────────────────

fn key_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Normal,
    Muted,
    Warn,
}

#[derive(Clone)]
struct Row {
    key: String,
    cells: Vec<String>,
    tone: Tone,
}

fn row(key: impl Into<String>, cells: Vec<String>) -> Row {
    Row {
        key: key.into(),
        cells,
        tone: Tone::Normal,
    }
}

struct Rows {
    rows: Vec<Row>,
    muted: Rgba,
    warning: Rgba,
}

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, r: usize) -> u64 {
        key_of(&self.rows[r].key)
    }
    fn cell(&self, r: usize, c: usize) -> rot_ui::Cell {
        let row = &self.rows[r];
        let cell = rot_ui::Cell::text(row.cells.get(c).map_or("", String::as_str));
        match row.tone {
            Tone::Normal => cell,
            Tone::Muted => cell.fg(self.muted),
            Tone::Warn => cell.fg(self.warning),
        }
    }
}

type Tbl = Table<Rows>;

fn cols(spec: &[(&str, f32)]) -> Vec<Column> {
    spec.iter()
        .map(|(t, w)| Column::new(*t).width(*w))
        .collect()
}

// ── state ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Back,
    SelAll,
    SelNone,
    GroupInstall,
    GroupRemove,
    Search,
    InstallSel,
    RemoveSel,
    RemoveOrphans,
    Check,
    UpdateAll,
    Confirm,
    InstallOnly,
    Cancel,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Previewing,
    Review,
    Running,
    Done(bool),
}

struct Txn {
    t: Transaction,
    stage: Stage,
    gen_id: u64,
    changes: Vec<Change>,
    /// Packages for "install without updating", offered next to the
    /// default "update and install" while updates are pending.
    alt: Option<Vec<String>>,
    note: String,
    log: Vec<String>,
    /// AUR packages to hand to paru once the pacman part succeeded.
    after_aur: Vec<String>,
}

#[derive(Default)]
struct Vw {
    root: Option<Id<Container>>,
    main: Option<Id<Tbl>>,
    detail: Option<Id<Tbl>>,
    news: Option<Id<Tbl>>,
    input: Option<Id<TextInput>>,
    orphans: Option<Id<Checkbox>>,
    info: Option<Id<Label>>,
    log: Option<Id<Tbl>>,
    btns: Vec<(WidgetId, Act)>,
}

pub struct Software {
    view: View,
    waker: Option<Waker>,
    sidebar: Id<List>,
    holder: Id<Container>,
    status: Id<Label>,
    muted: Rgba,
    warning: Rgba,
    vw: Vw,
    // data
    catalog: Option<Catalog>,
    catalog_error: String,
    platform: &'static str,
    installed: BTreeSet<String>,
    foreign: BTreeSet<String>,
    pending: Option<Pending>,
    news: Option<Result<Vec<news::Item>, String>>,
    checking: bool,
    open_group: Option<String>,
    checks: BTreeSet<String>,
    query: String,
    results: Vec<Package>,
    inst: [Option<Vec<Fields>>; 2],
    orphans: bool,
    filter: String,
    detail_for: String,
    txn: Option<Txn>,
    gen_counter: u64,
}

fn platform() -> &'static str {
    use rot_sys::hw::system::{machine_info, platform, system_string};
    let (_, known) = system_string();
    platform(known, &machine_info()).map_or("pc", |p| p.id())
}

fn load_pending() -> Option<Pending> {
    let t = std::fs::read_to_string("/var/lib/rot/updates.json").ok()?;
    model::parse_pending(&t).ok()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn act_button(
    ui: &mut Ui,
    vw: &mut Vw,
    parent: Id<Container>,
    label: &str,
    act: Act,
) -> Id<Button> {
    let b = ui.add(parent, Button::new(label), Layout::default());
    vw.btns.push((b.id(), act));
    b
}

fn row_box(ui: &mut Ui, parent: Id<Container>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}

impl Software {
    pub fn build(ui: &mut Ui, view: Option<&str>) -> Software {
        let colors = ui.theme().tokens.colors.clone();
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        ui.add(
            root,
            MenuBar::new(vec![
                (
                    "&File".into(),
                    Menu::new(vec![MenuItem::new("&Quit", "quit")]),
                ),
                (
                    "&View".into(),
                    Menu::new(vec![
                        MenuItem::new("&Refresh", "refresh"),
                        MenuItem::new("&Search or filter", "find"),
                    ]),
                ),
            ]),
            Layout::default(),
        );
        let body = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let side = ui.add(
            body,
            Container::new(),
            Layout::column().pad(Space::Sm).width(130.0),
        );
        let sidebar = ui.add(
            side,
            List::new(TITLES.iter().map(|t| ListRow::new(*t)).collect()).visible_rows(ALL.len()),
            Layout::default(),
        );
        ui.add(body, Separator::vertical(), Layout::default());
        let holder = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        ui.add(root, Separator::horizontal(), Layout::default());
        let status = ui.add(
            root,
            Label::new("Loading"),
            Layout::default().pad(Space::Sm),
        );
        for (cmd, chord) in [
            ("quit", "Ctrl+Q"),
            ("find", "Ctrl+F"),
            ("refresh", "F5"),
            ("view.0", "Ctrl+1"),
            ("view.1", "Ctrl+2"),
            ("view.2", "Ctrl+3"),
            ("view.3", "Ctrl+4"),
        ] {
            if let Err(e) = ui.bind_shortcut(cmd, chord, Scope::Global) {
                eprintln!("rot-software: {e}");
            }
        }
        let (catalog, catalog_error) = match Catalog::system() {
            Ok(c) => (Some(c), String::new()),
            Err(e) => (None, format!("The package catalog is unreadable: {e:#}")),
        };
        let v = view
            .and_then(|v| VIEWS.iter().position(|x| *x == v))
            .map_or(View::Groups, |i| ALL[i]);
        let mut s = Software {
            view: v,
            waker: None,
            sidebar,
            holder,
            status,
            muted: colors.muted,
            warning: colors.warning,
            vw: Vw::default(),
            catalog,
            catalog_error,
            platform: platform(),
            installed: BTreeSet::new(),
            foreign: BTreeSet::new(),
            pending: load_pending(),
            news: None,
            checking: false,
            open_group: None,
            checks: BTreeSet::new(),
            query: String::new(),
            results: Vec::new(),
            inst: [None, None],
            orphans: false,
            filter: String::new(),
            detail_for: String::new(),
            txn: None,
            gen_counter: 0,
        };
        s.show(ui, v);
        s
    }

    // ── helpers ─────────────────────────────────────────────────────────

    fn say(&mut self, ui: &mut Ui, t: impl Into<String>) {
        let t = t.into().split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(l) = ui.get_mut(self.status) {
            l.set_text(t);
        }
    }

    fn updates_pending(&self) -> bool {
        model::updates_pending(self.pending.as_ref())
    }

    fn model(&self, rows: Vec<Row>) -> Rows {
        Rows {
            rows,
            muted: self.muted,
            warning: self.warning,
        }
    }

    fn table(
        &self,
        ui: &mut Ui,
        parent: Id<Container>,
        c: &[(&str, f32)],
        rows: Vec<Row>,
        multi: bool,
        grow: bool,
    ) -> Id<Tbl> {
        let t = Table::new(cols(c), self.model(rows)).multi(multi);
        let l = if grow {
            Layout::default().grow(1.0)
        } else {
            Layout::default()
        };
        ui.add(parent, t, l)
    }

    fn set_rows(ui: &mut Ui, id: Option<Id<Tbl>>, rows: Vec<Row>) {
        if let Some(id) = id
            && let Some(t) = ui.get_mut(id)
        {
            t.update(|m| m.rows = rows);
        }
    }

    fn selected(&self, ui: &Ui, id: Option<Id<Tbl>>) -> Vec<String> {
        let Some(t) = id.and_then(|i| ui.get(i)) else {
            return Vec::new();
        };
        let keys = t.selected_keys();
        t.model()
            .rows
            .iter()
            .filter(|r| keys.contains(&key_of(&r.key)))
            .map(|r| r.key.clone())
            .collect()
    }

    // ── views ───────────────────────────────────────────────────────────

    fn show(&mut self, ui: &mut Ui, v: View) {
        self.view = v;
        if let Some(l) = ui.get_mut(self.sidebar) {
            l.select(Some(v.index()));
        }
        self.rebuild(ui);
        let Some(w) = self.waker.clone() else { return };
        match v {
            View::Installed if self.inst[self.orphans as usize].is_none() => {
                work::installed(&w, self.orphans);
            }
            View::Updates if self.news.is_none() => work::fetch_news(&w),
            _ => {}
        }
    }

    fn rebuild(&mut self, ui: &mut Ui) {
        if let Some(r) = self.vw.root.take() {
            ui.remove(r);
        }
        self.vw = Vw::default();
        let root = ui.add(
            self.holder,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm)
                .grow(1.0),
        );
        self.vw.root = Some(root);
        if self.txn.is_some() {
            self.build_txn(ui, root);
            return;
        }
        match self.view {
            View::Groups if self.open_group.is_some() => self.build_group(ui, root),
            View::Groups => self.build_groups(ui, root),
            View::Search => self.build_search(ui, root),
            View::Installed => self.build_installed(ui, root),
            View::Updates => self.build_updates(ui, root),
        }
    }

    fn detail_pane(&mut self, ui: &mut Ui, root: Id<Container>) {
        let t = Table::new(
            cols(&[("Details", 130.0), ("", 800.0)]),
            self.model(Vec::new()),
        )
        .visible_rows(7);
        let id = ui.add(root, t, Layout::default());
        self.vw.detail = Some(id);
        self.detail_for.clear();
    }

    fn request_details(&mut self, ui: &mut Ui, name: &str) {
        if self.vw.detail.is_none() || name == self.detail_for {
            return;
        }
        self.detail_for = name.to_string();
        if self.foreign.contains(name) && self.catalog_aur(name) {
            let rows = vec![
                row("n", vec!["Name".into(), name.into()]),
                row("a", vec!["Source".into(), AUR_MARK.into()]),
            ];
            Self::set_rows(ui, self.vw.detail, rows);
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

    // Groups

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

    fn build_groups(&mut self, ui: &mut Ui, root: Id<Container>) {
        if !self.catalog_error.is_empty() {
            let msg = self.catalog_error.clone();
            ui.add(root, Label::new(msg).wrap(), Layout::default());
        }
        ui.add(
            root,
            Label::new("Enter opens a group.").muted(),
            Layout::default(),
        );
        let rows = self.group_rows();
        let t = self.table(
            ui,
            root,
            &[
                ("Group", 190.0),
                ("Category", 130.0),
                ("State", 120.0),
                ("Installed", 70.0),
                ("Description", 600.0),
            ],
            rows,
            false,
            true,
        );
        self.vw.main = Some(t);
        ui.set_focus(Some(t.id()));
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
                    r.tone = Tone::Warn;
                } else if inst {
                    r.tone = Tone::Muted;
                }
                r
            })
            .collect()
    }

    fn build_group(&mut self, ui: &mut Ui, root: Id<Container>) {
        let Some(g) = self
            .open_group
            .as_deref()
            .and_then(|id| self.catalog.as_ref()?.group(id))
        else {
            self.open_group = None;
            return self.build_groups(ui, root);
        };
        let (title, desc, required) = (g.name.clone(), g.description.clone(), g.required);
        let bar = row_box(ui, root);
        let mut vw = std::mem::take(&mut self.vw);
        act_button(ui, &mut vw, bar, "Back", Act::Back);
        act_button(ui, &mut vw, bar, "Select missing", Act::SelAll);
        act_button(ui, &mut vw, bar, "Select none", Act::SelNone);
        act_button(ui, &mut vw, bar, "Install selected", Act::GroupInstall);
        if !required {
            act_button(ui, &mut vw, bar, "Remove group", Act::GroupRemove);
        }
        self.vw = vw;
        ui.add(
            root,
            Label::new(format!("{title}: {desc}")).wrap(),
            Layout::default(),
        );
        let rows = self.group_pkg_rows();
        let t = self.table(
            ui,
            root,
            &[
                ("", 36.0),
                ("Package", 220.0),
                ("Source", 80.0),
                ("State", 110.0),
                ("Note", 500.0),
            ],
            rows,
            false,
            true,
        );
        self.vw.main = Some(t);
        self.detail_pane(ui, root);
        ui.set_focus(Some(t.id()));
        self.say(ui, "Enter checks or unchecks a package.");
    }

    // Search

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
                        p.description.clone(),
                    ],
                )
            })
            .collect()
    }

    fn build_search(&mut self, ui: &mut Ui, root: Id<Container>) {
        let bar = row_box(ui, root);
        let input = ui.add(
            bar,
            TextInput::new()
                .placeholder("Search the repositories (pacman -Ss)")
                .with_text(self.query.clone()),
            Layout::default().grow(1.0),
        );
        let mut vw = std::mem::take(&mut self.vw);
        act_button(ui, &mut vw, bar, "Search", Act::Search);
        act_button(ui, &mut vw, bar, "Install", Act::InstallSel);
        act_button(ui, &mut vw, bar, "Remove", Act::RemoveSel);
        self.vw = vw;
        self.vw.input = Some(input);
        let rows = self.search_rows();
        let t = self.table(
            ui,
            root,
            &[
                ("Name", 200.0),
                ("Repository", 90.0),
                ("Version", 130.0),
                ("Installed", 70.0),
                ("Description", 500.0),
            ],
            rows,
            true,
            true,
        );
        self.vw.main = Some(t);
        self.detail_pane(ui, root);
        ui.set_focus(Some(input.id()));
        self.say(
            ui,
            "AUR packages are not searched here; open a group or use paru.",
        );
    }

    // Installed

    fn installed_rows(&self) -> Vec<Row> {
        let f = self.filter.trim().to_lowercase();
        let Some(blocks) = &self.inst[self.orphans as usize] else {
            return Vec::new();
        };
        blocks
            .iter()
            .filter(|b| {
                f.is_empty()
                    || field(b, "Name").to_lowercase().contains(&f)
                    || field(b, "Description").to_lowercase().contains(&f)
            })
            .map(|b| {
                row(
                    field(b, "Name"),
                    vec![
                        field(b, "Name").into(),
                        field(b, "Version").into(),
                        field(b, "Installed Size").into(),
                        field(b, "Description").into(),
                    ],
                )
            })
            .collect()
    }

    fn build_installed(&mut self, ui: &mut Ui, root: Id<Container>) {
        let bar = row_box(ui, root);
        let input = ui.add(
            bar,
            TextInput::new()
                .placeholder("Filter explicitly installed packages")
                .with_text(self.filter.clone()),
            Layout::default().grow(1.0),
        );
        let orph = ui.add(
            bar,
            Checkbox::new("Orphans", self.orphans),
            Layout::default(),
        );
        let mut vw = std::mem::take(&mut self.vw);
        act_button(ui, &mut vw, bar, "Remove selected", Act::RemoveSel);
        if self.orphans {
            act_button(ui, &mut vw, bar, "Remove orphans", Act::RemoveOrphans);
        }
        self.vw = vw;
        self.vw.input = Some(input);
        self.vw.orphans = Some(orph);
        let rows = self.installed_rows();
        let t = self.table(
            ui,
            root,
            &[
                ("Name", 200.0),
                ("Version", 130.0),
                ("Size", 90.0),
                ("Description", 500.0),
            ],
            rows,
            true,
            true,
        );
        self.vw.main = Some(t);
        self.detail_pane(ui, root);
        ui.set_focus(Some(t.id()));
        let msg = if self.inst[self.orphans as usize].is_none() {
            "Reading installed packages"
        } else if self.orphans {
            "Orphans: installed as dependencies and no longer required."
        } else {
            "Packages you installed explicitly; dependencies are not listed."
        };
        self.say(ui, msg);
    }

    // Updates

    fn update_rows(&self) -> Vec<Row> {
        self.pending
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
            .unwrap_or_default()
    }

    fn update_info(&self) -> String {
        match &self.pending {
            None => "No update check is recorded yet. Check now, or enable the timer in Settings."
                .into(),
            Some(p) => {
                let when = if p.checked == 0 {
                    "unknown".to_string()
                } else {
                    model::date(p.checked as i64)
                };
                if p.updates.is_empty() {
                    format!("The system is up to date (checked {when}).")
                } else {
                    format!("{} updates are pending (checked {when}).", p.updates.len())
                }
            }
        }
    }

    fn news_rows(&self) -> Vec<Row> {
        match &self.news {
            Some(Ok(items)) => items
                .iter()
                .map(|i| {
                    let mut r = row(
                        i.link.clone(),
                        vec![i.title.clone(), model::date(i.published), i.link.clone()],
                    );
                    r.tone = Tone::Warn;
                    r
                })
                .collect(),
            _ => Vec::new(),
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

    fn build_updates(&mut self, ui: &mut Ui, root: Id<Container>) {
        let line = self.news_line();
        ui.add(root, Label::new(line).wrap(), Layout::default());
        let rows = self.news_rows();
        if !rows.is_empty() {
            let t = Table::new(
                cols(&[("Arch news", 560.0), ("Published", 100.0), ("Link", 400.0)]),
                self.model(rows),
            )
            .visible_rows(4);
            self.vw.news = Some(ui.add(root, t, Layout::default()));
        }
        let bar = row_box(ui, root);
        let info = ui.add(
            bar,
            Label::new(self.update_info()),
            Layout::default().grow(1.0),
        );
        self.vw.info = Some(info);
        let mut vw = std::mem::take(&mut self.vw);
        let b = act_button(ui, &mut vw, bar, "Check now", Act::Check);
        if self.checking
            && let Some(b) = ui.get_mut(b)
        {
            b.set_disabled(true);
        }
        act_button(ui, &mut vw, bar, "Update system", Act::UpdateAll);
        self.vw = vw;
        let rows = self.update_rows();
        let t = self.table(
            ui,
            root,
            &[
                ("Package", 260.0),
                ("Installed", 180.0),
                ("Available", 180.0),
            ],
            rows,
            false,
            true,
        );
        self.vw.main = Some(t);
        ui.set_focus(Some(t.id()));
        self.say(
            ui,
            "Update system runs a full pacman -Syu; partial upgrades are never done.",
        );
    }

    // ── transactions ────────────────────────────────────────────────────

    fn begin(
        &mut self,
        ui: &mut Ui,
        t: Transaction,
        alt: Option<Vec<String>>,
        after_aur: Vec<String>,
    ) {
        if let Err(e) = t.validate() {
            self.say(ui, format!("Refused: {e:#}"));
            return;
        }
        let Some(w) = self.waker.clone() else { return };
        self.gen_counter += 1;
        self.txn = Some(Txn {
            t: t.clone(),
            stage: Stage::Previewing,
            gen_id: self.gen_counter,
            changes: Vec::new(),
            alt,
            note: "Computing the preview".into(),
            log: Vec::new(),
            after_aur,
        });
        work::preview(&w, self.gen_counter, t, self.installed.clone());
        self.rebuild(ui);
    }

    /// Install `names` (pacman and AUR): with updates pending the default
    /// is "update and install".
    fn install(&mut self, ui: &mut Ui, names: Vec<String>, aur: Vec<String>) {
        if names.is_empty() {
            if aur.is_empty() {
                self.say(ui, "Nothing selected.");
            } else {
                self.run_paru(ui, aur);
            }
            return;
        }
        let pending = self.updates_pending();
        let t = model::install_transaction(names.clone(), pending);
        self.begin(ui, t, pending.then_some(names), aur);
    }

    fn run_paru(&mut self, ui: &mut Ui, names: Vec<String>) {
        match model::paru_argv(&names) {
            Ok(argv) => {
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
            Err(e) => self.say(ui, format!("Refused: {e:#}")),
        }
    }

    fn remove(&mut self, ui: &mut Ui, names: Vec<String>) {
        if names.is_empty() {
            self.say(ui, "Nothing selected.");
            return;
        }
        self.begin(ui, Transaction::Remove(names), None, Vec::new());
    }

    fn preview_done(&mut self, ui: &mut Ui, id: u64, r: Result<Vec<Change>, String>) {
        let Some(x) = self.txn.as_mut().filter(|x| x.gen_id == id) else {
            return;
        };
        match r {
            Ok(rows) => {
                x.note = if rows.is_empty() {
                    "Nothing to do.".into()
                } else {
                    let mut n = model::summary(&rows);
                    if matches!(x.t, Transaction::Upgrade { .. }) {
                        n.push_str(
                            ". Package databases are refreshed when the transaction runs; \
pacman checks again and asks nothing more.",
                        );
                    }
                    n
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
        self.rebuild(ui);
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
            return self.rebuild(ui);
        }
        if rot_sys::tools::find("pkexec").is_none() {
            let cmd = model::manual_command(&t).unwrap_or_default();
            x.log = vec![
                "pkexec (polkit) is not installed. Run this in a terminal:".into(),
                cmd,
            ];
            x.note = "pkexec is missing; nothing was changed.".into();
            x.stage = Stage::Done(false);
            return self.rebuild(ui);
        }
        let Some(w) = self.waker.clone() else { return };
        x.stage = Stage::Running;
        x.note = "Running pacman. Do not turn the computer off.".into();
        work::run_transaction(&w, t);
        self.rebuild(ui);
    }

    fn txn_done(&mut self, ui: &mut Ui, r: Result<(), String>) {
        let Some(x) = self.txn.as_mut() else { return };
        let ok = r.is_ok();
        match r {
            Ok(()) => {
                x.note = "Done.".into();
                if matches!(x.t, Transaction::Upgrade { .. }) {
                    self.pending = Some(Pending {
                        checked: now(),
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
        let aur = if ok {
            std::mem::take(&mut x.after_aur)
        } else {
            Vec::new()
        };
        self.inst = [None, None];
        if let Some(w) = &self.waker {
            work::inventory(w);
        }
        if let Some(v) = self.vw.log {
            Self::scroll_end(ui, v);
        }
        self.rebuild(ui);
        if !aur.is_empty() {
            self.run_paru(ui, aur);
        }
    }

    fn scroll_end(ui: &mut Ui, id: Id<Tbl>) {
        if let Some(t) = ui.get_mut(id) {
            let n = t.model().rows.len();
            if n > 0 {
                t.scroll_to_row(n - 1);
            }
        }
    }

    fn log_line(&mut self, ui: &mut Ui, l: String) {
        let Some(x) = self.txn.as_mut() else { return };
        x.log.push(l.clone());
        let n = x.log.len();
        if let Some(id) = self.vw.log
            && let Some(t) = ui.get_mut(id)
        {
            t.update(|m| m.rows.push(row(format!("{n}"), vec![l])));
            t.scroll_to_row(n - 1);
        }
    }

    fn build_txn(&mut self, ui: &mut Ui, root: Id<Container>) {
        let Some(x) = &self.txn else { return };
        let (stage, note, alt, t) = (x.stage, x.note.clone(), x.alt.clone(), x.t.clone());
        let title = match &t {
            Transaction::Upgrade { install } if install.is_empty() => "Update system".to_string(),
            Transaction::Upgrade { install } => {
                format!("Update system and install {}", install.join(" "))
            }
            Transaction::Install(p) => format!("Install {}", p.join(" ")),
            Transaction::Remove(p) => format!("Remove {}", p.join(" ")),
            Transaction::CleanCache { .. } => "Clean cache".into(),
        };
        ui.add(root, Label::new(title).wrap(), Layout::default());
        ui.add(root, Label::new(note).wrap(), Layout::default());
        let showing_log = matches!(stage, Stage::Running | Stage::Done(_))
            && self
                .txn
                .as_ref()
                .is_some_and(|x| !x.log.is_empty() || stage == Stage::Running);
        if showing_log {
            let rows: Vec<Row> = self
                .txn
                .as_ref()
                .map(|x| {
                    x.log
                        .iter()
                        .enumerate()
                        .map(|(i, l)| row(format!("{}", i + 1), vec![l.clone()]))
                        .collect()
                })
                .unwrap_or_default();
            let n = rows.len();
            let id = self.table(ui, root, &[("pacman output", 1200.0)], rows, false, true);
            self.vw.log = Some(id);
            if n > 0 {
                Self::scroll_end(ui, id);
            }
        } else if matches!(stage, Stage::Review)
            || self.txn.as_ref().is_some_and(|x| !x.changes.is_empty())
        {
            let rows: Vec<Row> = self
                .txn
                .as_ref()
                .map(|x| {
                    x.changes
                        .iter()
                        .map(|c| {
                            let mut r = row(
                                format!("{}:{}", c.kind.label(), c.name),
                                vec![
                                    c.kind.label().into(),
                                    c.name.clone(),
                                    c.version.clone(),
                                    c.repo.clone(),
                                    model::size_text(c.size),
                                ],
                            );
                            if c.kind == Kind::Remove {
                                r.tone = Tone::Warn;
                            }
                            r
                        })
                        .collect()
                })
                .unwrap_or_default();
            let id = self.table(
                ui,
                root,
                &[
                    ("Action", 90.0),
                    ("Package", 240.0),
                    ("Version", 160.0),
                    ("Repository", 100.0),
                    ("Size", 100.0),
                ],
                rows,
                false,
                true,
            );
            self.vw.main = Some(id);
        } else {
            ui.add(root, Container::new(), Layout::default().grow(1.0));
        }
        let bar = row_box(ui, root);
        let mut vw = std::mem::take(&mut self.vw);
        match stage {
            Stage::Previewing => {
                act_button(ui, &mut vw, bar, "Cancel", Act::Cancel);
            }
            Stage::Review => {
                let has = self.txn.as_ref().is_some_and(|x| !x.changes.is_empty());
                if has {
                    let label = match &t {
                        Transaction::Upgrade { install } if install.is_empty() => {
                            "Update system".to_string()
                        }
                        Transaction::Upgrade { .. } => "Update system and install".to_string(),
                        Transaction::Install(_) => "Install".to_string(),
                        Transaction::Remove(_) => "Remove".to_string(),
                        Transaction::CleanCache { .. } => "Clean".to_string(),
                    };
                    let b = act_button(ui, &mut vw, bar, &label, Act::Confirm);
                    ui.set_focus(Some(b.id()));
                }
                if alt.is_some() {
                    act_button(
                        ui,
                        &mut vw,
                        bar,
                        "Install without updating",
                        Act::InstallOnly,
                    );
                }
                act_button(ui, &mut vw, bar, "Cancel", Act::Cancel);
            }
            Stage::Running => {}
            Stage::Done(_) => {
                let b = act_button(ui, &mut vw, bar, "Close", Act::Close);
                ui.set_focus(Some(b.id()));
            }
        }
        self.vw = vw;
        if let Stage::Review = stage
            && alt.is_some()
        {
            self.say(
                ui,
                "Updates are pending. Installing without updating risks a partial upgrade, which Arch does not support.",
            );
        } else if let Stage::Review = stage {
            self.say(
                ui,
                "Review the changes above. Nothing happens until you confirm.",
            );
        }
    }

    // ── messages ────────────────────────────────────────────────────────

    fn msg(&mut self, ui: &mut Ui, m: Msg) {
        match m {
            Msg::Inventory(r) => match r {
                Ok((i, f)) => {
                    self.installed = i;
                    self.foreign = f;
                    if self.txn.is_none() {
                        match self.view {
                            View::Groups => {
                                if self.open_group.is_some() {
                                    Self::set_rows(ui, self.vw.main, self.group_pkg_rows());
                                } else {
                                    Self::set_rows(ui, self.vw.main, self.group_rows());
                                }
                            }
                            View::Installed if self.inst[self.orphans as usize].is_none() => {
                                if let Some(w) = self.waker.clone() {
                                    work::installed(&w, self.orphans);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => self.say(ui, format!("Cannot read installed packages: {e}")),
            },
            Msg::Search(q, r) => {
                if q != self.query {
                    return;
                }
                match r {
                    Ok(v) => {
                        let n = v.len();
                        self.results = v;
                        Self::set_rows(ui, self.vw.main, self.search_rows());
                        self.say(ui, format!("{n} package(s) match \"{q}\"."));
                    }
                    Err(e) => self.say(ui, format!("Search failed: {e}")),
                }
            }
            Msg::Installed(orphans, r) => match r {
                Ok(v) => {
                    self.inst[orphans as usize] = Some(v);
                    if self.view == View::Installed && self.txn.is_none() && orphans == self.orphans
                    {
                        Self::set_rows(ui, self.vw.main, self.installed_rows());
                        let n = self
                            .vw
                            .main
                            .and_then(|m| ui.get(m))
                            .map_or(0, |t| t.model().len());
                        self.say(ui, format!("{n} package(s)."));
                    }
                }
                Err(e) => self.say(ui, format!("Cannot list packages: {e}")),
            },
            Msg::Updates(r) => {
                self.checking = false;
                match r {
                    Ok(u) => {
                        let n = u.len();
                        self.pending = Some(Pending {
                            checked: now(),
                            updates: u,
                        });
                        self.say(ui, format!("Checked: {n} update(s) pending."));
                    }
                    Err(e) => self.say(ui, format!("Update check failed: {e}")),
                }
                if self.view == View::Updates && self.txn.is_none() {
                    self.rebuild(ui);
                }
            }
            Msg::News(r) => {
                self.news = Some(r);
                if self.view == View::Updates && self.txn.is_none() {
                    self.rebuild(ui);
                }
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
                Self::set_rows(ui, self.vw.detail, rows);
            }
            Msg::Preview(id, r) => self.preview_done(ui, id, r),
            Msg::Line(l) => self.log_line(ui, l),
            Msg::TxnDone(r) => self.txn_done(ui, r),
            Msg::Terminal(what, r) => {
                match r {
                    Ok(()) => self.say(ui, format!("{what} finished.")),
                    Err(e) => self.say(ui, format!("{what}: {e}")),
                }
                self.inst = [None, None];
                if let Some(w) = &self.waker {
                    work::inventory(w);
                }
            }
        }
    }

    // ── events ──────────────────────────────────────────────────────────

    fn act(&mut self, ui: &mut Ui, a: Act) {
        match a {
            Act::Back => {
                self.open_group = None;
                self.rebuild(ui);
            }
            Act::SelAll | Act::SelNone => {
                self.checks = if a == Act::SelAll {
                    self.group_missing()
                } else {
                    BTreeSet::new()
                };
                Self::set_rows(ui, self.vw.main, self.group_pkg_rows());
            }
            Act::GroupInstall => {
                let (repo, aur): (Vec<_>, Vec<_>) = self.group_checked();
                self.install(ui, repo, aur);
            }
            Act::GroupRemove => {
                let names: Vec<String> = self
                    .open_group
                    .as_deref()
                    .and_then(|id| self.catalog.as_ref()?.group(id))
                    .map(|g| {
                        group_packages(g, self.platform)
                            .into_iter()
                            .filter(|p| p.source != Source::Aur && self.installed.contains(&p.name))
                            .map(|p| p.name)
                            .collect()
                    })
                    .unwrap_or_default();
                self.remove(ui, names);
            }
            Act::Search => self.run_search(ui),
            Act::InstallSel => {
                let names = self.selected(ui, self.vw.main);
                let names = names
                    .into_iter()
                    .filter(|n| !self.installed.contains(n))
                    .collect();
                self.install(ui, names, Vec::new());
            }
            Act::RemoveSel => {
                let names = self.selected(ui, self.vw.main);
                let names = names
                    .into_iter()
                    .filter(|n| self.installed.contains(n))
                    .collect();
                self.remove(ui, names);
            }
            Act::RemoveOrphans => {
                let names = self.inst[1]
                    .as_deref()
                    .map(model::names_of)
                    .unwrap_or_default();
                self.remove(ui, names);
            }
            Act::Check => {
                if let Some(w) = &self.waker {
                    self.checking = true;
                    work::check_updates(w);
                    work::fetch_news(w);
                    self.news = None;
                    self.rebuild(ui);
                    self.say(ui, "Checking for updates with checkupdates");
                }
            }
            Act::UpdateAll => self.begin(
                ui,
                Transaction::Upgrade {
                    install: Vec::new(),
                },
                None,
                Vec::new(),
            ),
            Act::Confirm => self.confirm(ui),
            Act::InstallOnly => {
                let alt = self.txn.as_ref().and_then(|x| x.alt.clone());
                let aur = self
                    .txn
                    .as_mut()
                    .map(|x| std::mem::take(&mut x.after_aur))
                    .unwrap_or_default();
                self.txn = None;
                if let Some(n) = alt {
                    self.begin(ui, Transaction::Install(n), None, aur);
                }
            }
            Act::Cancel | Act::Close => {
                self.txn = None;
                self.rebuild(ui);
                self.say(ui, "");
            }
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

    /// Checked packages of the open group, split into repository and AUR.
    fn group_checked<C: FromIterator<String>>(&self) -> (C, C) {
        let Some(g) = self
            .open_group
            .as_deref()
            .and_then(|id| self.catalog.as_ref()?.group(id))
        else {
            return (C::from_iter([]), C::from_iter([]));
        };
        let pk: Vec<_> = group_packages(g, self.platform)
            .into_iter()
            .filter(|p| self.checks.contains(&p.name) && !self.installed.contains(&p.name))
            .collect();
        (
            pk.iter()
                .filter(|p| p.source != Source::Aur)
                .map(|p| p.name.clone())
                .collect(),
            pk.iter()
                .filter(|p| p.source == Source::Aur)
                .map(|p| p.name.clone())
                .collect(),
        )
    }

    fn run_search(&mut self, ui: &mut Ui) {
        let q = self
            .vw
            .input
            .and_then(|i| ui.get(i))
            .map(|t| t.text().trim().to_string())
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

    fn activated(&mut self, ui: &mut Ui, w: WidgetId, r: usize) {
        if self.vw.news.is_some_and(|n| n.id() == w) {
            if let Some(l) = self
                .vw
                .news
                .and_then(|n| ui.get(n))
                .and_then(|t| t.model().rows.get(r).map(|x| x.key.clone()))
            {
                work::open_url(l);
            }
            return;
        }
        if !self.vw.main.is_some_and(|m| m.id() == w) {
            return;
        }
        let Some(key) = self
            .vw
            .main
            .and_then(|m| ui.get(m))
            .and_then(|t| t.model().rows.get(r).map(|x| x.key.clone()))
        else {
            return;
        };
        match self.view {
            View::Groups if self.open_group.is_none() => {
                self.open_group = Some(key);
                self.checks = self.group_missing();
                self.rebuild(ui);
            }
            View::Groups => {
                if !self.checks.remove(&key) {
                    self.checks.insert(key.clone());
                }
                Self::set_rows(ui, self.vw.main, self.group_pkg_rows());
                self.request_details(ui, &key);
            }
            View::Updates => {}
            _ => {
                self.detail_for.clear();
                self.request_details(ui, &key);
            }
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" => self.quit(ui),
            "refresh" => {
                if self.txn.is_some() {
                    return;
                }
                self.inst = [None, None];
                self.news = None;
                if let Some(w) = self.waker.clone() {
                    work::inventory(&w);
                }
                self.pending = load_pending().or(self.pending.take());
                self.show(ui, self.view);
            }
            "find" => {
                if let Some(i) = self.vw.input {
                    ui.set_focus(Some(i.id()));
                }
            }
            _ => {
                if let Some(n) = c
                    .strip_prefix("view.")
                    .and_then(|n| n.parse::<usize>().ok())
                    && let Some(v) = ALL.get(n)
                {
                    self.goto(ui, *v);
                }
            }
        }
    }

    fn goto(&mut self, ui: &mut Ui, v: View) {
        if self.txn.as_ref().is_some_and(|x| x.stage == Stage::Running) {
            self.say(ui, "A transaction is running; wait for it to finish.");
            if let Some(l) = ui.get_mut(self.sidebar) {
                l.select(Some(self.view.index()));
            }
            return;
        }
        self.txn = None;
        if v != self.view {
            self.open_group = None;
        }
        self.show(ui, v);
    }

    fn quit(&mut self, ui: &mut Ui) {
        if self.txn.as_ref().is_some_and(|x| x.stage == Stage::Running) {
            self.say(
                ui,
                "A transaction is running; quit after it finishes so pacman is not interrupted.",
            );
        } else {
            ui.quit();
        }
    }
}

impl App for Software {
    fn start(&mut self, _ui: &mut Ui, waker: Waker) {
        work::inventory(&waker);
        if self.view == View::Installed {
            work::installed(&waker, false);
        }
        if self.view == View::Updates {
            work::fetch_news(&waker);
        }
        self.waker = Some(waker);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        if let Ok(m) = msg.downcast::<Msg>() {
            self.msg(ui, *m);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::Clicked(w) => {
                if let Some((_, a)) = self.vw.btns.iter().find(|(b, _)| *b == w).copied() {
                    self.act(ui, a);
                }
            }
            Event::SelectionChanged(w, i) => {
                if w == self.sidebar.id() {
                    if let Some(v) = ALL.get(i)
                        && (*v != self.view || self.txn.is_some())
                    {
                        self.goto(ui, *v);
                    }
                } else if self.vw.main.is_some_and(|m| m.id() == w) {
                    let key = self.vw.main.and_then(|m| ui.get(m)).and_then(|t| {
                        t.cursor_key().and_then(|k| {
                            t.model()
                                .rows
                                .iter()
                                .find(|r| key_of(&r.key) == k)
                                .map(|r| r.key.clone())
                        })
                    });
                    let in_list = self.view != View::Updates
                        && !(self.view == View::Groups && self.open_group.is_none());
                    if let Some(k) = key
                        && in_list
                    {
                        self.request_details(ui, &k);
                    }
                }
            }
            Event::Activated(w, r) => self.activated(ui, w, r),
            Event::Submitted(w) => {
                if self.vw.input.is_some_and(|i| i.id() == w) && self.view == View::Search {
                    self.run_search(ui);
                }
            }
            Event::Changed(w) => {
                if self.vw.input.is_some_and(|i| i.id() == w) && self.view == View::Installed {
                    self.filter = self
                        .vw
                        .input
                        .and_then(|i| ui.get(i))
                        .map(|t| t.text().to_string())
                        .unwrap_or_default();
                    Self::set_rows(ui, self.vw.main, self.installed_rows());
                }
            }
            Event::Toggled(w, on) if self.vw.orphans.is_some_and(|c| c.id() == w) => {
                self.orphans = on;
                self.filter.clear();
                self.show(ui, View::Installed);
            }
            _ => {}
        }
    }
}
