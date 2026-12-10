use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rot_ui::{
    Align, App, Button, ButtonRole, Checkbox, Column, ColumnWidth, ComboBox, Container, DialogBody,
    DialogButton, DialogId, DialogResult, DialogSpec, Event, Field, Finder, Id, JobFailed, Label,
    Layout, LevelMeter, MESSAGE_CANCEL, MESSAGE_CONFIRM, Menu, MenuBar, MenuItem, MenuSpec,
    Message, MessageDialog, SearchField, Separator, SidebarStack, SortDir, Space, Sparkline,
    StatusBar, Table, TableModel, Tone, ToolStrip, Tree, Ui, Waker, WidgetId,
};

use crate::config::{Config, TABS};
use crate::journal::{self, Entry, Feed, Filter, Store, priority_name};
use crate::proc::{self, COLUMNS, Proc, Sig};
use crate::procview::{self, Data, ProcCells};
use crate::res::{self, RRow, Resources, Summary};
use crate::telemetry::{self, Due, Mode, Sampled, Telemetry, Tick};
use crate::units::{self, Action, Level, TYPES, Unit};
use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::{Component, problem_line};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Processes,
    Resources,
    Services,
    Logs,
}

const ALL_TABS: [Tab; 4] = [Tab::Processes, Tab::Resources, Tab::Services, Tab::Logs];
const TITLES: [&str; 4] = ["Processes", "Resources", "Services", "Logs"];

impl Tab {
    fn index(self) -> usize {
        ALL_TABS.iter().position(|t| *t == self).unwrap_or(0)
    }
}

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
}

fn keep_bus(shown: bool, pending: &mut Vec<Instant>, now: Instant) -> bool {
    pending.retain(|t| now.saturating_duration_since(*t) < Duration::from_secs(120));
    shown || !pending.is_empty()
}

fn key_of(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

fn process_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Details", "proc.details"),
        MenuItem::separator(),
        MenuItem::new("Stop (SIGTERM)", "proc.term"),
        MenuItem::new("Kill (SIGKILL)…", "proc.kill"),
        MenuItem::separator(),
        MenuItem::new("Suspend (SIGSTOP)", "proc.stop"),
        MenuItem::new("Continue (SIGCONT)", "proc.cont"),
    ]
}

fn service_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Start", "unit.start"),
        MenuItem::new("Stop…", "unit.stop"),
        MenuItem::new("Restart", "unit.restart"),
        MenuItem::separator(),
        MenuItem::new("Enable", "unit.enable"),
        MenuItem::new("Disable", "unit.disable"),
    ]
}

#[derive(Default)]
struct UnitModel(Vec<(Unit, Vec<std::ops::Range<usize>>)>);

impl TableModel for UnitModel {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.0.get(row).map_or(0, |u| key_of(&u.0.name))
    }
    fn cell(&self, row: usize, column: usize) -> rot_ui::Cell<'_> {
        let Some((u, marks)) = self.0.get(row) else {
            return rot_ui::Cell::text("");
        };
        let c = rot_ui::Cell::text(match column {
            0 => &u.name,
            1 => &u.description,
            2 => &u.load,
            3 => &u.active,
            4 => &u.sub,
            _ => &u.enabled,
        });
        let c = if column == 0 {
            c.marks(marks.clone())
        } else {
            c
        };
        c.tone(match units::level(&u.load, &u.active, &u.sub) {
            Level::Failed => Tone::Urgent,
            Level::Changing => Tone::Warning,
            Level::Missing | Level::Idle => Tone::Muted,
            Level::Running => Tone::Normal,
        })
    }
}

struct LogModel(Rc<RefCell<Store>>);

fn stamp(e: &Entry) -> String {
    let secs = (e.ts_us / 1_000_000) as i64;
    rot_core::fmt::stamp_local(secs)
}

fn log_line(e: &Entry) -> String {
    let prio = priority_name(e.prio);
    format!("{} {prio} {}: {}", stamp(e), e.unit, e.message)
}

impl TableModel for LogModel {
    fn len(&self) -> usize {
        self.0.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        self.0.borrow().key(row)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.0.borrow().row_of(key)
    }
    fn cell(&self, row: usize, column: usize) -> rot_ui::Cell<'_> {
        let s = self.0.borrow();
        let Some(e) = s.row(row) else {
            return rot_ui::Cell::text("");
        };
        let c = match column {
            0 => rot_ui::Cell::text(stamp(e)),
            1 => rot_ui::Cell::text(priority_name(e.prio)),
            2 => rot_ui::Cell::text(e.unit.clone()),
            _ => rot_ui::Cell::text(e.message.lines().next().unwrap_or("").to_string()),
        };
        c.tone(match e.prio {
            0..=3 => Tone::Urgent,
            4 => Tone::Warning,
            7 => Tone::Muted,
            _ => Tone::Normal,
        })
    }
}

type ProcTable = Tree<ProcCells>;
type UnitTable = Table<UnitModel>;
type LogTable = Table<LogModel>;

struct ProcPage {
    table: Id<ProcTable>,
    filter: Id<SearchField>,
    tree: Id<Checkbox>,
    sort: (usize, SortDir),
    tree_on: bool,
    procs: Vec<Proc>,
    shape: Vec<(u32, u32)>,
}

struct ResLine {
    meter: Option<Id<LevelMeter>>,
    spark: Option<Id<Sparkline>>,
    value: Option<Id<Label>>,
}

const HISTORY: usize = 60;

struct ResPage {
    holder: Id<Container>,
    keys: Vec<String>,
    lines: Vec<ResLine>,
    peaks: HashMap<String, f64>,

    history: HashMap<String, VecDeque<f32>>,
}

struct SvcPage {
    table: Id<UnitTable>,
    filter: Id<SearchField>,
    kind: Id<ComboBox>,
    manager: Id<ComboBox>,
    note: Id<Label>,

    units: [Option<Option<Vec<Unit>>>; 2],
    user: bool,
    kind_i: usize,
    sort: (usize, SortDir),
}

struct LogPage {
    table: Id<LogTable>,
    unit: Id<SearchField>,
    text: Id<SearchField>,
    prio: Id<ComboBox>,
    pause: Id<Button>,
    clear: Id<Button>,
    store: Rc<RefCell<Store>>,
    feed: Option<Feed>,
    paused: bool,
    held: Vec<Entry>,
    max_prio: u8,
    ended: Option<String>,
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
    component: Component,
    preferences: Option<Option<String>>,
    tab: Tab,
    visible: bool,
    interval: u64,
    waker: Option<Waker>,
    menu: Id<MenuBar>,
    stack: Id<SidebarStack>,
    status: Id<StatusBar>,
    summary: Option<Summary>,
    my_uid: u32,
    telemetry: Option<Telemetry>,
    mode: Mode,
    ps: ProcPage,
    rs: ResPage,
    ss: SvcPage,
    ls: LogPage,
    bus: Option<units::Handle>,

    acts_pending: Vec<Instant>,
}

fn tab_from(name: &str) -> Tab {
    TABS.iter()
        .position(|t| *t == name)
        .and_then(|i| ALL_TABS.get(i).copied())
        .unwrap_or(Tab::Processes)
}

fn bar(ui: &mut Ui, parent: impl Into<WidgetId>) -> ToolStrip {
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

fn field_text(ui: &Ui, id: Id<SearchField>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

impl Monitor {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        tab: Option<String>,
        preferences: Option<Option<String>>,
    ) -> Monitor {
        let problem = problem_line(&loaded.problems);
        let mut cfg = loaded.value;
        if let Some(t) = tab {
            cfg.monitor.tab = t;
        }
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let interval_items = [1u64, 2, 5]
            .iter()
            .map(|s| {
                MenuItem::new(
                    rot_core::fmt::count(*s as usize, "second", "seconds"),
                    format!("interval.{s}"),
                )
                .radio(1, *s == cfg.monitor.refresh_secs)
            })
            .collect::<Vec<_>>();
        let col_items: Vec<MenuItem> = COLUMNS
            .iter()
            .enumerate()
            .map(|(i, c)| MenuItem::new(*c, format!("col.{i}")).checkable(true))
            .collect();
        let menu = ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                edit: vec![
                    MenuItem::new("Copy", "copy"),
                    MenuItem::new("Select all", "select_all"),
                ],
                view: vec![
                    MenuItem::new("Processes", "tab.processes"),
                    MenuItem::new("Resources", "tab.resources"),
                    MenuItem::new("Services", "tab.services"),
                    MenuItem::new("Logs", "tab.logs"),
                    MenuItem::separator(),
                    MenuItem::submenu("Refresh interval", Menu::new(interval_items)),
                    MenuItem::submenu("Columns", Menu::new(col_items)),
                    MenuItem::new("Tree view", "tree").checkable(cfg.processes.tree),
                    MenuItem::separator(),
                    MenuItem::new("Filter", "find"),
                    MenuItem::new("Refresh now", "refresh"),
                ],
                menus: vec![
                    ("Process".to_string(), process_menu()),
                    ("Service".to_string(), service_menu()),
                ],
                ..MenuSpec::default()
            }),
            Layout::default(),
        );
        ui.update(menu, |b| {
            (0..COLUMNS.len()).fold(false, |c, i| b.set_checked(&format!("col.{i}"), true) | c)
        });
        let stack = ui.add(
            root,
            SidebarStack::new(TITLES).fixed_width(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let ps = Self::build_processes(ui, stack, &cfg);
        let rs = Self::build_resources(ui, stack);
        let ss = Self::build_services(ui, stack);
        let ls = Self::build_logs(ui, stack, &cfg);
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let tab = tab_from(&cfg.monitor.tab);
        let mut m = Monitor {
            interval: cfg.monitor.refresh_secs,
            cfg,
            component,
            preferences,
            tab,
            visible: true,
            waker: None,
            menu,
            stack,
            status,
            summary: None,
            my_uid: rot_sys::user::uid(),
            telemetry: None,
            mode: Mode::Off,
            ps,
            rs,
            ss,
            ls,
            bus: None,
            acts_pending: Vec::new(),
        };
        m.bind_keys(ui);
        if let Some(p) = problem {
            m.problem(ui, p);
        }
        m.update_summary(ui);
        m.refresh_units(ui);
        m.show_tab(ui, tab);
        m
    }

    fn build_processes(ui: &mut Ui, stack: Id<SidebarStack>, cfg: &Config) -> ProcPage {
        let p = page(ui, stack);
        let b = bar(ui, p);
        let filter = b.search(ui, "Filter processes");
        let tree = ui.add(
            b,
            Checkbox::new("Tree", cfg.processes.tree),
            Layout::default(),
        );
        const CHARS: [f32; 8] = [22.0, 8.0, 11.0, 7.0, 9.0, 11.0, 9.0, 52.0];
        let cols: Vec<Column> = COLUMNS
            .iter()
            .zip(CHARS)
            .enumerate()
            .map(|(i, (t, chars))| {
                Column::new(*t)
                    .chars(chars)
                    .sortable(true)
                    .numeric(matches!(i, 1 | 4 | 5 | 6))
                    .min_chars(if i == 7 { 15.0 } else { 5.0 })
            })
            .collect();
        let mut items = process_menu();
        items.push(MenuItem::separator());
        items.extend(proc::NICE_LEVELS.iter().map(|(label, nice)| {
            MenuItem::new(
                format!("Priority: {}", label.to_lowercase()),
                format!("proc.nice.{nice}"),
            )
        }));
        let menu = Menu::new(items);
        let sort = (4, SortDir::Desc);
        let table: Id<ProcTable> = ui.add(
            p,
            Table::new(cols, Data::new(ProcCells::default()))
                .multi(true)
                .with_sort(sort.0, sort.1)
                .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        ProcPage {
            table,
            filter,
            tree,
            sort,
            tree_on: cfg.processes.tree,
            procs: Vec::new(),
            shape: Vec::new(),
        }
    }

    fn build_resources(ui: &mut Ui, stack: Id<SidebarStack>) -> ResPage {
        let p = page(ui, stack);
        let holder = ui.add(
            p,
            Container::new(),
            Layout::scroll().gap(Space::Sm).grow(1.0),
        );
        ui.add(
            holder,
            Label::new("Waiting for the first sample").tone(Tone::Muted),
            Layout::default(),
        );
        ResPage {
            holder,
            keys: Vec::new(),
            lines: Vec::new(),
            peaks: HashMap::new(),
            history: HashMap::new(),
        }
    }

    fn build_services(ui: &mut Ui, stack: Id<SidebarStack>) -> SvcPage {
        let p = page(ui, stack);
        let b = bar(ui, p);
        let manager = ui.add(
            b,
            ComboBox::new(["System services", "User services"], Some(0)),
            Layout::default(),
        );
        let kind = ui.add(
            b,
            ComboBox::new(TYPES.iter().map(|t| t.0), Some(0)),
            Layout::default(),
        );
        let filter = b.search(ui, "Filter services");
        let note = ui.add(p, Label::new("").tone(Tone::Muted), Layout::default());
        let cols = vec![
            Column::new("Unit").chars(32.0).sortable(true),
            Column::new("Description").chars(40.0).sortable(true),
            Column::new("Load").chars(10.0).sortable(true),
            Column::new("Active").chars(10.0).sortable(true),
            Column::new("Sub").chars(11.0).sortable(true),
            Column::new("Enabled").chars(12.0).sortable(true),
        ];
        let menu = Menu::new(service_menu());
        let sort = (0, SortDir::Asc);
        let table = ui.add(
            p,
            Table::new(cols, UnitModel::default())
                .with_sort(sort.0, sort.1)
                .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        SvcPage {
            table,
            filter,
            kind,
            manager,
            note,
            units: [None, None],
            user: false,
            kind_i: 0,
            sort,
        }
    }

    fn build_logs(ui: &mut Ui, stack: Id<SidebarStack>, cfg: &Config) -> LogPage {
        let p = page(ui, stack);
        let b = bar(ui, p);
        let prio = ui.add(
            b,
            ComboBox::new(PRIORITY_CHOICES.iter().map(|p| p.0), Some(0)),
            Layout::default(),
        );
        let unit = b.search(ui, "Unit");
        let text = b.search(ui, "Search the messages");
        let pause = ui.add(b, Button::new("Pause"), Layout::default());
        let clear = ui.add(b, Button::new("Clear"), Layout::default());
        let store = Rc::new(RefCell::new(Store::new(cfg.logs.buffer)));
        let cols = vec![
            Column::new("Time").chars(18.0),
            Column::new("Priority").chars(10.0),
            Column::new("Unit").chars(21.0),
            Column::new("Message").width(ColumnWidth::Fr(1.0)),
        ];
        let table = ui.add(
            p,
            Table::new(cols, LogModel(store.clone())).multi(true),
            Layout::default().grow(1.0),
        );
        LogPage {
            table,
            unit,
            text,
            prio,
            pause,
            clear,
            store,
            feed: None,
            paused: false,
            held: Vec::new(),
            max_prio: 7,
            ended: None,
        }
    }

    fn bind_keys(&mut self, ui: &mut Ui) {
        if let Some(msg) = problem_line(&self.component.bind(ui, &self.cfg.keys)) {
            self.problem(ui, msg);
        }
    }

    fn preferences(&mut self, ui: &mut Ui, focus: Option<&str>) {
        if let Some(e) = self.component.open_preferences(ui, focus) {
            self.problem(ui, e);
        }
    }

    fn say(&mut self, ui: &mut Ui, note: impl Into<String>) {
        let t = note.into().split_whitespace().collect::<Vec<_>>().join(" ");
        ui.update(self.status, |s| s.set_message(t, Tone::Normal));
    }

    fn problem(&mut self, ui: &mut Ui, note: impl Into<String>) {
        let t = note.into();
        ui.update(self.status, |s| s.set_message(t, Tone::Urgent));
    }

    fn update_summary(&mut self, ui: &mut Ui) {
        let t = match &self.summary {
            Some(s) => res::status_text(
                s,
                (!self.ps.procs.is_empty()).then_some(self.ps.procs.len()),
            ),
            None => "No samples yet: Processes and Resources are sampled while shown".into(),
        };
        ui.update(self.status, |s| s.set_field("summary", t));
    }

    fn show_tab(&mut self, ui: &mut Ui, tab: Tab) {
        self.tab = tab;
        ui.update(self.stack, |s| s.set_value(tab.index()));
        let focus = match tab {
            Tab::Processes => Some(self.ps.table.id()),
            Tab::Resources => None,
            Tab::Services => Some(self.ss.table.id()),
            Tab::Logs => Some(self.ls.table.id()),
        };
        if focus.is_some() {
            ui.set_focus(focus);
        }
        self.sync_runtime(ui);
    }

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
            self.telemetry = Some(Telemetry::new(
                w.clone(),
                Duration::from_secs(self.interval),
                self.cfg.processes.pss,
            ));
        }
        if mode != self.mode {
            self.mode = mode;
            if let Some(t) = &mut self.telemetry {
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
        match Feed::start(w.clone(), l.initial_lines.min(l.buffer), l.buffer) {
            Ok(f) => self.ls.feed = Some(f),
            Err(e) => self.ls.ended = Some(e),
        }
    }

    fn refresh_procs(&mut self, ui: &mut Ui) {
        let table = self.ps.table;
        let query = field_text(ui, self.ps.filter);
        let (o, marks) = procview::order(&self.ps.procs, &query, self.ps.sort, self.ps.tree_on);
        let shp = procview::shape(&o);
        let map: HashMap<u64, Proc> = self
            .ps
            .procs
            .iter()
            .map(|p| (p.pid as u64, p.clone()))
            .collect();
        let marks_same = ui
            .get(table)
            .is_some_and(|t| t.model().cells().marks == marks);
        if shp == self.ps.shape && marks_same {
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
            if let Some(t) = ui.get_mut(table) {
                t.update(|td| procview::fill(td, &o, map, marks));
            }
            self.ps.shape = shp;
        }
        self.report_visible(ui);
    }

    fn report_visible(&mut self, ui: &Ui) {
        let Some(t) = &mut self.telemetry else { return };
        if !self.cfg.processes.pss {
            return;
        }
        if let Some(tab) = ui.get(self.ps.table) {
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
        let Some(t) = ui.get(self.ps.table) else {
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
        let own: Vec<(u32, u64)> = sel
            .iter()
            .filter(|(p, ..)| plan.send.contains(p))
            .map(|(p, _, _, s)| (*p, *s))
            .collect();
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
            )
            .destructive();
            for (pid, _, name, _) in sel.iter().filter(|(p, ..)| plan.send.contains(p)).take(8) {
                spec = spec.change(format!("Kill {name} (pid {pid})"));
            }
            if plan.send.len() > 8 {
                spec = spec.change(format!("... and {} more", plan.send.len() - 8));
            }
            if let Some(s) = &plan.sudo {
                spec = spec.change(format!("Not yours, needs privileges: {s}"));
            }
            ui.open_dialog_tagged(
                spec.spec(),
                Pending::Kill {
                    own,
                    sudo: plan.sudo,
                },
            );
            return;
        }
        self.deliver(ui, &own, sig);
        if plan.sudo.is_some() {
            self.explain_sudo(ui, plan.sudo);
        }
    }

    fn details(&mut self, ui: &mut Ui) {
        let Some(p) = self.selected_proc(ui) else {
            self.say(ui, "Select a process first.");
            return;
        };
        let rows = vec![
            ("Name", p.name.to_string()),
            ("Process ID", p.pid.to_string()),
            ("Parent ID", p.ppid.to_string()),
            ("User", format!("{} ({})", p.user, p.uid)),
            ("State", p.state.to_string()),
            ("CPU", format!("{:.1}%", p.cpu)),
            ("Memory", rot_core::fmt::kib(p.mem_kb)),
            ("Threads", p.threads.to_string()),
            ("Command", p.cmdline.to_string()),
        ];
        let body: rot_ui::BodyBuilder = Box::new(move |ui, body| {
            for (k, v) in rows {
                ui.add(
                    body,
                    Label::new(format!("{k}: {v}")).wrap(true),
                    Layout::default(),
                );
            }
        });
        ui.open_dialog(
            DialogSpec::new(format!("{} details", p.name), DialogBody::Custom(body)).button(
                DialogButton::new(MESSAGE_CANCEL, "Close", ButtonRole::Primary),
            ),
        );
    }

    fn selected_proc(&self, ui: &Ui) -> Option<Proc> {
        let t = ui.get(self.ps.table)?;
        let key = *t.selected_keys().first()?;
        t.model().cells().map.get(&key).cloned()
    }

    fn renice(&mut self, ui: &mut Ui, nice: i32) {
        let sel = self.selected_procs(ui);
        if sel.is_empty() {
            self.say(ui, "Select a process first.");
            return;
        }
        let failed: Vec<String> = sel
            .iter()
            .filter_map(|(pid, _, _, start)| {
                proc::set_priority(*pid, *start, nice)
                    .err()
                    .map(|e| format!("{pid}: {e}"))
            })
            .collect();
        if failed.is_empty() {
            self.say(
                ui,
                format!("Priority set to {nice} for {} process(es).", sel.len()),
            );
        } else {
            self.problem(ui, format!("Priority failed: {}", failed.join("; ")));
        }
        if let Some(t) = &mut self.telemetry {
            t.now();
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
            self.problem(
                ui,
                format!("SIG{} failed: {}", sig.name(), failed.join("; ")),
            );
        }
        if let Some(t) = &mut self.telemetry {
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
        ui.open_dialog_tagged(spec.spec(), Pending::Copy(cmd));
    }

    fn set_tree(&mut self, ui: &mut Ui, on: bool) {
        self.ps.tree_on = on;
        ui.update(self.menu, |b| b.set_checked("tree", on));
        ui.update(self.ps.tree, |c| c.set_value(on));
        self.refresh_procs(ui);
    }

    fn show_resources(&mut self, ui: &mut Ui, r: &Resources) {
        let rows = res::resource_rows(r, &mut self.rs.peaks);
        let keys: Vec<String> = rows.iter().map(|x| x.key.clone()).collect();

        self.rs.history.retain(|k, _| keys.contains(k));
        for row in &rows {
            if let Some(f) = row.frac {
                let h = self.rs.history.entry(row.key.clone()).or_default();
                if h.len() == HISTORY {
                    h.pop_front();
                }
                h.push_back(f);
            }
        }
        if keys != self.rs.keys {
            let holder = self.rs.holder;
            for c in ui.children(holder).to_vec() {
                ui.remove(c);
            }
            self.rs.lines = rows
                .iter()
                .map(|row| Self::add_line(ui, holder, row, self.rs.history.get(&row.key)))
                .collect();
            self.rs.keys = keys;
            return;
        }
        for (line, row) in self.rs.lines.iter().zip(&rows) {
            if let (Some(id), Some(f)) = (line.meter, row.frac) {
                let v = row.value.clone();
                ui.update(id, |m| m.set_value(f) | m.set_value_text(v));
                if let Some(s) = line.spark {
                    ui.update(s, |s| s.push(f));
                }
            }
            if let Some(id) = line.value {
                let v = row.value.clone();
                ui.update(id, |l| l.set_text(v));
            }
        }
    }

    fn add_line(
        ui: &mut Ui,
        holder: Id<Container>,
        row: &RRow,
        history: Option<&VecDeque<f32>>,
    ) -> ResLine {
        let none = ResLine {
            meter: None,
            spark: None,
            value: None,
        };
        if row.head {
            ui.add(holder, Separator::horizontal(), Layout::default());
            ui.add(
                holder,
                Label::new(row.name.clone()).tone(Tone::Muted),
                Layout::default(),
            );
            return none;
        }
        let line = bar(ui, holder);
        match row.frac {
            Some(f) => {
                let mut lm = LevelMeter::new(row.name.clone());
                lm.set_value(f);
                lm.set_value_text(row.value.clone());
                let meter = ui.add(line, lm, Layout::default().grow(1.0));
                let mut sp = Sparkline::new(HISTORY)
                    .range(0.0, 1.0)
                    .name(row.name.clone());
                for v in history.into_iter().flatten() {
                    sp.push(*v);
                }
                let m = ui.theme().metrics;
                let spark = ui.add(line, sp, Layout::default().width(m.form_label_w));
                ResLine {
                    meter: Some(meter),
                    spark: Some(spark),
                    value: None,
                }
            }
            None => {
                let m = ui.theme().metrics;
                ui.add(
                    line,
                    Label::new(row.name.clone()),
                    Layout::default().width(m.form_label_w),
                );
                let value = ui.add(
                    line,
                    Label::new(row.value.clone()),
                    Layout::default().grow(1.0),
                );
                ResLine {
                    value: Some(value),
                    ..none
                }
            }
        }
    }

    fn visible_units(&self, ui: &Ui) -> Vec<(Unit, Vec<std::ops::Range<usize>>)> {
        let s = &self.ss;
        let Some(Some(Some(all))) = s.units.get(usize::from(s.user)) else {
            return Vec::new();
        };
        let suffix = TYPES.get(s.kind_i).or(TYPES.first()).and_then(|t| t.1);
        let query = field_text(ui, s.filter);
        let scoped: Vec<&Unit> = all
            .iter()
            .filter(|u| suffix.is_none_or(|x| u.name.ends_with(x)))
            .collect();
        let mut finder = Finder::new();
        for u in &scoped {
            finder.add([
                (Field::Title, u.name.as_str()),
                (Field::Description, u.description.as_str()),
            ]);
        }
        let mut v: Vec<(Unit, Vec<std::ops::Range<usize>>)> = finder
            .run(&query)
            .into_iter()
            .filter_map(|f| Some(((*scoped.get(f.item)?).clone(), f.marks)))
            .collect();
        let (col, dir) = s.sort;
        v.sort_by(|(a, _), (b, _)| {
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
        let rows = self.visible_units(ui);
        let text = match self
            .ss
            .units
            .get(usize::from(self.ss.user))
            .and_then(Option::as_ref)
        {
            None => "Connecting to systemd...".to_string(),
            Some(None) => format!(
                "The systemd {} manager is not available.",
                if self.ss.user { "user" } else { "system" }
            ),
            Some(Some(_)) => String::new(),
        };
        ui.update(self.ss.note, |l| l.set_text(text));
        if let Some(t) = ui.get_mut(self.ss.table) {
            t.update(|m| m.0 = rows);
        }
        self.update_unit_menu(ui);
    }

    fn selected_unit(&self, ui: &Ui) -> Option<Unit> {
        let t = ui.get(self.ss.table)?;
        let key = t.cursor_key()?;
        t.model()
            .0
            .iter()
            .find(|(u, _)| key_of(&u.name) == key)
            .map(|(u, _)| u.clone())
    }

    fn update_unit_menu(&mut self, ui: &mut Ui) {
        let u = self.selected_unit(ui);
        let Some(t) = ui.get_mut_quiet(self.ss.table) else {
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
            ui.open_dialog_tagged(
                spec.spec(),
                Pending::Unit {
                    user,
                    name: u.name,
                    action,
                },
            );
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
            None => self.problem(ui, "The D-Bus worker is not running."),
        }
    }

    fn scroll_logs_to_end(&self, ui: &mut Ui) {
        let n = self.ls.store.borrow().len();
        ui.update(self.ls.table, |t| {
            let a = t.refresh();
            let b = n > 0 && t.scroll_to_row(n - 1);
            a | b
        });
    }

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
        let follow = ui
            .get(self.ls.table)
            .is_none_or(|t| t.visible_window().end >= self.ls.store.borrow().len());
        {
            let mut s = self.ls.store.borrow_mut();
            for e in new {
                s.push(e);
            }
        }
        let n = self.ls.store.borrow().len();
        ui.update(self.ls.table, |t| {
            let a = t.refresh();
            let b = follow && n > 0 && t.scroll_to_row(n - 1);
            a | b
        });
    }

    fn apply_log_filter(&mut self, ui: &mut Ui) {
        let unit = field_text(ui, self.ls.unit);
        let text = field_text(ui, self.ls.text);
        let f = Filter::new(self.ls.max_prio, &unit, &text);
        self.ls.store.borrow_mut().set_filter(f);
        self.scroll_logs_to_end(ui);
        let (shown, total) = {
            let s = self.ls.store.borrow();
            (s.len(), s.total())
        };
        self.say(ui, format!("{shown} of {total} log entries shown."));
    }

    fn toggle_pause(&mut self, ui: &mut Ui) {
        self.ls.paused = !self.ls.paused;
        let label = if self.ls.paused { "Resume" } else { "Pause" };
        ui.update(self.ls.pause, |b| b.set_label(label));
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
    }

    fn clear_log(&mut self, ui: &mut Ui) {
        self.ls.store.borrow_mut().clear();
        self.ls.held.clear();
        self.scroll_logs_to_end(ui);
    }

    fn copy_selection(&mut self, ui: &mut Ui) {
        let text = match self.tab {
            Tab::Logs => {
                let Some(t) = ui.get(self.ls.table) else {
                    return;
                };
                let mut keys = t.selected_keys();
                keys.sort_unstable();
                let s = self.ls.store.borrow();
                keys.iter()
                    .filter_map(|k| s.entry(*k).map(log_line))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Tab::Processes => {
                let Some(t) = ui.get(self.ps.table) else {
                    return;
                };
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
            Tab::Services => self.selected_unit(ui).map(|u| u.name).unwrap_or_default(),
            Tab::Resources => self
                .summary
                .as_ref()
                .map(|s| res::status_text(s, None))
                .unwrap_or_default(),
        };
        if text.is_empty() {
            return;
        }
        let lines = text.lines().count();
        ui.set_clipboard(text);
        self.say(ui, format!("Copied {lines} line(s) to the clipboard."));
    }

    fn select_all(&mut self, ui: &mut Ui) {
        let all = |n: usize, key: &dyn Fn(usize) -> u64| (0..n).map(key).collect::<Vec<u64>>();
        match self.tab {
            Tab::Processes => {
                ui.update(self.ps.table, |t| {
                    let m = t.model();
                    let keys = all(m.len(), &|r| m.key(r));
                    t.select_keys(&keys)
                });
            }
            Tab::Logs => {
                ui.update(self.ls.table, |t| {
                    let m = t.model();
                    let keys = all(m.len(), &|r| m.key(r));
                    t.select_keys(&keys)
                });
            }
            _ => {}
        }
    }

    fn tick(&mut self, ui: &mut Ui, t: Tick) {
        if self.mode == Mode::Off {
            return;
        }
        match t {
            Tick::Processes { procs, summary } => {
                self.summary = Some(summary);
                if self.mode == Mode::Processes {
                    let old = std::mem::replace(&mut self.ps.procs, procs);
                    if let Some(t) = &mut self.telemetry {
                        t.recycle_procs(old);
                    }
                    self.refresh_procs(ui);
                }
            }
            Tick::Resources(r) => {
                if self.mode == Mode::Resources {
                    self.summary = Some(r.summary.clone());
                    self.show_resources(ui, &r);
                    if let Some(t) = &mut self.telemetry {
                        t.recycle_resources(r);
                    }
                }
            }
        }
        self.update_summary(ui);
    }

    fn unit_update(&mut self, ui: &mut Ui, u: units::Update) {
        match u {
            units::Update::Units { user, units } => {
                if let Some(slot) = self.ss.units.get_mut(usize::from(user)) {
                    *slot = Some(units);
                }
                if user == self.ss.user {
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
                    Err(e) => self.problem(ui, format!("Cannot {} {name}: {e}", action.verb())),
                }
                self.sync_runtime(ui);
            }
        }
    }

    fn set_interval(&mut self, ui: &mut Ui, secs: u64) {
        self.interval = secs;
        if let Some(t) = &mut self.telemetry {
            t.set_interval(Duration::from_secs(secs));
        }
        ui.update(self.menu, |b| {
            [1, 2, 5].into_iter().fold(false, |c, s| {
                b.set_checked(&format!("interval.{s}"), s == secs) | c
            })
        });
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" | "close" => ui.quit(),
            "refresh" => {
                if let Some(t) = &mut self.telemetry {
                    t.now();
                }
            }
            "find" => {
                let id = match self.tab {
                    Tab::Processes => Some(self.ps.filter.id()),
                    Tab::Services => Some(self.ss.filter.id()),
                    Tab::Logs => Some(self.ls.text.id()),
                    Tab::Resources => None,
                };
                if id.is_some() {
                    ui.set_focus(id);
                }
            }
            "copy" => self.copy_selection(ui),
            "select_all" => self.select_all(ui),
            "preferences" => self.preferences(ui, None),
            c if self.component.handle_help(
                ui,
                self.menu,
                &rot_ui::about!("Monitor", "utilities-system-monitor"),
                c,
            ) => {}
            "tree" => {
                let on = ui
                    .get(self.menu)
                    .and_then(|m| m.is_checked("tree"))
                    .unwrap_or(false);
                self.set_tree(ui, on);
            }
            "proc.details" => self.details(ui),
            "proc.term" => self.signal(ui, Sig::Term),
            "proc.kill" => self.signal(ui, Sig::Kill),
            "proc.stop" => self.signal(ui, Sig::Stop),
            "proc.cont" => self.signal(ui, Sig::Cont),
            _ if c
                .strip_prefix("proc.nice.")
                .and_then(|n| n.parse::<i32>().ok())
                .is_some() =>
            {
                if let Some(n) = c.strip_prefix("proc.nice.").and_then(|n| n.parse().ok()) {
                    self.renice(ui, n);
                }
            }
            "unit.start" => self.unit_action(ui, Action::Start),
            "unit.stop" => self.unit_action(ui, Action::Stop),
            "unit.restart" => self.unit_action(ui, Action::Restart),
            "unit.enable" => self.unit_action(ui, Action::Enable),
            "unit.disable" => self.unit_action(ui, Action::Disable),
            _ => {
                if let Some(tab) = c
                    .strip_prefix("tab.")
                    .and_then(|n| TABS.iter().position(|t| *t == n))
                    .and_then(|i| ALL_TABS.get(i).copied())
                {
                    self.show_tab(ui, tab);
                } else if let Some(n) = c.strip_prefix("interval.").and_then(|n| n.parse().ok()) {
                    self.set_interval(ui, n);
                } else if let Some(i) = c.strip_prefix("col.").and_then(|n| n.parse::<usize>().ok())
                {
                    let on = ui
                        .get(self.menu)
                        .and_then(|m| m.is_checked(c))
                        .unwrap_or(true);
                    ui.update(self.ps.table, |t| t.set_column_visible(i, on));
                }
            }
        }
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        let Some(p) = ui.take_dialog_tag::<Pending>(id) else {
            return;
        };
        if !r.is(MESSAGE_CONFIRM) {
            return;
        }
        match p {
            Pending::Copy(cmd) => {
                ui.set_clipboard(cmd);
                self.say(ui, "Copied the command to the clipboard.");
            }
            Pending::Kill { own, sudo } => {
                self.deliver(ui, &own, Sig::Kill);
                self.explain_sudo(ui, sudo);
            }
            Pending::Unit { user, name, action } => self.run_unit(ui, user, &name, action),
        }
    }

    fn sort(&mut self, ui: &mut Ui, w: WidgetId, col: usize, dir: SortDir) {
        if w == self.ps.table {
            self.ps.sort = (col, dir);
            ui.update(self.ps.table, |t| t.set_sort(Some((col, dir))));
            self.refresh_procs(ui);
        } else if w == self.ss.table {
            self.ss.sort = (col, dir);
            ui.update(self.ss.table, |t| t.set_sort(Some((col, dir))));
            self.refresh_units(ui);
        }
    }

    fn reload_config(&mut self, ui: &mut Ui, texts: &LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
        let new = self.cfg.clone();
        if new.monitor.refresh_secs != old.monitor.refresh_secs {
            self.set_interval(ui, new.monitor.refresh_secs);
        }
        if new.processes.tree != old.processes.tree {
            self.set_tree(ui, new.processes.tree);
        }
        if new.processes.pss != old.processes.pss
            && let Some(t) = &mut self.telemetry
        {
            t.set_pss(new.processes.pss);
            t.now();
        }
        if new.logs.buffer != old.logs.buffer {
            self.resize_logs(ui, new.logs.buffer);
        }
    }

    fn resize_logs(&mut self, ui: &mut Ui, cap: usize) {
        self.ls.store.borrow_mut().set_cap(cap);
        if let Some(f) = &self.ls.feed {
            f.set_cap(cap);
        }
        let over = self.ls.held.len().saturating_sub(cap);
        self.ls.held.drain(..over);
        self.ls.held.shrink_to(cap);
        ui.update(self.ls.table, |t| t.refresh());
    }
}

impl App for Monitor {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        self.sync_runtime(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Sampled>() {
            Ok(s) => {
                if let Some(t) = self.telemetry.as_mut().and_then(|t| t.sampled(*s)) {
                    self.tick(ui, t);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Due>() {
            Ok(d) => {
                if let Some(t) = &mut self.telemetry {
                    t.due(*d);
                }
                return;
            }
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
        let msg = match msg.downcast::<journal::Ended>() {
            Ok(e) => {
                self.ls.feed = None;
                self.ls.ended = Some(e.0.clone());
                self.problem(ui, e.0);
                return;
            }
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            if f.job == telemetry::JOB
                && let Some(t) = &mut self.telemetry
            {
                t.failed();
            }
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if self.component.owns(&texts) {
            self.reload_config(ui, &texts);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => ui.quit(),
            Event::Visible(v) => {
                self.visible = v;
                self.sync_runtime(ui);
            }
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::SelectionChanged(w, i) => {
                if w == self.stack {
                    if let Some(t) = ALL_TABS.get(i) {
                        self.show_tab(ui, *t);
                    }
                } else if w == self.ss.kind {
                    self.ss.kind_i = i;
                    self.refresh_units(ui);
                } else if w == self.ss.manager {
                    self.ss.user = i == 1;
                    self.refresh_units(ui);
                } else if w == self.ls.prio {
                    self.ls.max_prio = PRIORITY_CHOICES.get(i).map_or(7, |p| p.1);
                    self.apply_log_filter(ui);
                }
            }
            Event::RowSelected(w, _) => {
                if w == self.ss.table {
                    self.update_unit_menu(ui);
                } else if w == self.ps.table {
                    self.report_visible(ui);
                }
            }
            Event::SortRequested(w, c, d) => self.sort(ui, w, c, d),
            Event::Toggled(w, on) if w == self.ps.tree => self.set_tree(ui, on),
            Event::Changed(w) => {
                if w == self.ps.filter {
                    self.refresh_procs(ui);
                } else if w == self.ss.filter {
                    self.refresh_units(ui);
                } else if w == self.ls.unit || w == self.ls.text {
                    self.apply_log_filter(ui);
                }
            }
            Event::Clicked(w) if w == self.ls.pause => self.toggle_pause(ui),
            Event::Clicked(w) if w == self.ls.clear => self.clear_log(ui),
            _ => {}
        }
    }
}
