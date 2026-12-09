//! The window: menu bar, tab sidebar, the tab shown and the status bar.
//! A tab's widgets exist only while it is shown; its data (sort, filter,
//! last samples, the log) lives here so switching back is instant.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rot_ui::{
    Align, App, Button, ButtonRole, Checkbox, Column, ComboBox, Container, Cx, DialogBody,
    DialogButton, DialogId, DialogSpec, Event, Id, Input, Key, Label, Layout, List, ListRow,
    MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, Message, MessageDialog, PaintCx, Request, Rgba,
    Scope, Separator, SortDir, Space, Table, TableModel, TextInput, Tree, Ui, Waker, Widget,
};

use crate::config::{Config, TABS};
use crate::fmt;
use crate::journal::{self, Entry, Feed, Filter, PRIORITY_NAMES, Store};
use crate::meter::Meter;
use crate::proc::{self, COLUMNS, Proc, Sig};
use crate::procview::{self, Data, ProcCells};
use crate::res::{self, RRow, Resources, Summary};
use crate::telemetry::{Mode, Telemetry, Tick};
use crate::units::{self, Action, Level, TYPES, Unit};

/// Invisible; puts its text on the clipboard when activated. rot-ui hands
/// clipboard requests to widgets only (same device as Rot Settings).
#[derive(Default)]
struct ClipSink {
    text: String,
}

impl Widget for ClipSink {
    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Key(k) = ev
            && k.key == Key::Space
        {
            cx.request(Request::SetClipboard(self.text.clone().into()));
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Processes,
    Resources,
    Services,
    Logs,
}

const ALL_TABS: [Tab; 4] = [Tab::Processes, Tab::Resources, Tab::Services, Tab::Logs];

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Processes => "Processes",
            Tab::Resources => "Resources",
            Tab::Services => "Services",
            Tab::Logs => "Logs",
        }
    }
    fn index(self) -> usize {
        ALL_TABS.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// A question waiting for its dialog's answer.
enum Pending {
    Kill {
        own: Vec<(u32, u64)>,
        sudo: Option<String>,
    },
    Copy(String),
    Unit {
        user: bool,
        name: String,
        action: Action,
    },
    Info,
}

/// Whether the D-Bus worker must run: on a shown Services tab, or while a
/// unit action is still waiting for its answer (dropping the worker would
/// cancel a polkit prompt in flight). Actions older than two minutes are
/// given up on, so a lost answer cannot keep the worker alive for ever.
fn keep_bus(shown: bool, pending: &mut Vec<Instant>, now: Instant) -> bool {
    pending.retain(|t| now.saturating_duration_since(*t) < Duration::from_secs(120));
    shown || !pending.is_empty()
}

#[derive(Debug, PartialEq, Eq)]
enum LogButton {
    Pause,
    Clear,
}

/// Which of the Logs bar's buttons was clicked; anything else is neither
/// (a click must never clear the log by elimination).
fn log_button<T: PartialEq>(w: T, pause: T, clear: T) -> Option<LogButton> {
    if w == pause {
        Some(LogButton::Pause)
    } else if w == clear {
        Some(LogButton::Clear)
    } else {
        None
    }
}

// ── the tabs' models ────────────────────────────────────────────────────

fn key_of(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

struct UnitModel {
    rows: Vec<Unit>,
    muted: Rgba,
    warning: Rgba,
    urgent: Rgba,
}

impl TableModel for UnitModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        key_of(&self.rows[row].name)
    }
    fn cell(&self, row: usize, column: usize) -> rot_ui::Cell {
        let u = &self.rows[row];
        let c = rot_ui::Cell::text(match column {
            0 => &u.name,
            1 => &u.description,
            2 => &u.load,
            3 => &u.active,
            4 => &u.sub,
            _ => &u.enabled,
        });
        match units::level(&u.load, &u.active, &u.sub) {
            Level::Failed => c.fg(self.urgent),
            Level::Changing => c.fg(self.warning),
            Level::Missing | Level::Idle => c.fg(self.muted),
            Level::Running => c,
        }
    }
}

struct LogModel {
    store: Rc<RefCell<Store>>,
    muted: Rgba,
    warning: Rgba,
    urgent: Rgba,
}

fn log_line(e: &Entry) -> String {
    let secs = (e.ts_us / 1_000_000) as i64;
    let prio = PRIORITY_NAMES[e.prio.min(7) as usize];
    format!(
        "{} {prio} {}: {}",
        fmt::stamp(secs, fmt::local_offset(secs)),
        e.unit,
        e.message
    )
}

impl TableModel for LogModel {
    fn len(&self) -> usize {
        self.store.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        self.store.borrow().key(row)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.store.borrow().row_of(key)
    }
    fn cell(&self, row: usize, column: usize) -> rot_ui::Cell {
        let s = self.store.borrow();
        let Some(e) = s.row(row) else {
            return rot_ui::Cell::text("");
        };
        let secs = (e.ts_us / 1_000_000) as i64;
        let c = match column {
            0 => rot_ui::Cell::text(fmt::stamp(secs, fmt::local_offset(secs))),
            1 => rot_ui::Cell::text(PRIORITY_NAMES[e.prio.min(7) as usize]),
            2 => rot_ui::Cell::text(&e.unit),
            _ => rot_ui::Cell::text(e.message.lines().next().unwrap_or("")),
        };
        match e.prio {
            0..=3 => c.fg(self.urgent),
            4 => c.fg(self.warning),
            7 => c.fg(self.muted),
            _ => c,
        }
    }
}

type ProcTable = Tree<ProcCells>;
type UnitTable = Table<UnitModel>;
type LogTable = Table<LogModel>;

// ── per-tab state ───────────────────────────────────────────────────────

struct ProcState {
    sort: (usize, SortDir),
    filter: String,
    tree: bool,
    collapsed: HashSet<u64>,
    widths: Vec<f32>,
    visible: Vec<bool>,
    procs: Vec<Proc>,
    shape: Vec<(u32, u32)>,
}

struct ProcView {
    table: Id<ProcTable>,
    filter: Id<TextInput>,
    tree: Id<Checkbox>,
}

struct ResView {
    keys: Vec<String>,
    values: Vec<Option<Id<Label>>>,
    meters: Vec<Option<Id<Meter>>>,
    holder: Id<Container>,
}

struct SvcState {
    /// Per manager (system, user): `None` nothing heard yet, `Some(None)`
    /// the manager is not there.
    units: [Option<Option<Vec<Unit>>>; 2],
    user: bool,
    kind: usize,
    filter: String,
    sort: (usize, SortDir),
}

struct SvcView {
    table: Id<UnitTable>,
    filter: Id<TextInput>,
    kind: Id<ComboBox>,
    manager: Id<ComboBox>,
    note: Id<Label>,
}

struct LogState {
    store: Rc<RefCell<Store>>,
    feed: Option<Feed>,
    paused: bool,
    held: Vec<Entry>,
    max_prio: u8,
    unit: String,
    text: String,
    ended: Option<String>,
}

struct LogView {
    table: Id<LogTable>,
    unit: Id<TextInput>,
    text: Id<TextInput>,
    prio: Id<ComboBox>,
    pause: Id<Button>,
    clear: Id<Button>,
}

const PRIORITY_CHOICES: [(&str, u8); 6] = [
    ("All priorities", 7),
    ("Info and above", 6),
    ("Notice and above", 5),
    ("Warning and above", 4),
    ("Error and above", 3),
    ("Critical and above", 2),
];

pub struct Monitor {
    cfg: Config,
    tab: Tab,
    visible: bool,
    interval: u64,
    waker: Option<Waker>,
    menu: Id<MenuBar>,
    sidebar: Id<List>,
    holder: Id<Container>,
    status: Id<Label>,
    clip: Id<ClipSink>,
    tab_root: Option<Id<Container>>,
    summary: Option<Summary>,
    note: String,
    my_uid: u32,
    // telemetry
    telemetry: Option<Telemetry>,
    mode: Mode,
    // tabs
    ps: ProcState,
    pv: Option<ProcView>,
    peaks: HashMap<String, f64>,
    last_res: Option<Resources>,
    rv: Option<ResView>,
    ss: SvcState,
    sv: Option<SvcView>,
    bus: Option<units::Handle>,
    /// When each unit action still waiting for systemd (or polkit) was sent.
    acts_pending: Vec<Instant>,
    ls: LogState,
    lv: Option<LogView>,
    dialogs: Vec<(DialogId, Pending)>,
}

fn tab_from(name: &str) -> Tab {
    TABS.iter()
        .position(|t| *t == name)
        .map_or(Tab::Processes, |i| ALL_TABS[i])
}

fn row_container(ui: &mut Ui, parent: impl Into<rot_ui::WidgetId>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}

impl Monitor {
    pub fn build(ui: &mut Ui, cfg: Config) -> Monitor {
        let colors = ui.theme().tokens.colors.clone();
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let interval_items = |secs: u64| {
            [1u64, 2, 5]
                .iter()
                .map(|s| {
                    MenuItem::new(
                        format!("{s} second{}", if *s == 1 { "" } else { "s" }),
                        format!("interval.{s}"),
                    )
                    .radio(1, *s == secs)
                })
                .collect::<Vec<_>>()
        };
        let col_items: Vec<MenuItem> = COLUMNS
            .iter()
            .enumerate()
            .map(|(i, c)| MenuItem::new(*c, format!("col.{i}")).checkable(true))
            .collect();
        let menu = ui.add(
            root,
            MenuBar::new(vec![
                (
                    "&File".into(),
                    Menu::new(vec![MenuItem::new("&Quit", "quit")]),
                ),
                (
                    "&View".into(),
                    Menu::new(vec![
                        MenuItem::submenu(
                            "&Refresh interval",
                            Menu::new(interval_items(cfg.monitor.refresh_secs)),
                        ),
                        MenuItem::submenu("&Columns", Menu::new(col_items)),
                        MenuItem::new("&Tree view", "tree").checkable(cfg.processes.tree),
                        MenuItem::separator(),
                        MenuItem::new("Refresh &now", "refresh"),
                    ]),
                ),
                (
                    "&Help".into(),
                    Menu::new(vec![MenuItem::new("&About", "about")]),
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
            List::new(ALL_TABS.iter().map(|t| ListRow::new(t.title())).collect())
                .visible_rows(ALL_TABS.len()),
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
            Label::new("Waiting for the first sample"),
            Layout::default().pad(Space::Sm),
        );
        let clip = ui.add(
            root,
            ClipSink::default(),
            Layout::default().width(0.0).height(0.0),
        );
        let k = &cfg.keys;
        for (cmd, chord, scope) in [
            ("quit", &k.quit, Scope::Global),
            ("find", &k.find, Scope::Global),
            ("refresh", &k.refresh, Scope::Global),
            ("copy", &k.copy, Scope::Focused),
            ("tab.0", &k.processes, Scope::Global),
            ("tab.1", &k.resources, Scope::Global),
            ("tab.2", &k.services, Scope::Global),
            ("tab.3", &k.logs, Scope::Global),
        ] {
            if let Err(e) = ui.bind_shortcut(cmd, chord, scope) {
                eprintln!("rot-monitor: {e}");
            }
        }
        let tab = tab_from(&cfg.monitor.tab);
        let store = Rc::new(RefCell::new(Store::new(cfg.logs.buffer)));
        let ps = ProcState {
            sort: (4, SortDir::Desc),
            filter: String::new(),
            tree: cfg.processes.tree,
            collapsed: HashSet::new(),
            widths: vec![180.0, 60.0, 90.0, 50.0, 70.0, 90.0, 70.0, 420.0],
            visible: vec![true; COLUMNS.len()],
            procs: Vec::new(),
            shape: Vec::new(),
        };
        let mut m = Monitor {
            interval: cfg.monitor.refresh_secs,
            cfg,
            tab,
            visible: true,
            waker: None,
            menu,
            sidebar,
            holder,
            status,
            clip,
            tab_root: None,
            summary: None,
            note: String::new(),
            my_uid: proc::my_uid(),
            telemetry: None,
            mode: Mode::Off,
            ps,
            pv: None,
            peaks: HashMap::new(),
            last_res: None,
            rv: None,
            ss: SvcState {
                units: [None, None],
                user: false,
                kind: 0,
                filter: String::new(),
                sort: (0, SortDir::Asc),
            },
            sv: None,
            bus: None,
            acts_pending: Vec::new(),
            ls: LogState {
                store,
                feed: None,
                paused: false,
                held: Vec::new(),
                max_prio: 7,
                unit: String::new(),
                text: String::new(),
                ended: None,
            },
            lv: None,
            dialogs: Vec::new(),
        };
        let _ = colors;
        if let Some(l) = ui.get_mut(sidebar) {
            l.select(Some(tab.index()));
        }
        if let Some(b) = ui.get_mut(menu) {
            for i in 0..COLUMNS.len() {
                b.set_checked(&format!("col.{i}"), true);
            }
        }
        m.show_tab(ui, tab);
        m
    }

    // ── tabs ────────────────────────────────────────────────────────────

    fn show_tab(&mut self, ui: &mut Ui, tab: Tab) {
        if let Some(r) = self.tab_root.take() {
            ui.remove(r);
        }
        self.pv = None;
        self.rv = None;
        self.sv = None;
        self.lv = None;
        self.tab = tab;
        self.note.clear();
        if let Some(l) = ui.get_mut(self.sidebar) {
            l.select(Some(tab.index()));
        }
        let root = ui.add(
            self.holder,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm)
                .grow(1.0),
        );
        self.tab_root = Some(root);
        match tab {
            Tab::Processes => self.build_processes(ui, root),
            Tab::Resources => self.build_resources(ui, root),
            Tab::Services => self.build_services(ui, root),
            Tab::Logs => self.build_logs(ui, root),
        }
        self.sync_runtime(ui);
        self.update_status(ui);
    }

    fn colors(ui: &Ui) -> (Rgba, Rgba, Rgba) {
        let c = &ui.theme().tokens.colors;
        (c.muted, c.warning, c.urgent)
    }

    // ── runtime gating ──────────────────────────────────────────────────

    /// Start or stop everything that runs in the background to match what
    /// is on screen: samples only while the window is visible and the
    /// tab needs them; the D-Bus worker only on a shown Services tab; the
    /// journal wakes the UI only on a shown Logs tab.
    fn sync_runtime(&mut self, ui: &mut Ui) {
        let mode = match (self.visible, self.tab) {
            (true, Tab::Processes) => Mode::Processes,
            (true, Tab::Resources) => Mode::Resources,
            _ => Mode::Off,
        };
        if mode != Mode::Off
            && self.telemetry.is_none()
            && let Some(w) = &self.waker
        {
            self.telemetry = Telemetry::spawn(
                w.clone(),
                Duration::from_secs(self.interval),
                self.cfg.processes.pss,
            );
        }
        if mode != self.mode {
            self.mode = mode;
            if let Some(t) = &self.telemetry {
                t.set_mode(mode);
            }
        }
        let want_bus = keep_bus(
            self.visible && self.tab == Tab::Services,
            &mut self.acts_pending,
            Instant::now(),
        );
        if want_bus {
            if self.bus.is_none()
                && let Some(w) = &self.waker
            {
                self.bus = units::Handle::spawn(w.clone());
            }
        } else {
            // Dropping the handle ends the worker thread; not while a
            // polkit prompt or a systemd job answer is still expected.
            self.bus = None;
        }
        let logs_on = self.visible && self.tab == Tab::Logs;
        if logs_on && self.ls.feed.is_none() && self.ls.ended.is_none() {
            self.start_journal();
        }
        if let Some(f) = &self.ls.feed {
            f.set_active(logs_on);
        }
        if logs_on {
            self.drain_journal(ui);
        }
    }

    fn start_journal(&mut self) {
        let Some(w) = &self.waker else { return };
        let l = &self.cfg.logs;
        match Feed::start(w.clone(), l.initial_lines, l.buffer) {
            Ok(f) => self.ls.feed = Some(f),
            Err(e) => self.ls.ended = Some(e),
        }
    }

    fn update_status(&mut self, ui: &mut Ui) {
        let mut t = match &self.summary {
            Some(s) => res::status_text(
                s,
                (!self.ps.procs.is_empty()).then_some(self.ps.procs.len()),
            ),
            None => "No samples yet: Processes and Resources are sampled while shown".into(),
        };
        if !self.note.is_empty() {
            t.push_str("   |   ");
            t.push_str(&self.note);
        }
        if let Some(l) = ui.get_mut(self.status) {
            l.set_text(t);
        }
    }

    fn say(&mut self, ui: &mut Ui, note: impl Into<String>) {
        self.note = note.into().split_whitespace().collect::<Vec<_>>().join(" ");
        self.update_status(ui);
    }

    // ── Processes ───────────────────────────────────────────────────────

    fn build_processes(&mut self, ui: &mut Ui, root: Id<Container>) {
        let bar = row_container(ui, root);
        let filter = ui.add(
            bar,
            TextInput::new()
                .placeholder("Filter by name, user, command or pid")
                .with_text(self.ps.filter.clone()),
            Layout::default().grow(1.0),
        );
        let tree = ui.add(bar, Checkbox::new("Tree", self.ps.tree), Layout::default());
        let (muted, warning, urgent) = Self::colors(ui);
        let _ = muted;
        let mut cols: Vec<Column> = COLUMNS
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut c = Column::new(*t).width(self.ps.widths[i]).sortable();
                if matches!(i, 1 | 4 | 5 | 6) {
                    c = c.numeric();
                }
                if !self.ps.visible[i] {
                    c = c.hidden();
                }
                c
            })
            .collect();
        cols[7] = std::mem::replace(&mut cols[7], Column::new("")).min_width(120.0);
        let menu = Menu::new(vec![
            MenuItem::new("&Stop (SIGTERM)", "proc.term"),
            MenuItem::new("&Kill (SIGKILL)…", "proc.kill"),
            MenuItem::separator(),
            MenuItem::new("S&uspend (SIGSTOP)", "proc.stop"),
            MenuItem::new("&Continue (SIGCONT)", "proc.cont"),
        ]);
        let table: Id<ProcTable> = ui.add(
            root,
            Table::new(
                cols,
                Data::new(ProcCells {
                    map: HashMap::new(),
                    warning,
                    urgent,
                }),
            )
            .multi(true)
            .with_sort(self.ps.sort.0, self.ps.sort.1)
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        self.pv = Some(ProcView {
            table,
            filter,
            tree,
        });
        self.ps.shape.clear();
        self.refresh_procs(ui);
        ui.set_focus(Some(table.id()));
    }

    /// Bring the table in line with the latest samples: in place when the
    /// rows are the same and in the same order, else rebuilt.
    fn refresh_procs(&mut self, ui: &mut Ui) {
        let Some(v) = &self.pv else { return };
        let table = v.table;
        let needle = self.ps.filter.trim().to_lowercase();
        let o = procview::order(&self.ps.procs, &needle, self.ps.sort, self.ps.tree);
        let shp = procview::shape(&o);
        let map: HashMap<u64, Proc> = self
            .ps
            .procs
            .iter()
            .map(|p| (p.pid as u64, p.clone()))
            .collect();
        if shp == self.ps.shape {
            let mut bounds = Vec::new();
            if let Some(t) = ui.get_mut_quiet(table) {
                let ranges = procview::changed_rows(t.model(), &map);
                t.model_mut().cells_mut().map = map;
                for r in ranges {
                    if let Some(b) = t.rows_changed(r) {
                        bounds.push(b);
                    }
                }
            }
            for b in bounds {
                ui.damage_bounds(table, b);
            }
        } else {
            let collapsed = &mut self.ps.collapsed;
            if let Some(t) = ui.get_mut(table) {
                procview::learn_collapsed(t.model(), collapsed);
                t.update(|td| procview::fill(td, &o, collapsed, map));
            }
            self.ps.shape = shp;
        }
        self.report_visible(ui);
    }

    /// Tell the sampler which rows are on screen (their PSS is read).
    fn report_visible(&self, ui: &Ui) {
        let (Some(v), Some(t)) = (&self.pv, &self.telemetry) else {
            return;
        };
        if !self.cfg.processes.pss {
            return;
        }
        if let Some(tab) = ui.get(v.table) {
            let m = tab.model();
            let pids: Vec<u32> = tab
                .visible_window()
                .filter(|r| *r < m.len())
                .map(|r| m.key(r) as u32)
                .collect();
            t.set_visible(pids);
        }
    }

    fn selected_procs(&self, ui: &Ui) -> Vec<(u32, u32, String, u64)> {
        let Some(v) = &self.pv else {
            return Vec::new();
        };
        let Some(t) = ui.get(v.table) else {
            return Vec::new();
        };
        t.selected_keys()
            .into_iter()
            .filter_map(|k| {
                let p = t.model().cells().map.get(&k)?;
                Some((p.pid, p.uid, p.name.to_string(), p.start))
            })
            .collect()
    }

    fn signal(&mut self, ui: &mut Ui, sig: Sig) {
        let sel = self.selected_procs(ui);
        if sel.is_empty() {
            self.say(ui, "Select a process first.");
            return;
        }
        let targets: Vec<(u32, u32)> = sel.iter().map(|(p, u, ..)| (*p, *u)).collect();
        let plan = proc::plan_signal(&targets, self.my_uid, sig);
        if sig == Sig::Kill {
            if plan.send.is_empty() {
                self.explain_sudo(ui, plan.sudo);
                return;
            }
            let mut spec = MessageDialog::confirm(
                "Kill processes?",
                "SIGKILL ends them at once; they cannot save their work or clean up.",
                if plan.send.len() == 1 {
                    "Kill process"
                } else {
                    "Kill processes"
                },
            );
            for (pid, _, name, _) in sel.iter().filter(|(p, ..)| plan.send.contains(p)).take(8) {
                spec = spec.change(format!("Kill {name} (pid {pid})"));
            }
            if plan.send.len() > 8 {
                spec = spec.change(format!("... and {} more", plan.send.len() - 8));
            }
            if let Some(s) = &plan.sudo {
                spec = spec.change(format!("Not yours, needs privileges: {s}"));
            }
            let id = ui.open_dialog(spec.spec());
            let own = sel
                .iter()
                .filter(|(p, ..)| plan.send.contains(p))
                .map(|(p, _, _, s)| (*p, *s))
                .collect();
            self.dialogs.push((
                id,
                Pending::Kill {
                    own,
                    sudo: plan.sudo,
                },
            ));
            return;
        }
        let own: Vec<(u32, u64)> = sel
            .iter()
            .filter(|(p, ..)| plan.send.contains(p))
            .map(|(p, _, _, s)| (*p, *s))
            .collect();
        self.deliver(ui, &own, sig);
        if plan.sudo.is_some() {
            self.explain_sudo(ui, plan.sudo);
        }
    }

    fn deliver(&mut self, ui: &mut Ui, pids: &[(u32, u64)], sig: Sig) {
        let mut failed = Vec::new();
        for (p, start) in pids {
            if let Err(e) = proc::send_signal(*p, *start, sig) {
                failed.push(format!("{p}: {e}"));
            }
        }
        if failed.is_empty() {
            self.say(
                ui,
                format!("Sent SIG{} to {} process(es).", sig.name(), pids.len()),
            );
        } else {
            self.say(
                ui,
                format!("SIG{} failed: {}", sig.name(), failed.join("; ")),
            );
        }
        if let Some(t) = &self.telemetry {
            t.now();
        }
    }

    fn explain_sudo(&mut self, ui: &mut Ui, sudo: Option<String>) {
        let Some(cmd) = sudo else { return };
        let spec = MessageDialog::confirm(
            "Needs privileges",
            "These processes belong to another user. Rot Monitor signals only your own processes; run this in a terminal:",
            "Copy command",
        )
        .change(cmd.clone())
        .cancel_label("Close");
        let id = ui.open_dialog(spec.spec());
        self.dialogs.push((id, Pending::Copy(cmd)));
    }

    // ── Resources ───────────────────────────────────────────────────────

    fn build_resources(&mut self, ui: &mut Ui, root: Id<Container>) {
        let holder = ui.add(
            root,
            Container::new(),
            Layout::scroll().gap(Space::Sm).pad(Space::Sm),
        );
        self.rv = Some(ResView {
            keys: Vec::new(),
            values: Vec::new(),
            meters: Vec::new(),
            holder,
        });
        if let Some(r) = self.last_res.take() {
            self.show_resources(ui, &r);
            self.last_res = Some(r);
        }
    }

    fn show_resources(&mut self, ui: &mut Ui, r: &Resources) {
        let rows = res::resource_rows(r, &mut self.peaks);
        let Some(v) = &mut self.rv else { return };
        let keys: Vec<String> = rows.iter().map(|x| x.key.clone()).collect();
        if keys != v.keys {
            // The set of cores, interfaces or disks changed: rebuild.
            let holder = v.holder;
            for c in ui.children(holder).to_vec() {
                ui.remove(c);
            }
            v.values.clear();
            v.meters.clear();
            for row in &rows {
                let (val, meter) = Self::add_row(ui, holder, row);
                v.values.push(val);
                v.meters.push(meter);
            }
            v.keys = keys;
            return;
        }
        for (i, row) in rows.iter().enumerate() {
            if let Some(id) = v.values[i]
                && let Some(l) = ui.get_mut(id)
                && l.text() != row.value
            {
                l.set_text(row.value.clone());
            }
            if let (Some(id), Some(f)) = (v.meters[i], row.frac)
                && ui.get_mut_quiet(id).is_some_and(|m| m.set(f))
                && let Some(b) = ui.bounds(id)
            {
                ui.damage_bounds(id, b);
            }
        }
    }

    fn add_row(
        ui: &mut Ui,
        holder: Id<Container>,
        row: &RRow,
    ) -> (Option<Id<Label>>, Option<Id<Meter>>) {
        if row.head {
            ui.add(holder, Separator::horizontal(), Layout::default());
            ui.add(
                holder,
                Label::new(row.name.clone()).muted(),
                Layout::default(),
            );
            return (None, None);
        }
        let line = row_container(ui, holder);
        ui.add(
            line,
            Label::new(row.name.clone()),
            Layout::default().width(170.0),
        );
        let meter = row.frac.map(|f| {
            let id = ui.add(
                line,
                Meter::new(row.name.clone()),
                Layout::default().grow(1.0).height(14.0),
            );
            if let Some(m) = ui.get_mut(id) {
                m.set(f);
            }
            id
        });
        if meter.is_none() {
            ui.add(line, Container::new(), Layout::default().grow(1.0));
        }
        let val = ui.add(
            line,
            Label::new(row.value.clone()),
            Layout::default().width(260.0),
        );
        (Some(val), meter)
    }

    // ── Services ────────────────────────────────────────────────────────

    fn build_services(&mut self, ui: &mut Ui, root: Id<Container>) {
        let bar = row_container(ui, root);
        let manager = ui.add(
            bar,
            ComboBox::new(
                ["System services", "User services"],
                Some(self.ss.user as usize),
            ),
            Layout::default(),
        );
        let kind = ui.add(
            bar,
            ComboBox::new(TYPES.iter().map(|t| t.0), Some(self.ss.kind)),
            Layout::default(),
        );
        let filter = ui.add(
            bar,
            TextInput::new()
                .placeholder("Filter by name or description")
                .with_text(self.ss.filter.clone()),
            Layout::default().grow(1.0),
        );
        let note = ui.add(root, Label::new("").muted(), Layout::default());
        let (muted, warning, urgent) = Self::colors(ui);
        let cols = vec![
            Column::new("Unit").width(260.0).sortable(),
            Column::new("Description").width(320.0).sortable(),
            Column::new("Load").width(80.0).sortable(),
            Column::new("Active").width(80.0).sortable(),
            Column::new("Sub").width(90.0).sortable(),
            Column::new("Enabled").width(100.0).sortable(),
        ];
        let menu = Menu::new(vec![
            MenuItem::new("&Start", "unit.start"),
            MenuItem::new("S&top…", "unit.stop"),
            MenuItem::new("&Restart", "unit.restart"),
            MenuItem::separator(),
            MenuItem::new("&Enable", "unit.enable"),
            MenuItem::new("&Disable", "unit.disable"),
        ]);
        let table = ui.add(
            root,
            Table::new(
                cols,
                UnitModel {
                    rows: Vec::new(),
                    muted,
                    warning,
                    urgent,
                },
            )
            .with_sort(self.ss.sort.0, self.ss.sort.1)
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        self.sv = Some(SvcView {
            table,
            filter,
            kind,
            manager,
            note,
        });
        self.refresh_units(ui);
        ui.set_focus(Some(table.id()));
    }

    fn visible_units(&self) -> Vec<Unit> {
        let Some(Some(all)) = &self.ss.units[self.ss.user as usize] else {
            return Vec::new();
        };
        let suffix = TYPES[self.ss.kind.min(TYPES.len() - 1)].1;
        let needle = self.ss.filter.trim().to_lowercase();
        let mut v: Vec<Unit> = all
            .iter()
            .filter(|u| suffix.is_none_or(|s| u.name.ends_with(s)))
            .filter(|u| {
                needle.is_empty()
                    || journal::contains_ci(&u.name, &needle)
                    || journal::contains_ci(&u.description, &needle)
            })
            .cloned()
            .collect();
        let (col, dir) = self.ss.sort;
        v.sort_by(|a, b| {
            let o = match col {
                1 => a.description.cmp(&b.description),
                2 => a.load.cmp(&b.load),
                3 => a.active.cmp(&b.active),
                4 => a.sub.cmp(&b.sub),
                5 => a.enabled.cmp(&b.enabled),
                _ => a.name.cmp(&b.name),
            }
            .then_with(|| a.name.cmp(&b.name));
            if dir == SortDir::Desc { o.reverse() } else { o }
        });
        v
    }

    fn refresh_units(&mut self, ui: &mut Ui) {
        let rows = self.visible_units();
        let Some(v) = &self.sv else { return };
        let (table, note) = (v.table, v.note);
        let text = match &self.ss.units[self.ss.user as usize] {
            None => "Connecting to systemd...".to_string(),
            Some(None) => format!(
                "The systemd {} manager is not available.",
                if self.ss.user { "user" } else { "system" }
            ),
            Some(Some(_)) => String::new(),
        };
        if let Some(l) = ui.get_mut(note)
            && l.text() != text
        {
            l.set_text(text);
        }
        if let Some(t) = ui.get_mut(table) {
            t.update(|m| m.rows = rows);
        }
        self.update_unit_menu(ui);
    }

    fn selected_unit(&self, ui: &Ui) -> Option<Unit> {
        let v = self.sv.as_ref()?;
        let t = ui.get(v.table)?;
        let key = t.cursor_key()?;
        t.model()
            .rows
            .iter()
            .find(|u| key_of(&u.name) == key)
            .cloned()
    }

    fn update_unit_menu(&mut self, ui: &mut Ui) {
        let u = self.selected_unit(ui);
        let Some(v) = &self.sv else { return };
        let Some(t) = ui.get_mut_quiet(v.table) else {
            return;
        };
        let Some(m) = t.context_menu_mut() else {
            return;
        };
        let (active, state, loaded) = match &u {
            Some(u) => (
                matches!(u.active.as_str(), "active" | "activating" | "reloading"),
                u.enabled.as_str(),
                u.load != "masked",
            ),
            None => (false, "", false),
        };
        m.set_enabled("unit.start", u.is_some() && !active && loaded);
        m.set_enabled("unit.stop", u.is_some() && active);
        m.set_enabled("unit.restart", u.is_some() && loaded);
        m.set_enabled("unit.enable", matches!(state, "disabled"));
        m.set_enabled(
            "unit.disable",
            matches!(state, "enabled" | "enabled-runtime"),
        );
    }

    fn unit_action(&mut self, ui: &mut Ui, action: Action) {
        let Some(u) = self.selected_unit(ui) else {
            self.say(ui, "Select a unit first.");
            return;
        };
        let user = self.ss.user;
        if matches!(action, Action::Stop | Action::Restart | Action::Disable) {
            let (title, body, button) = match action {
                Action::Stop => (
                    "Stop unit?",
                    "Stopping a service ends what depends on it.",
                    "Stop",
                ),
                Action::Restart => (
                    "Restart unit?",
                    "Restarting a service interrupts what is using it.",
                    "Restart",
                ),
                _ => (
                    "Disable unit?",
                    "It will no longer start by itself; it keeps running until stopped.",
                    "Disable",
                ),
            };
            let spec = MessageDialog::confirm(title, body, button).change(format!(
                "{} {} ({} manager){}",
                button,
                u.name,
                if user { "user" } else { "system" },
                if u.description.is_empty() {
                    String::new()
                } else {
                    format!(": {}", u.description)
                }
            ));
            let id = ui.open_dialog(spec.spec());
            self.dialogs.push((
                id,
                Pending::Unit {
                    user,
                    name: u.name,
                    action,
                },
            ));
            return;
        }
        self.run_unit(ui, user, &u.name, action);
    }

    fn run_unit(&mut self, ui: &mut Ui, user: bool, name: &str, action: Action) {
        match &self.bus {
            Some(b) => {
                b.act(user, name, action);
                self.acts_pending.push(Instant::now());
                self.say(ui, format!("Asking systemd to {} {name}...", action.verb()));
            }
            None => self.say(ui, "The D-Bus worker is not running."),
        }
    }

    // ── Logs ────────────────────────────────────────────────────────────

    fn build_logs(&mut self, ui: &mut Ui, root: Id<Container>) {
        let bar = row_container(ui, root);
        let sel = PRIORITY_CHOICES
            .iter()
            .position(|p| p.1 == self.ls.max_prio)
            .unwrap_or(0);
        let prio = ui.add(
            bar,
            ComboBox::new(PRIORITY_CHOICES.iter().map(|p| p.0), Some(sel)),
            Layout::default(),
        );
        let unit = ui.add(
            bar,
            TextInput::new()
                .placeholder("Unit")
                .with_text(self.ls.unit.clone()),
            Layout::default().width(180.0),
        );
        let text = ui.add(
            bar,
            TextInput::new()
                .placeholder("Search the messages")
                .with_text(self.ls.text.clone()),
            Layout::default().grow(1.0),
        );
        let pause = ui.add(
            bar,
            Button::new(if self.ls.paused { "Resume" } else { "Pause" }),
            Layout::default(),
        );
        let clear = ui.add(bar, Button::new("Clear"), Layout::default());
        let (muted, warning, urgent) = Self::colors(ui);
        let cols = vec![
            Column::new("Time").width(140.0),
            Column::new("Priority").width(80.0),
            Column::new("Unit").width(170.0),
            Column::new("Message").width(700.0),
        ];
        let table = ui.add(
            root,
            Table::new(
                cols,
                LogModel {
                    store: self.ls.store.clone(),
                    muted,
                    warning,
                    urgent,
                },
            )
            .multi(true),
            Layout::default().grow(1.0),
        );
        self.lv = Some(LogView {
            table,
            unit,
            text,
            prio,
            pause,
            clear,
        });
        self.scroll_logs_to_end(ui);
        ui.set_focus(Some(table.id()));
    }

    fn scroll_logs_to_end(&self, ui: &mut Ui) {
        let Some(v) = &self.lv else { return };
        let n = self.ls.store.borrow().len();
        if let Some(t) = ui.get_mut(v.table)
            && n > 0
        {
            t.refresh();
            t.scroll_to_row(n - 1);
        }
    }

    /// Move what the reader queued into the log (or hold it while paused).
    fn drain_journal(&mut self, ui: &mut Ui) {
        let Some(f) = &self.ls.feed else { return };
        let new = f.drain();
        if new.is_empty() {
            return;
        }
        if self.ls.paused {
            self.ls.held.extend(new);
            let cap = self.cfg.logs.buffer;
            if self.ls.held.len() > cap {
                let over = self.ls.held.len() - cap;
                self.ls.held.drain(..over);
            }
            return;
        }
        self.append_logs(ui, new);
    }

    fn append_logs(&mut self, ui: &mut Ui, new: Vec<Entry>) {
        let follow = self.lv.as_ref().is_none_or(|v| {
            ui.get(v.table)
                .is_none_or(|t| t.visible_window().end >= self.ls.store.borrow().len())
        });
        {
            let mut s = self.ls.store.borrow_mut();
            for e in new {
                s.push(e);
            }
        }
        let Some(v) = &self.lv else { return };
        let n = self.ls.store.borrow().len();
        if let Some(t) = ui.get_mut(v.table) {
            t.refresh();
            if follow && n > 0 {
                t.scroll_to_row(n - 1);
            }
        }
    }

    fn apply_log_filter(&mut self, ui: &mut Ui) {
        let f = Filter::new(self.ls.max_prio, &self.ls.unit, &self.ls.text);
        self.ls.store.borrow_mut().set_filter(f);
        self.scroll_logs_to_end(ui);
        let (shown, total) = {
            let s = self.ls.store.borrow();
            (s.len(), s.total())
        };
        self.say(ui, format!("{shown} of {total} log entries shown."));
    }

    // ── copy ────────────────────────────────────────────────────────────

    fn copy_selection(&mut self, ui: &mut Ui) {
        let text = match self.tab {
            Tab::Logs => {
                let Some(v) = &self.lv else { return };
                let Some(t) = ui.get(v.table) else { return };
                let mut keys = t.selected_keys();
                keys.sort_unstable();
                let s = self.ls.store.borrow();
                keys.iter()
                    .filter_map(|k| s.entry(*k).map(log_line))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Tab::Processes => {
                let Some(v) = &self.pv else { return };
                let Some(t) = ui.get(v.table) else { return };
                let mut ps: Vec<&Proc> = t
                    .selected_keys()
                    .into_iter()
                    .filter_map(|k| t.model().cells().map.get(&k))
                    .collect();
                ps.sort_by_key(|p| p.pid);
                ps.iter()
                    .map(|p| format!("{} {} {}", p.pid, p.name, p.cmdline))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Tab::Services => match self.selected_unit(ui) {
                Some(u) => u.name,
                None => String::new(),
            },
            Tab::Resources => return,
        };
        if text.is_empty() {
            return;
        }
        let lines = text.lines().count();
        if let Some(c) = ui.get_mut(self.clip) {
            c.text = text;
        }
        ui.activate(self.clip.id());
        self.say(ui, format!("Copied {lines} line(s) to the clipboard."));
    }

    // ── messages and events ─────────────────────────────────────────────

    fn tick(&mut self, ui: &mut Ui, t: Tick) {
        if self.mode == Mode::Off {
            return;
        }
        match t {
            Tick::Processes { procs, summary } => {
                self.summary = Some(summary);
                if self.mode == Mode::Processes {
                    self.ps.procs = procs;
                    self.refresh_procs(ui);
                    self.update_status(ui);
                }
            }
            Tick::Resources(r) => {
                if self.mode == Mode::Resources {
                    self.summary = Some(r.summary.clone());
                    if self.rv.is_some() {
                        self.show_resources(ui, &r);
                    }
                    self.last_res = Some(*r);
                    self.update_status(ui);
                }
            }
        }
    }

    fn unit_update(&mut self, ui: &mut Ui, u: units::Update) {
        match u {
            units::Update::Units { user, units } => {
                self.ss.units[user as usize] = Some(units);
                if self.sv.is_some() && user == self.ss.user {
                    self.refresh_units(ui);
                }
            }
            units::Update::Done {
                name,
                action,
                result,
                ..
            } => {
                if !self.acts_pending.is_empty() {
                    self.acts_pending.remove(0);
                }
                match result {
                    Ok(s) if s.is_empty() => {
                        self.say(ui, format!("Asked systemd to {} {name}.", action.verb()))
                    }
                    Ok(s) => self.say(
                        ui,
                        format!("Asked systemd to {} {name}: {s}.", action.verb()),
                    ),
                    Err(e) => self.say(ui, format!("Cannot {} {name}: {e}", action.verb())),
                }
                self.sync_runtime(ui);
            }
        }
    }

    fn set_interval(&mut self, ui: &mut Ui, secs: u64) {
        self.interval = secs;
        if let Some(t) = &self.telemetry {
            t.set_interval(Duration::from_secs(secs));
        }
        if let Some(b) = ui.get_mut(self.menu) {
            for s in [1, 2, 5] {
                b.set_checked(&format!("interval.{s}"), s == secs);
            }
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" => ui.quit(),
            "refresh" => {
                if let Some(t) = &self.telemetry {
                    t.now();
                }
            }
            "find" => {
                let id = match self.tab {
                    Tab::Processes => self.pv.as_ref().map(|v| v.filter.id()),
                    Tab::Services => self.sv.as_ref().map(|v| v.filter.id()),
                    Tab::Logs => self.lv.as_ref().map(|v| v.text.id()),
                    Tab::Resources => None,
                };
                if let Some(id) = id {
                    ui.set_focus(Some(id));
                }
            }
            "copy" => self.copy_selection(ui),
            "about" => {
                let spec = DialogSpec::new(
                    "About Rot Monitor",
                    DialogBody::Text(
                        "Rot Monitor\nProcesses, resources, systemd services and the journal.\n\
Part of Rot, an Arch Linux derivative."
                            .into(),
                    ),
                )
                .button(DialogButton::new(0, "Close", ButtonRole::Primary));
                let id = ui.open_dialog(spec);
                self.dialogs.push((id, Pending::Info));
            }
            "tree" => {
                let on = ui
                    .get(self.menu)
                    .and_then(|m| m.is_checked("tree"))
                    .unwrap_or(false);
                self.set_tree(ui, on);
            }
            "proc.term" => self.signal(ui, Sig::Term),
            "proc.kill" => self.signal(ui, Sig::Kill),
            "proc.stop" => self.signal(ui, Sig::Stop),
            "proc.cont" => self.signal(ui, Sig::Cont),
            "unit.start" => self.unit_action(ui, Action::Start),
            "unit.stop" => self.unit_action(ui, Action::Stop),
            "unit.restart" => self.unit_action(ui, Action::Restart),
            "unit.enable" => self.unit_action(ui, Action::Enable),
            "unit.disable" => self.unit_action(ui, Action::Disable),
            _ => {
                if let Some(n) = c.strip_prefix("tab.").and_then(|n| n.parse::<usize>().ok()) {
                    if let Some(t) = ALL_TABS.get(n) {
                        self.show_tab(ui, *t);
                    }
                } else if let Some(n) = c.strip_prefix("interval.").and_then(|n| n.parse().ok()) {
                    self.set_interval(ui, n);
                } else if let Some(i) = c.strip_prefix("col.").and_then(|n| n.parse::<usize>().ok())
                {
                    let on = ui
                        .get(self.menu)
                        .and_then(|m| m.is_checked(c))
                        .unwrap_or(true);
                    if i < self.ps.visible.len() {
                        self.ps.visible[i] = on;
                        if let Some(v) = &self.pv
                            && let Some(t) = ui.get_mut(v.table)
                        {
                            t.set_column_visible(i, on);
                        }
                    }
                }
            }
        }
    }

    fn set_tree(&mut self, ui: &mut Ui, on: bool) {
        self.ps.tree = on;
        if let Some(b) = ui.get_mut(self.menu) {
            b.set_checked("tree", on);
        }
        if let Some(v) = &self.pv {
            let id = v.tree;
            if let Some(c) = ui.get_mut(id)
                && c.checked() != on
            {
                c.set_checked(on);
            }
        }
        self.refresh_procs(ui);
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, button: Option<u32>) {
        let Some(i) = self.dialogs.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, p) = self.dialogs.remove(i);
        let ok = button == Some(MESSAGE_CONFIRM);
        match p {
            Pending::Info => {}
            Pending::Copy(cmd) if ok => {
                if let Some(c) = ui.get_mut(self.clip) {
                    c.text = cmd;
                }
                ui.activate(self.clip.id());
                self.say(ui, "Copied the command to the clipboard.");
            }
            Pending::Kill { own, sudo } if ok => {
                self.deliver(ui, &own, Sig::Kill);
                self.explain_sudo(ui, sudo);
            }
            Pending::Unit { user, name, action } if ok => self.run_unit(ui, user, &name, action),
            _ => {}
        }
    }

    fn event_table_sort(&mut self, ui: &mut Ui, w: rot_ui::WidgetId, col: usize, dir: SortDir) {
        if self.pv.as_ref().is_some_and(|v| v.table.id() == w) {
            self.ps.sort = (col, dir);
            if let Some(v) = &self.pv
                && let Some(t) = ui.get_mut(v.table)
            {
                t.set_sort(Some((col, dir)));
            }
            self.refresh_procs(ui);
        } else if self.sv.as_ref().is_some_and(|v| v.table.id() == w) {
            self.ss.sort = (col, dir);
            if let Some(v) = &self.sv
                && let Some(t) = ui.get_mut(v.table)
            {
                t.set_sort(Some((col, dir)));
            }
            self.refresh_units(ui);
        }
    }
}

impl App for Monitor {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.sync_runtime(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Tick>() {
            Ok(t) => return self.tick(ui, *t),
            Err(m) => m,
        };
        let msg = match msg.downcast::<units::Update>() {
            Ok(u) => {
                if self.bus.is_some() {
                    self.unit_update(ui, *u);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<journal::Wake>() {
            Ok(_) => {
                if self.visible && self.tab == Tab::Logs {
                    self.drain_journal(ui);
                }
                return;
            }
            Err(m) => m,
        };
        if let Ok(e) = msg.downcast::<journal::Ended>() {
            self.ls.feed = None;
            self.ls.ended = Some(e.0.clone());
            self.say(ui, e.0);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => ui.quit(),
            Event::Cancel => {}
            Event::Visible(v) => {
                self.visible = v;
                self.sync_runtime(ui);
            }
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, b) => self.dialog_closed(ui, id, b),
            Event::SelectionChanged(w, i) => {
                if w == self.sidebar.id() {
                    if let Some(t) = ALL_TABS.get(i)
                        && *t != self.tab
                    {
                        self.show_tab(ui, *t);
                    }
                } else if self.sv.as_ref().is_some_and(|v| v.kind.id() == w) {
                    self.ss.kind = i;
                    self.refresh_units(ui);
                } else if self.sv.as_ref().is_some_and(|v| v.manager.id() == w) {
                    self.ss.user = i == 1;
                    self.refresh_units(ui);
                } else if self.lv.as_ref().is_some_and(|v| v.prio.id() == w) {
                    self.ls.max_prio = PRIORITY_CHOICES.get(i).map_or(7, |p| p.1);
                    self.apply_log_filter(ui);
                } else if self.sv.as_ref().is_some_and(|v| v.table.id() == w) {
                    self.update_unit_menu(ui);
                } else if self.pv.as_ref().is_some_and(|v| v.table.id() == w) {
                    self.report_visible(ui);
                }
            }
            Event::SortRequested(w, c, d) => self.event_table_sort(ui, w, c, d),
            Event::ColumnsChanged(w) => {
                if let Some(v) = &self.pv
                    && v.table.id() == w
                    && let Some(t) = ui.get(v.table)
                {
                    for (i, c) in t.columns().iter().enumerate() {
                        self.ps.widths[i] = c.width;
                    }
                }
            }
            Event::Toggled(w, on) => {
                if self.pv.as_ref().is_some_and(|v| v.tree.id() == w) {
                    self.set_tree(ui, on);
                }
            }
            Event::Changed(w) => {
                let text = |ui: &Ui, id: Id<TextInput>| {
                    ui.get(id).map(|t| t.text().to_string()).unwrap_or_default()
                };
                if let Some(v) = &self.pv
                    && v.filter.id() == w
                {
                    self.ps.filter = text(ui, v.filter);
                    self.refresh_procs(ui);
                } else if let Some(v) = &self.sv
                    && v.filter.id() == w
                {
                    self.ss.filter = text(ui, v.filter);
                    self.refresh_units(ui);
                } else if let Some(v) = &self.lv
                    && (v.unit.id() == w || v.text.id() == w)
                {
                    self.ls.unit = text(ui, v.unit);
                    self.ls.text = text(ui, v.text);
                    self.apply_log_filter(ui);
                }
            }
            Event::Clicked(w) => {
                let Some(v) = &self.lv else { return };
                let which = log_button(w, v.pause.id(), v.clear.id());
                if which == Some(LogButton::Pause) {
                    self.ls.paused = !self.ls.paused;
                    let label = if self.ls.paused { "Resume" } else { "Pause" };
                    let pause = v.pause;
                    if let Some(b) = ui.get_mut(pause) {
                        b.set_label(label);
                    }
                    if !self.ls.paused {
                        let held = std::mem::take(&mut self.ls.held);
                        self.append_logs(ui, held);
                    }
                    let note = if self.ls.paused {
                        "Log paused; new entries are held."
                    } else {
                        "Log resumed."
                    };
                    self.say(ui, note);
                } else if which == Some(LogButton::Clear) {
                    self.ls.store.borrow_mut().clear();
                    self.ls.held.clear();
                    self.scroll_logs_to_end(ui);
                    if let Some(v) = &self.lv
                        && let Some(t) = ui.get_mut(v.table)
                    {
                        t.refresh();
                    }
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
    fn only_the_clear_button_clears_the_log() {
        assert_eq!(log_button(1, 1, 2), Some(LogButton::Pause));
        assert_eq!(log_button(2, 1, 2), Some(LogButton::Clear));
        assert_eq!(log_button(3, 1, 2), None);
    }

    #[test]
    fn the_bus_outlives_the_tab_while_actions_wait() {
        let t0 = Instant::now();
        let mut pending = vec![t0];
        assert!(keep_bus(false, &mut pending, t0 + Duration::from_secs(5)));
        // Lost answers are given up on.
        assert!(!keep_bus(
            false,
            &mut pending,
            t0 + Duration::from_secs(121)
        ));
        assert!(pending.is_empty());
        assert!(keep_bus(true, &mut pending, t0));
    }
}
