use crate::cmd::Command;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use rot_core::config::{LayerTexts, Loaded as ConfigLoaded};
use rot_core::locale::{self, CivilDate, DateStyle, Weekday};
use rot_core::service;
use rot_core::watch;
use rot_ui::StatusReport;
use rot_ui::standard::{Component, problem_line};
use rot_ui::standard::{Configured, Standard};
use rot_ui::{
    Align, App, ButtonRole, Canvas, Cell, Checkbox, ColorButton, Column, ComboBox, Container,
    DateEdit, DateGrid, DayItem, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec,
    Event, FILE_OK, Field, FileDialog, Finder, Id, JobFailed, Label, Layout, MESSAGE_CONFIRM,
    MenuBar, MenuItem, MenuSpec, Message, MessageDialog, Metrics, Rgba, SearchField, Separator,
    Space, SplitPane, StatusBar, Table, TableModel, TextInput, Tone, ToolItem, Toolbar, Ui, Waker,
    WidgetId,
};

use crate::Start;
use crate::caldav::{self, Account, Report};
use crate::config::Config;
use crate::editor::{self, Out};
use crate::model::{
    Form, Item, Occ, Status, item_occurrences, local_tzid, midnight, new_uid, plus_days,
};
use crate::store::{self, Calendar as Cal};
use crate::tasks::{self, PRIORITIES, Task, TaskForm};
use crate::timegrid::{self, ACT_DONE, Action, Data, Entry, TimeGrid, first_of_week};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Day,
    Week,
    Month,
    Year,
    Agenda,
    Tasks,
}

const VIEWS: [(View, &str, &str); 6] = [
    (View::Day, "day", "Day"),
    (View::Week, "week", "Week"),
    (View::Month, "month", "Month"),
    (View::Year, "year", "Year"),
    (View::Agenda, "agenda", "Agenda"),
    (View::Tasks, "tasks", "Tasks"),
];

impl View {
    fn named(n: &str) -> View {
        VIEWS
            .iter()
            .find(|(_, k, _)| *k == n)
            .map_or(View::Month, |(v, _, _)| *v)
    }
}

struct Tick;
struct StoreChanged;
struct SyncTick;
struct SyncDone(Result<Report, String>);
struct FeedFetched(Result<std::path::PathBuf, String>);
struct RemindersUnit(Result<(), String>);

struct StoreLoaded {
    generation: u64,
    result: Result<store::Loaded, String>,
}

#[derive(Clone, Debug)]
enum Target {
    New,
    Event {
        cal: usize,
        item: usize,
        rid: Option<DateTime>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    This,
    Following,
    All,
}

const SCOPE_THIS: u32 = 1;
const SCOPE_FOLLOWING: u32 = 2;
const SCOPE_ALL: u32 = 3;
const CAL_SAVE: u32 = 1;
const CAL_DELETE: u32 = 2;

enum Pending {
    Edit {
        out: Out,
        target: Target,
    },
    Scope {
        target: Target,
        form: Option<Box<Form>>,
    },
    Confirm(Target),
    Calendar(Option<usize>),
    DeleteCalendar(usize),
    Goto,
    Import(Vec<Item>),
    Task(Option<(usize, usize)>),
    AddAccount,
    RemoveAccount,
    DeleteTask(usize, usize),
}

#[derive(Clone)]
struct Change {
    cal: usize,
    before: Option<Item>,
    after: Option<Item>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Import,
    Export,
}

type TitleMarks = (String, Vec<std::ops::Range<usize>>);

struct AgendaRow {
    key: u64,
    date: String,
    time: String,
    title: String,
    calendar: String,
    place: String,
    tone: Tone,
    marks: Vec<std::ops::Range<usize>>,
}

#[derive(Default)]
struct AgendaModel {
    rows: Vec<AgendaRow>,
}

impl TableModel for AgendaModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(&r.date),
            1 => Cell::text(&r.time),
            2 => Cell::text(&r.title).bold(true).marks(r.marks.clone()),
            3 => Cell::text(&r.calendar),
            _ => Cell::text(&r.place),
        };
        if r.tone == Tone::Muted { c.muted() } else { c }
    }
}

struct TaskRow {
    key: u64,
    done: bool,
    title: String,
    due: String,
    priority: &'static str,
    calendar: String,
}

#[derive(Default)]
struct TaskModel {
    rows: Vec<TaskRow>,
}

impl TableModel for TaskModel {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(if r.done { "\u{2713}" } else { "" }),
            1 => Cell::text(&r.title).bold(!r.done),
            2 => Cell::text(&r.due),
            3 => Cell::text(r.priority),
            _ => Cell::text(&r.calendar),
        };
        if r.done { c.muted() } else { c }
    }
}

struct CalRow {
    check: Id<Checkbox>,
    color: Id<ColorButton>,
}

pub struct Calendar {
    cfg: Config,
    component: Component,
    menu: Id<MenuBar>,
    tokens: rot_ui::Tokens,
    local: TimeZone,
    cals: Vec<Cal>,
    view: View,
    before_search: View,
    selected: Date,
    occs: Vec<Occ>,
    search: String,
    active: usize,
    waker: Option<Waker>,
    file: Option<(DialogId, FileKind)>,
    start: Option<Start>,
    toolbar: Id<Toolbar>,
    toolbar_view: rot_ui::ToolbarView,
    history: rot_core::undo::Undo<Vec<Change>>,
    pending: Vec<Change>,
    marks: BTreeMap<(usize, usize), TitleMarks>,
    title: Id<Label>,
    search_field: Id<SearchField>,
    mini: Id<DateGrid>,
    cal_box: Id<Container>,
    rows: Vec<CalRow>,
    month: Id<DateGrid>,
    grid: Id<Canvas<TimeGrid>>,
    year_box: Id<Container>,
    years: Vec<Id<DateGrid>>,
    agenda: Id<Table<AgendaModel>>,
    tasks: Id<Table<TaskModel>>,
    task_list: Vec<Task>,
    status: Id<StatusBar>,
    problems: usize,
    load_gen: u64,
    accounts: Vec<Account>,
    syncing: bool,
    watcher: Option<watch::Guard>,
    watched: Vec<PathBuf>,
}

fn cd(d: Date) -> CivilDate {
    CivilDate::from(d)
}

fn jd(c: CivilDate) -> Date {
    Date::from(c)
}

fn today() -> Date {
    jd(CivilDate::today())
}

fn tone_of(o: &Occ, cal: usize) -> Tone {
    if o.status == Status::Confirmed {
        timegrid::tone_of(cal)
    } else {
        Tone::Muted
    }
}

fn day_text(d: Date) -> String {
    locale::format_date(cd(d), DateStyle::Long)
}

fn time_text(dt: DateTime) -> String {
    locale::format_time(dt.hour().unsigned_abs(), dt.minute().unsigned_abs(), None)
}

fn occ_time(o: &Occ) -> String {
    if o.all_day {
        "All day".into()
    } else if o.end > o.start {
        format!("{} \u{2013} {}", time_text(o.start), time_text(o.end))
    } else {
        time_text(o.start)
    }
}

const ABOUT: rot_ui::About = rot_ui::about!("Calendar", "org.rot.Calendar");

fn menu_bar(toolbar: bool) -> MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        file: vec![
            MenuItem::new("New event\u{2026}", Command::NewEvent),
            MenuItem::new("New task\u{2026}", Command::NewTask),
            MenuItem::submenu(
                "Calendars",
                rot_ui::Menu::new(vec![
                    MenuItem::new("New calendar\u{2026}", Command::NewCalendar),
                    MenuItem::new("Edit calendar\u{2026}", Command::EditCalendar),
                    MenuItem::new("Delete calendar\u{2026}", Command::DeleteCalendar),
                ]),
            ),
            MenuItem::separator(),
            MenuItem::new("Import\u{2026}", Command::Import),
            MenuItem::new("Export\u{2026}", Command::Export),
            MenuItem::separator(),
            MenuItem::new("Sync now", Command::Sync),
            MenuItem::new("Add CalDAV account\u{2026}", Command::AddAccount),
            MenuItem::new("Remove CalDAV account\u{2026}", Command::RemoveAccount),
        ],
        edit: vec![
            MenuItem::new("Undo", Command::Undo),
            MenuItem::new("Redo", Command::Redo),
            MenuItem::separator(),
            MenuItem::new("Edit event\u{2026}", Command::Edit),
            MenuItem::new("Delete event\u{2026}", Command::Delete),
            MenuItem::new("Complete or reopen task", Command::ToggleTask),
            MenuItem::separator(),
            MenuItem::new("Find", Command::Find),
        ],
        view: vec![
            MenuItem::new("Day", Command::ViewDay),
            MenuItem::new("Week", Command::ViewWeek),
            MenuItem::new("Month", Command::ViewMonth),
            MenuItem::new("Year", Command::ViewYear),
            MenuItem::new("Agenda", Command::ViewAgenda),
            MenuItem::new("Tasks", Command::ViewTasks),
            MenuItem::separator(),
            MenuItem::new("Refresh", Command::Refresh),
        ],
        menus: vec![(
            "Go".to_owned(),
            vec![
                MenuItem::new("Today", Command::Today),
                MenuItem::new("Go to date\u{2026}", Command::Goto),
                MenuItem::separator(),
                MenuItem::new("Next", Command::Next),
                MenuItem::new("Previous", Command::Previous),
            ],
        )],
        toolbar: Some(toolbar),
        ..MenuSpec::default()
    })
}

fn toolbar_items(view: View) -> Vec<ToolItem> {
    let mut v = vec![
        ToolItem::new(Command::Today, "Today").tooltip("Go to today"),
        ToolItem::new(Command::Previous, "Previous")
            .icon("go-previous")
            .tooltip("Previous period"),
        ToolItem::new(Command::Next, "Next")
            .icon("go-next")
            .tooltip("Next period"),
        ToolItem::separator(),
    ];
    for (k, name, label) in VIEWS {
        v.push(ToolItem::new(format!("view.{name}"), label).toggle(k == view));
    }
    v.push(ToolItem::separator());
    v.push(
        ToolItem::new(Command::NewEvent, "New event")
            .icon("list-add")
            .tooltip("New event"),
    );
    v
}

impl Calendar {
    pub fn build(
        ui: &mut Ui,
        loaded: ConfigLoaded<Config>,
        component: Component,
        start: Start,
    ) -> Calendar {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let tokens = rot_ui::theme::load_tokens_or_builtin();
        let m = ui.theme().metrics;
        let view = View::named(&cfg.calendar.view);
        let first = cfg.first_weekday();
        let now = today();
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let toolbar_view = rot_ui::ToolbarView::load("calendar");
        let menu = ui.add(root, menu_bar(toolbar_view.shown()), Layout::default());
        let toolbar = ui.add(root, Toolbar::new(toolbar_items(view)), Layout::default());
        toolbar_view.apply(ui, toolbar);
        let bar = ui.add(
            root,
            Container::new(),
            Layout::row().gap(Space::Md).pad_xy(Space::Md, Space::Xs),
        );
        let title = ui.add(
            bar,
            Label::new("").tone(Tone::Normal),
            Layout::default().grow(1.0),
        );
        let search_field = ui.add(
            bar,
            SearchField::new().placeholder("Search events..."),
            Layout::default().width(m.search_w),
        );
        ui.add(root, Separator::horizontal(), Layout::default());
        let split = ui.add(root, SplitPane::side(&m), Layout::default().grow(1.0));
        let side = ui.add(
            split,
            Container::new(),
            Layout::column().gap(Space::Md).pad(Space::Sm),
        );
        let mini = ui.add(
            side,
            DateGrid::new(now.year().into(), now.month().unsigned_abs())
                .compact(true)
                .header(true)
                .week_numbers(cfg.calendar.week_numbers)
                .first_weekday(first),
            Layout::default(),
        );
        ui.add(side, Label::new("Calendars"), Layout::default());
        let cal_box = ui.add(
            side,
            Container::new(),
            Layout::column().gap(Space::Xs).align(Align::Stretch),
        );
        let views = ui.add(
            split,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let month = ui.add(
            views,
            DateGrid::new(now.year().into(), now.month().unsigned_abs())
                .header(true)
                .week_numbers(cfg.calendar.week_numbers)
                .first_weekday(first),
            Layout::default().grow(1.0),
        );
        let grid = ui.add(
            views,
            Canvas::new(TimeGrid::new(now)).focusable(true),
            Layout::default().grow(1.0),
        );
        let year_scroll = ui.add(views, Container::new(), Layout::scroll());
        let year_box = ui.add(
            year_scroll,
            Container::new(),
            Layout::grid(3).gap(Space::Md).pad(Space::Md),
        );
        let mut years = Vec::new();
        for mo in 1..=12u8 {
            years.push(
                ui.add(
                    year_box,
                    DateGrid::new(now.year().into(), mo)
                        .compact(true)
                        .header(true)
                        .first_weekday(first),
                    Layout::default().grow(1.0),
                ),
            );
        }
        let agenda = ui.add(
            views,
            Table::new(
                vec![
                    Column::new("Date").chars(22.0),
                    Column::new("Time").chars(16.0),
                    Column::new("Event").chars(36.0),
                    Column::new("Calendar").chars(16.0),
                    Column::new("Where").chars(24.0),
                ],
                AgendaModel::default(),
            ),
            Layout::default().grow(1.0),
        );
        let tasks = ui.add(
            views,
            Table::new(
                vec![
                    Column::new("Done").chars(6.0),
                    Column::new("Task").chars(40.0),
                    Column::new("Due").chars(22.0),
                    Column::new("Priority").chars(10.0),
                    Column::new("Calendar").chars(16.0),
                ],
                TaskModel::default(),
            ),
            Layout::default().grow(1.0),
        );
        let status = ui.add(root, StatusBar::new(), Layout::default());
        ui.accept_drops(root, &["text/uri-list"]);
        let _ = year_scroll;
        let mut app = Calendar {
            cfg,
            component,
            menu,
            tokens,
            local: locale::system_zone(),
            cals: Vec::new(),
            view,
            before_search: view,
            selected: start.date.unwrap_or(now),
            occs: Vec::new(),
            search: String::new(),
            active: 0,
            waker: None,
            file: None,
            start: Some(start),
            toolbar,
            toolbar_view,
            history: rot_core::undo::Undo::default(),
            pending: Vec::new(),
            marks: BTreeMap::new(),
            title,
            search_field,
            mini,
            cal_box,
            rows: Vec::new(),
            month,
            grid,
            year_box,
            years,
            agenda,
            tasks,
            task_list: Vec::new(),
            status,
            problems: 0,
            load_gen: 0,
            accounts: caldav::load_accounts(),
            syncing: false,
            watcher: None,
            watched: Vec::new(),
        };
        app.bind_keys(ui);
        if let Some(p) = problem {
            app.problem(ui, p);
        }
        app.build_sidebar(ui);
        app.refresh(ui);
        app
    }

    fn first(&self) -> Weekday {
        self.cfg.first_weekday()
    }

    fn apply_reminders(&mut self, ui: &mut Ui) {
        let Some(w) = &self.waker else { return };
        let on = self.cfg.calendar.reminders;
        let started = w.spawn_job("calendar-reminders", move || {
            RemindersUnit(service::set_enabled(
                service::Manager::User,
                "rot-calendar-reminders.service",
                on,
            ))
        });
        if let Err(e) = started {
            self.problem(ui, format!("Cannot start a worker thread: {e}"));
        }
    }

    fn reload(&mut self, ui: &mut Ui) {
        let Some(w) = &self.waker else { return };
        self.load_gen += 1;
        let generation = self.load_gen;
        let tokens = self.tokens.clone();
        let started = w.spawn_job("calendar-load", move || StoreLoaded {
            generation,
            result: store::load(&tokens).map_err(|e| format!("{e:#}")),
        });
        if let Err(e) = started {
            self.problem(ui, format!("Cannot start a worker thread: {e}"));
        }
    }

    fn loaded(&mut self, ui: &mut Ui, l: StoreLoaded) {
        if l.generation != self.load_gen {
            return;
        }
        match l.result {
            Ok(l) => {
                self.problems = l.problems.len();
                if let Some(p) = l.problems.first() {
                    let more = l.problems.len().saturating_sub(1);
                    let t = if more == 0 {
                        format!("Skipped an unreadable file: {p}")
                    } else {
                        format!(
                            "Skipped {} unreadable files: {p} and {more} more",
                            l.problems.len()
                        )
                    };
                    self.problem(ui, t);
                }
                self.cals = l.calendars;
                if self.active >= self.cals.len() {
                    self.active = 0;
                }
            }
            Err(e) => self.problem(ui, format!("Cannot read the calendars: {e}")),
        }
        self.arm_watch(ui);
        self.build_sidebar(ui);
        self.refresh(ui);
        self.open_start(ui);
    }

    fn arm_watch(&mut self, ui: &mut Ui) {
        let Some(w) = self.waker.clone() else { return };
        let Ok(root) = store::root() else { return };
        let mut dirs = vec![root];
        dirs.extend(self.cals.iter().map(|c| c.dir.clone()));
        if dirs == self.watched {
            return;
        }
        match watch::watch_batched("rot-calendar-store", &dirs, move |_| w.send(StoreChanged)) {
            Ok(g) => {
                self.watcher = Some(g);
                self.watched = dirs;
            }
            Err(e) => self.problem(ui, format!("Cannot watch the calendars for changes: {e:#}")),
        }
    }

    fn build_sidebar(&mut self, ui: &mut Ui) {
        for c in ui.children(self.cal_box).to_vec() {
            ui.remove(c);
        }
        self.rows.clear();
        for cal in &self.cals {
            let row = ui.add(
                self.cal_box,
                Container::new(),
                Layout::row().gap(Space::Sm).align(Align::Center),
            );
            let check = ui.add(
                row,
                Checkbox::new(format!("{} ({})", cal.name, cal.items.len()), cal.visible),
                Layout::default().grow(1.0),
            );
            let color = ui.add(row, ColorButton::new(cal.color), Layout::default());
            self.rows.push(CalRow { check, color });
        }
    }

    fn month_start(&self) -> Date {
        self.selected.first_of_month()
    }

    fn week_start(&self) -> Date {
        first_of_week(self.selected, self.first())
    }

    fn range(&self) -> (Date, Date) {
        let s = self.selected;
        match self.view {
            View::Day => (s, plus_days(s, 1)),
            View::Week => {
                let w = self.week_start();
                (w, plus_days(w, 7))
            }
            View::Month => {
                let first = first_of_week(self.month_start(), self.first());
                (first, plus_days(first, 42))
            }
            View::Year => {
                let a = Date::new(s.year(), 1, 1).unwrap_or(s);
                (a, Date::new(s.year().saturating_add(1), 1, 1).unwrap_or(s))
            }
            View::Agenda | View::Tasks => (
                s,
                plus_days(s, i64::from(self.cfg.calendar.agenda_days.max(1))),
            ),
        }
    }

    fn collect(&self, from: Date, to: Date) -> Vec<Occ> {
        let mut v = Vec::new();
        for (ci, c) in self.cals.iter().enumerate().filter(|(_, c)| c.visible) {
            for (ii, item) in c.items.iter().enumerate() {
                item_occurrences(item, (ci, ii), from, to, &self.local, &mut v);
            }
        }
        v.sort_by_key(|o| (o.start, o.end));
        v
    }

    fn search_hits(&mut self) -> Vec<Occ> {
        let t = today();
        let from = plus_days(t, -366);
        let to = plus_days(t, 731);
        let mut finder = Finder::new();
        let mut keys = Vec::new();
        for (ci, c) in self.cals.iter().enumerate().filter(|(_, c)| c.visible) {
            for (ii, item) in c.items.iter().enumerate() {
                let field = |k: &str| {
                    item.cal
                        .children
                        .iter()
                        .filter(|e| e.name == "VEVENT")
                        .filter_map(|e| e.text(k))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let title = field("SUMMARY");
                finder.add([
                    (Field::Title, title.as_str()),
                    (Field::Keywords, field("LOCATION").as_str()),
                    (Field::Description, field("DESCRIPTION").as_str()),
                ]);
                keys.push((ci, ii, title));
            }
        }
        let mut v = Vec::new();
        let mut marks = BTreeMap::new();
        for found in finder.run(&self.search) {
            if let Some((ci, ii, title)) = keys.get(found.item)
                && let Some(item) = self.cals.get(*ci).and_then(|c| c.items.get(*ii))
            {
                item_occurrences(item, (*ci, *ii), from, to, &self.local, &mut v);
                marks.insert((*ci, *ii), (title.clone(), found.marks));
            }
        }
        self.marks = marks;
        v.sort_by_key(|o| (o.start, o.end));
        v.truncate(500);
        v
    }

    fn chip_color(&self, o: &Occ) -> Option<Rgba> {
        (o.status == Status::Confirmed).then(|| self.color_of(o.cal))
    }

    fn color_of(&self, cal: usize) -> Rgba {
        self.cals
            .get(cal)
            .map_or(self.tokens.colors.accent, |c| c.color)
    }

    fn metrics(&self, ui: &Ui) -> Metrics {
        ui.theme().metrics
    }

    fn refresh(&mut self, ui: &mut Ui) {
        let searching = !self.search.is_empty();
        let view = if searching { View::Agenda } else { self.view };
        let (from, to) = self.range();
        self.occs = if searching {
            self.search_hits()
        } else {
            self.collect(from, to)
        };
        let now_t = today();
        ui.set_hidden(self.month, view != View::Month);
        ui.set_hidden(self.grid, !matches!(view, View::Day | View::Week));
        ui.set_hidden(self.year_box, view != View::Year);
        ui.set_hidden(self.agenda, view != View::Agenda);
        ui.set_hidden(self.tasks, view != View::Tasks);
        let first = self.first();
        let sel = self.selected;
        ui.update(self.mini, |g| {
            let a = g.select(cd(sel));
            let b = g.set_today(cd(now_t));
            a | b
        });
        match view {
            View::Month => self.fill_month(ui),
            View::Day | View::Week => self.fill_grid(ui),
            View::Year => self.fill_year(ui, first),
            View::Agenda => self.fill_agenda(ui),
            View::Tasks => self.fill_tasks(ui),
        }
        let text = self.title_text(view);
        ui.update(self.title, |l| l.set_text(text));
        let items = toolbar_items(self.view);
        ui.update(self.toolbar, |t| t.set_items(items));
        let (can_undo, can_redo) = (self.history.can_undo(), self.history.can_redo());
        ui.update(self.menu, |m| {
            m.set_enabled(Command::Undo.name(), can_undo)
                | m.set_enabled(Command::Redo.name(), can_redo)
        });
        let n = if view == View::Tasks {
            rot_core::fmt::count(self.task_list.len(), "task", "tasks")
        } else {
            rot_core::fmt::count(self.occs.len(), "event", "events")
        };
        let summary = if searching {
            format!("{n} match \u{201c}{}\u{201d}", self.search)
        } else {
            n
        };
        ui.update(self.status, |s| s.set_field("summary", summary));
    }

    fn title_text(&self, view: View) -> String {
        let s = self.selected;
        if !self.search.is_empty() {
            return format!("Search: {}", self.search);
        }
        match view {
            View::Day => day_text(s),
            View::Week => {
                let a = self.week_start();
                let b = plus_days(a, 6);
                format!(
                    "{} \u{2013} {}",
                    locale::format_date(cd(a), DateStyle::Short),
                    locale::format_date(cd(b), DateStyle::Short)
                )
            }
            View::Month => locale::format_date(cd(s), DateStyle::MonthYear),
            View::Year => s.year().to_string(),
            View::Agenda => "Agenda".to_owned(),
            View::Tasks => "Tasks".to_owned(),
        }
    }

    fn fill_month(&mut self, ui: &mut Ui) {
        let mut items: BTreeMap<CivilDate, Vec<DayItem>> = BTreeMap::new();
        for (i, o) in self.occs.iter().enumerate() {
            let mut d = o.first_day();
            let last = o.last_day().max(d);
            while d <= last {
                items.entry(cd(d)).or_default().push(DayItem {
                    key: i as u64,
                    text: if o.all_day {
                        o.summary.clone()
                    } else {
                        format!("{} {}", time_text(o.start), o.summary)
                    },
                    tone: tone_of(o, o.cal),
                    color: self.chip_color(o),
                });
                d = plus_days(d, 1);
            }
        }
        let sel = self.selected;
        let now_t = today();
        ui.update(self.month, |g| {
            let a = g.select(cd(sel));
            let b = g.set_today(cd(now_t));
            let c = g.set_items(items);
            a | b | c
        });
    }

    fn fill_year(&mut self, ui: &mut Ui, _first: Weekday) {
        let year = self.selected.year();
        let now_t = today();
        let mut per_month: Vec<BTreeMap<CivilDate, Vec<DayItem>>> = vec![BTreeMap::new(); 12];
        for (i, o) in self.occs.iter().enumerate() {
            let mut d = o.first_day();
            let last = o.last_day().max(d);
            while d <= last {
                if d.year() == year
                    && let Some(m) = per_month.get_mut(usize::try_from(d.month() - 1).unwrap_or(0))
                {
                    m.entry(cd(d)).or_default().push(DayItem {
                        key: i as u64,
                        text: o.summary.clone(),
                        tone: tone_of(o, o.cal),
                        color: self.chip_color(o),
                    });
                }
                d = plus_days(d, 1);
            }
        }
        for (i, (id, items)) in self.years.clone().into_iter().zip(per_month).enumerate() {
            let month = u8::try_from(i + 1).unwrap_or(1);
            ui.update(id, |g| {
                let a = g.set_month(year.into(), month);
                let b = g.set_today(cd(now_t));
                let c = g.set_items(items);
                a | b | c
            });
        }
    }

    fn fill_grid(&mut self, ui: &mut Ui) {
        let days: Vec<Date> = if self.view == View::Day {
            vec![self.selected]
        } else {
            let w = self.week_start();
            (0..7).map(|i| plus_days(w, i)).collect()
        };
        let entries: Vec<Entry> = self
            .occs
            .iter()
            .map(|o| Entry {
                occ: o.clone(),
                color: self.color_of(o.cal),
            })
            .collect();
        let m = self.metrics(ui);
        let now = Timestamp::now().to_zoned(self.local.clone());
        let (sel, t) = (self.selected, today());
        let dur = i64::from(self.cfg.calendar.default_duration_min);
        let hour = self.cfg.calendar.day_start;
        if let Some(c) = ui.get_mut(self.grid) {
            c.update(|g| {
                g.set_data(Data {
                    days,
                    entries,
                    today: t,
                    now: now.datetime(),
                    selected: sel,
                    metrics: m,
                    default_min: dur,
                })
            });
            if c.offset() == (0.0, 0.0) {
                c.update(|g| g.scroll_to_hour(hour));
            }
        }
    }

    fn fill_agenda(&mut self, ui: &mut Ui) {
        let mut rows = Vec::new();
        let mut last: Option<Date> = None;
        for (i, o) in self.occs.iter().enumerate() {
            let day = o.first_day();
            let date = if last == Some(day) {
                String::new()
            } else {
                day_text(day)
            };
            last = Some(day);
            let marks = self
                .marks
                .get(&(o.cal, o.item))
                .filter(|(title, _)| !self.search.is_empty() && *title == o.summary)
                .map(|(_, m)| m.clone())
                .unwrap_or_default();
            rows.push(AgendaRow {
                marks,
                key: i as u64,
                date,
                time: occ_time(o),
                title: o.summary.clone(),
                calendar: self
                    .cals
                    .get(o.cal)
                    .map_or_else(String::new, |c| c.name.clone()),
                place: o.location.clone(),
                tone: if o.status == Status::Confirmed {
                    Tone::Normal
                } else {
                    Tone::Muted
                },
            });
        }
        if let Some(t) = ui.get_mut(self.agenda) {
            t.update(|m| m.rows = rows);
        }
    }

    fn fill_tasks(&mut self, ui: &mut Ui) {
        self.task_list = tasks::collect(&self.cals);
        let rows: Vec<TaskRow> = self
            .task_list
            .iter()
            .enumerate()
            .map(|(i, t)| TaskRow {
                key: i as u64,
                done: t.form.done,
                title: t.form.summary.clone(),
                due: t.form.due.map_or_else(String::new, day_text),
                priority: PRIORITIES
                    .iter()
                    .find(|(v, _)| *v == t.form.priority)
                    .map_or("", |(_, l)| *l),
                calendar: self
                    .cals
                    .get(t.cal)
                    .map_or_else(String::new, |c| c.name.clone()),
            })
            .collect();
        if let Some(t) = ui.get_mut(self.tasks) {
            t.update(|m| m.rows = rows);
        }
    }

    fn current_task(&self, ui: &Ui) -> Option<usize> {
        let key = ui.get(self.tasks)?.cursor_key()?;
        usize::try_from(key).ok()
    }

    fn task_dialog(&mut self, ui: &mut Ui, at: Option<usize>) {
        let (form, target) = match at.and_then(|i| self.task_list.get(i)) {
            Some(t) => (t.form.clone(), Some((t.cal, t.item))),
            None => (
                TaskForm {
                    calendar: self.active,
                    ..TaskForm::default()
                },
                None,
            ),
        };
        let names: Vec<String> = self.cals.iter().map(|c| c.name.clone()).collect();
        let fallback = self.selected;
        let editing = target.is_some();
        let body = Box::new(move |ui: &mut Ui, body: WidgetId| {
            let grid = ui.add(
                body,
                Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Center),
            );
            let label_w = ui.theme().metrics.form_label_w;
            let caption = |ui: &mut Ui, text: &str| {
                ui.add(grid, Label::new(text), Layout::default().width(label_w));
            };
            caption(ui, "Task");
            let summary = ui.add(
                grid,
                TextInput::new().with_value(form.summary.clone()),
                Layout::default().grow(1.0),
            );
            ui.set_name(summary, "summary");
            caption(ui, "Calendar");
            let calendar = ui.add(
                grid,
                ComboBox::new(names, Some(form.calendar)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(calendar, "calendar");
            caption(ui, "Due");
            let row = ui.add(grid, Container::new(), Layout::row().gap(Space::Sm));
            let has = ui.add(
                row,
                Checkbox::new("Has a due date", form.due.is_some()),
                Layout::default(),
            );
            ui.set_name(has, "has_due");
            let due = ui.add(
                row,
                DateEdit::new(cd(form.due.unwrap_or(fallback))),
                Layout::default(),
            );
            ui.set_name(due, "due");
            caption(ui, "Priority");
            let at = PRIORITIES.iter().position(|(v, _)| *v == form.priority);
            let priority = ui.add(
                grid,
                ComboBox::new(PRIORITIES.map(|(_, l)| l), at),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(priority, "priority");
            caption(ui, "Notes");
            let notes = ui.add(
                grid,
                TextInput::new().with_value(form.notes.clone()),
                Layout::default().grow(1.0),
            );
            ui.set_name(notes, "notes");
            caption(ui, "");
            let done = ui.add(
                grid,
                Checkbox::new("Completed", form.done),
                Layout::default(),
            );
            ui.set_name(done, "done");
            ui.set_focus(Some(summary.id()));
        });
        let mut spec = DialogSpec::new(
            if editing { "Edit task" } else { "New task" },
            DialogBody::Custom(body),
        )
        .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel));
        if editing {
            spec = spec.button(
                DialogButton::new(CAL_DELETE, "Delete", ButtonRole::Secondary).destructive(),
            );
        }
        spec = spec.button(DialogButton::new(CAL_SAVE, "Save", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Pending::Task(target));
    }

    fn task_saved(&mut self, ui: &mut Ui, target: Option<(usize, usize)>, r: &DialogResult) {
        let summary = r.text("summary").unwrap_or_default().trim().to_owned();
        if summary.is_empty() {
            self.problem(ui, "A task needs a title.");
            return;
        }
        let due = r
            .bool("has_due")
            .unwrap_or(false)
            .then(|| r.text("due").and_then(|t| t.parse::<Date>().ok()))
            .flatten();
        let form = TaskForm {
            summary,
            due,
            notes: r.text("notes").unwrap_or_default().to_owned(),
            done: r.bool("done").unwrap_or(false),
            priority: r
                .index("priority")
                .and_then(|i| PRIORITIES.get(i))
                .map_or(0, |(v, _)| *v),
            calendar: r.index("calendar").unwrap_or(self.active),
        };
        match target {
            Some((ci, ii)) => {
                let Some(mut item) = self.cals.get(ci).and_then(|c| c.items.get(ii)).cloned()
                else {
                    return;
                };
                tasks::save(&mut item, &form);
                self.commit(ui, ci, Some(ii), item);
            }
            None => {
                let item = tasks::new_task(&new_uid(), &form);
                self.commit(ui, form.calendar, None, item);
            }
        }
        self.reload_after(ui);
    }

    fn toggle_task(&mut self, ui: &mut Ui) {
        let Some(t) = self
            .current_task(ui)
            .and_then(|i| self.task_list.get(i))
            .cloned()
        else {
            self.say(ui, "Select a task first.");
            return;
        };
        let Some(mut item) = self
            .cals
            .get(t.cal)
            .and_then(|c| c.items.get(t.item))
            .cloned()
        else {
            return;
        };
        tasks::toggle(&mut item);
        self.commit(ui, t.cal, Some(t.item), item);
        self.reload_after(ui);
    }

    fn ask_delete_task(&mut self, ui: &mut Ui, at: usize) {
        let Some(t) = self.task_list.get(at) else {
            return;
        };
        let (ci, ii) = (t.cal, t.item);
        self.ask_delete_task_at(ui, ci, ii);
    }

    fn ask_delete_task_at(&mut self, ui: &mut Ui, ci: usize, ii: usize) {
        let Some(t) = self
            .cals
            .get(ci)
            .and_then(|c| c.items.get(ii))
            .and_then(|i| i.cal.children.iter().find(|c| c.name == "VTODO"))
            .map(|c| tasks::form_of(c, ci))
        else {
            return;
        };
        let spec = MessageDialog::confirm(
            "Delete the task?",
            "It cannot be brought back.",
            "Delete task",
        )
        .destructive()
        .change(t.summary);
        ui.open_dialog_tagged(spec.spec(), Pending::DeleteTask(ci, ii));
    }

    fn schedule_sync(&self) {
        let minutes = u64::from(self.cfg.calendar.sync_minutes);
        if minutes == 0 || self.accounts.is_empty() {
            return;
        }
        if let Some(w) = &self.waker {
            w.send_after(Duration::from_secs(minutes * 60), SyncTick);
        }
    }

    fn sync(&mut self, ui: &mut Ui) {
        if self.syncing {
            return;
        }
        if self.accounts.is_empty() {
            self.say(
                ui,
                "Add a CalDAV account first (Sync > Add CalDAV account).",
            );
            return;
        }
        let Some(w) = &self.waker else { return };
        let accounts = self.accounts.clone();
        let accent = self.tokens.colors.accent;
        match w.spawn_job("calendar-sync", move || {
            SyncDone(Ok(caldav::sync_all(&accounts, accent)))
        }) {
            Ok(()) => {
                self.syncing = true;
                self.say(ui, "Syncing\u{2026}");
            }
            Err(e) => self.problem(ui, format!("Cannot start a worker thread: {e}")),
        }
    }

    fn synced(&mut self, ui: &mut Ui, done: SyncDone) {
        self.syncing = false;
        self.accounts = caldav::load_accounts();
        match done.0 {
            Ok(r) if r.problems.is_empty() => self.say(ui, r.summary()),
            Ok(r) => self.problem(ui, r.summary()),
            Err(e) => self.problem(ui, e),
        }
        self.reload(ui);
        self.schedule_sync();
    }

    fn add_account_dialog(&mut self, ui: &mut Ui) {
        let spec = DialogSpec::new(
            "Add a CalDAV account",
            DialogBody::Text(
                "Enter the address of your calendar server, for example https://cloud.example.com/remote.php/dav. The password is kept in the Secret Service.".into(),
            ),
        )
        .text_field("name", "Name", "")
        .text_field("url", "Server address", "https://")
        .text_field("user", "User name", "")
        .password_field("password", "Password")
        .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(CAL_SAVE, "Add", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Pending::AddAccount);
    }

    fn account_added(&mut self, ui: &mut Ui, mut r: DialogResult) {
        let Some(w) = &self.waker else { return };
        let name = r.text("name").unwrap_or_default().to_owned();
        let url = r.text("url").unwrap_or_default().to_owned();
        let user = r.text("user").unwrap_or_default().to_owned();
        let password = rot_sys::secret::Secret::new(r.take_text("password").unwrap_or_default());
        let accent = self.tokens.colors.accent;
        match w.spawn_job("calendar-account", move || {
            SyncDone(
                caldav::add_account(&name, &url, &user, password, accent)
                    .map_err(|e| format!("{e:#}")),
            )
        }) {
            Ok(()) => {
                self.syncing = true;
                self.say(ui, "Connecting to the server\u{2026}");
            }
            Err(e) => self.problem(ui, format!("Cannot start a worker thread: {e}")),
        }
    }

    fn remove_account_dialog(&mut self, ui: &mut Ui) {
        if self.accounts.is_empty() {
            self.say(ui, "There are no CalDAV accounts.");
            return;
        }
        let names: Vec<String> = self.accounts.iter().map(|a| a.name.clone()).collect();
        let body = Box::new(move |ui: &mut Ui, body: WidgetId| {
            ui.add(
                body,
                Label::new("The account, its password and the local copies of its calendars are removed. The server keeps its data."),
                Layout::default(),
            );
            let c = ui.add(
                body,
                ComboBox::new(names, Some(0)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(c, "account");
        });
        let spec = DialogSpec::new("Remove a CalDAV account", DialogBody::Custom(body))
            .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(CAL_SAVE, "Remove", ButtonRole::Primary).destructive());
        ui.open_dialog_tagged(spec, Pending::RemoveAccount);
    }

    fn account_removed(&mut self, ui: &mut Ui, r: &DialogResult) {
        let Some(account) = r
            .index("account")
            .and_then(|i| self.accounts.get(i))
            .cloned()
        else {
            return;
        };
        match caldav::remove_account(&account.id) {
            Ok(()) => {
                self.accounts = caldav::load_accounts();
                self.say(ui, format!("Removed {}.", account.name));
                self.active = 0;
                self.reload(ui);
            }
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn set_view(&mut self, ui: &mut Ui, v: View) {
        self.view = v;
        if !self.search.is_empty() {
            self.clear_search(ui);
        }
        if let Some(c) = ui.get_mut(self.grid) {
            c.set_offset(0.0, 0.0);
        }
        self.refresh(ui);
        let focus: WidgetId = match v {
            View::Month => self.month.id(),
            View::Day | View::Week => self.grid.id(),
            View::Agenda => self.agenda.id(),
            View::Tasks => self.tasks.id(),
            View::Year => self.years.first().map_or(self.month.id(), |y| y.id()),
        };
        ui.set_focus(Some(focus));
    }

    fn clear_search(&mut self, ui: &mut Ui) {
        self.search.clear();
        if let Some(s) = ui.get_mut(self.search_field) {
            s.set_value("");
        }
        self.view = self.before_search;
    }

    fn go(&mut self, ui: &mut Ui, d: Date) {
        self.selected = d;
        self.refresh(ui);
    }

    fn step(&mut self, ui: &mut Ui, dir: i32) {
        let s = self.selected;
        let n = i64::from(dir);
        let d = match self.view {
            View::Day => plus_days(s, n),
            View::Week => plus_days(s, 7 * n),
            View::Month => jd(cd(s).add_months(dir)),
            View::Year => jd(cd(s).add_years(dir)),
            View::Agenda | View::Tasks => {
                plus_days(s, n * i64::from(self.cfg.calendar.agenda_days.max(1)))
            }
        };
        self.go(ui, d);
    }

    fn blank(&self, start: DateTime, end: DateTime, all_day: bool) -> Form {
        let reminders = if self.cfg.calendar.default_reminder_min >= 0 && !all_day {
            vec![i64::from(self.cfg.calendar.default_reminder_min) * 60]
        } else {
            Vec::new()
        };
        Form {
            summary: String::new(),
            location: String::new(),
            description: String::new(),
            all_day,
            start,
            end,
            tzid: local_tzid(&self.local),
            status: Status::Confirmed,
            repeat: crate::model::Repeat::never(),
            reminders,
            calendar: self.active,
        }
    }

    fn new_event(&mut self, ui: &mut Ui, span: Option<(DateTime, DateTime)>) {
        let dur = i64::from(self.cfg.calendar.default_duration_min);
        let (s, e) = span.unwrap_or_else(|| {
            let start = if self.selected == today() {
                let now = Timestamp::now().to_zoned(self.local.clone());
                midnight(self.selected)
                    .checked_add(SignedDuration::from_secs(
                        (i64::from(now.hour()) + 1).min(23) * 3600,
                    ))
                    .unwrap_or(midnight(self.selected))
            } else {
                midnight(self.selected)
                    .checked_add(SignedDuration::from_secs(9 * 3600))
                    .unwrap_or(midnight(self.selected))
            };
            (
                start,
                start
                    .checked_add(SignedDuration::from_secs(dur * 60))
                    .unwrap_or(start),
            )
        });
        let form = self.blank(s, e, false);
        self.open_editor(ui, "New event", form, Target::New, false);
    }

    fn open_editor(
        &mut self,
        ui: &mut Ui,
        title: &str,
        form: Form,
        target: Target,
        deletable: bool,
    ) {
        let out: Out = Out::default();
        let names: Vec<String> = self.cals.iter().map(|c| c.name.clone()).collect();
        let spec = editor::dialog(
            title,
            form,
            names,
            rot_ui::Clock::Locale,
            self.first().into(),
            deletable,
            &out,
        );
        ui.open_dialog_tagged(spec, Pending::Edit { out, target });
    }

    fn occ(&self, i: usize) -> Option<&Occ> {
        self.occs.get(i)
    }

    fn edit_occ(&mut self, ui: &mut Ui, i: usize) {
        let Some(o) = self.occ(i).cloned() else {
            return;
        };
        let Some(item) = self.cals.get(o.cal).and_then(|c| c.items.get(o.item)) else {
            return;
        };
        let Some(comp) = item.component_at(o.rid) else {
            return;
        };
        let mut form = item.form(comp, o.rid, &self.local);
        form.calendar = o.cal;
        let target = Target::Event {
            cal: o.cal,
            item: o.item,
            rid: o.rid,
        };
        self.open_editor(ui, "Edit event", form, target, true);
    }

    fn current_occ(&self, ui: &Ui) -> Option<usize> {
        if self.view == View::Agenda || !self.search.is_empty() {
            let key = ui.get(self.agenda)?.cursor_key()?;
            return usize::try_from(key).ok();
        }
        let d = self.selected;
        self.occs
            .iter()
            .position(|o| o.first_day() <= d && d <= o.last_day())
    }

    fn needs_scope(&self, target: &Target) -> bool {
        match target {
            Target::New => false,
            Target::Event { cal, item, rid } => {
                let Some(it) = self.cals.get(*cal).and_then(|c| c.items.get(*item)) else {
                    return false;
                };
                it.recurring() && rid.is_some_and(|r| !it.is_override(r))
            }
        }
    }

    fn scope_dialog(&mut self, ui: &mut Ui, target: Target, form: Option<Box<Form>>) {
        let (title, body) = if form.is_some() {
            (
                "Edit a repeating event",
                "Which events should the change apply to?",
            )
        } else {
            (
                "Delete a repeating event",
                "Which events should be deleted?",
            )
        };
        let spec = DialogSpec::new(title, DialogBody::Text(body.into()))
            .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(
                SCOPE_THIS,
                "This event",
                ButtonRole::Secondary,
            ))
            .button(DialogButton::new(
                SCOPE_FOLLOWING,
                "This and following",
                ButtonRole::Secondary,
            ))
            .button(DialogButton::new(
                SCOPE_ALL,
                "All events",
                ButtonRole::Primary,
            ));
        ui.open_dialog_tagged(spec, Pending::Scope { target, form });
    }

    fn submit(&mut self, ui: &mut Ui, target: Target, form: Form) {
        if self.needs_scope(&target) {
            self.scope_dialog(ui, target, Some(Box::new(form)));
        } else {
            let scope = match &target {
                Target::Event { rid: Some(_), .. } => Scope::This,
                _ => Scope::All,
            };
            self.save(ui, target, form, scope);
        }
    }

    fn commit(&mut self, ui: &mut Ui, ci: usize, slot: Option<usize>, mut item: Item) -> bool {
        let Some(cal) = self.cals.get(ci) else {
            return false;
        };
        let before = slot.and_then(|i| cal.items.get(i)).cloned();
        if let Err(e) = store::write_item(cal, &mut item) {
            self.problem(ui, format!("Cannot save the event: {e:#}"));
            return false;
        }
        self.pending.push(Change {
            cal: ci,
            before,
            after: Some(item.clone()),
        });
        if let Some(cal) = self.cals.get_mut(ci) {
            match slot.and_then(|i| cal.items.get_mut(i)) {
                Some(s) => *s = item,
                None => cal.items.push(item),
            }
        }
        true
    }

    fn seal(&mut self) {
        if !self.pending.is_empty() {
            self.history.record(std::mem::take(&mut self.pending));
        }
    }

    fn set_state(&mut self, ui: &mut Ui, change: &Change, forward: bool) {
        let (from, to) = if forward {
            (&change.before, &change.after)
        } else {
            (&change.after, &change.before)
        };
        let Some(cal) = self.cals.get(change.cal) else {
            return;
        };
        let result = match (from, to) {
            (_, Some(t)) => {
                let mut t = t.clone();
                store::write_item(cal, &mut t).map(|()| Some(t))
            }
            (Some(f), None) => store::delete_item(f).map(|()| None),
            (None, None) => Ok(None),
        };
        let written = match result {
            Ok(w) => w,
            Err(e) => {
                self.problem(ui, format!("Cannot undo: {e:#}"));
                return;
            }
        };
        let path = from.as_ref().or(to.as_ref()).map(|i| i.path.clone());
        if let Some(cal) = self.cals.get_mut(change.cal) {
            let slot = path.and_then(|p| cal.items.iter().position(|i| i.path == p));
            match (slot, written) {
                (Some(i), Some(w)) => {
                    if let Some(s) = cal.items.get_mut(i) {
                        *s = w;
                    }
                }
                (None, Some(w)) => cal.items.push(w),
                (Some(i), None) => {
                    cal.items.remove(i);
                }
                (None, None) => {}
            }
        }
    }

    fn step_history(&mut self, ui: &mut Ui, forward: bool) {
        let entry = if forward {
            self.history.redo()
        } else {
            self.history.undo()
        };
        let Some(changes) = entry.cloned() else {
            self.say(ui, "There is nothing to undo or redo.");
            return;
        };
        if forward {
            for change in &changes {
                self.set_state(ui, change, true);
            }
        } else {
            for change in changes.iter().rev() {
                self.set_state(ui, change, false);
            }
        }
        self.say(
            ui,
            if forward {
                "Redid the change."
            } else {
                "Undid the change."
            },
        );
        self.build_sidebar(ui);
        self.refresh(ui);
    }

    fn drop_item(&mut self, ui: &mut Ui, ci: usize, ii: usize) {
        let Some(item) = self.cals.get(ci).and_then(|c| c.items.get(ii)).cloned() else {
            return;
        };
        match store::delete_item(&item) {
            Ok(()) => {
                if let Some(c) = self.cals.get_mut(ci)
                    && ii < c.items.len()
                {
                    c.items.remove(ii);
                }
                self.pending.push(Change {
                    cal: ci,
                    before: Some(item),
                    after: None,
                });
            }
            Err(e) => self.problem(ui, format!("Cannot delete the event: {e:#}")),
        }
    }

    fn save(&mut self, ui: &mut Ui, target: Target, form: Form, scope: Scope) {
        match target {
            Target::New => {
                let item = Item::new_event(&new_uid(), &form);
                self.commit(ui, form.calendar, None, item);
            }
            Target::Event { cal, item, rid } => {
                let Some(orig) = self.cals.get(cal).and_then(|c| c.items.get(item)).cloned() else {
                    return;
                };
                let mut it = orig.clone();
                let mut moved_out = false;
                match (scope, rid) {
                    (Scope::All, Some(r)) => {
                        let f = rebase(&orig, &form, r, &self.local);
                        it.save_all(&f);
                        moved_out = form.calendar != cal;
                    }
                    (Scope::All, None) => {
                        it.save_all(&form);
                        moved_out = form.calendar != cal;
                    }
                    (Scope::This, Some(r)) => it.save_this(r, &form),
                    (Scope::This, None) => it.save_all(&form),
                    (Scope::Following, Some(r)) => {
                        let Some(mut tail) = it.split_at(r, &self.local) else {
                            return;
                        };
                        tail.save_all(&form);
                        let gone = it.truncate(r);
                        if !self.commit(ui, form.calendar, None, tail) {
                            return;
                        }
                        if gone {
                            self.drop_item(ui, cal, item);
                        } else {
                            self.commit(ui, cal, Some(item), it);
                        }
                        self.reload_after(ui);
                        return;
                    }
                    (Scope::Following, None) => it.save_all(&form),
                }
                if moved_out {
                    let mut fresh = it;
                    fresh.path = PathBuf::new();
                    if self.commit(ui, form.calendar, None, fresh) {
                        self.drop_item(ui, cal, item);
                    }
                } else {
                    self.commit(ui, cal, Some(item), it);
                }
            }
        }
        self.reload_after(ui);
    }

    fn reload_after(&mut self, ui: &mut Ui) {
        self.seal();
        self.build_sidebar(ui);
        self.refresh(ui);
    }

    fn delete(&mut self, ui: &mut Ui, target: Target, scope: Scope) {
        let Target::Event { cal, item, rid } = target else {
            return;
        };
        let Some(mut it) = self.cals.get(cal).and_then(|c| c.items.get(item)).cloned() else {
            return;
        };
        match (scope, rid) {
            (Scope::This, Some(r)) => {
                it.delete_this(r);
                self.commit(ui, cal, Some(item), it);
            }
            (Scope::Following, Some(r)) => {
                if it.truncate(r) {
                    self.drop_item(ui, cal, item);
                } else {
                    self.commit(ui, cal, Some(item), it);
                }
            }
            _ => self.drop_item(ui, cal, item),
        }
        self.say(ui, "Deleted the event.");
        self.reload_after(ui);
    }

    fn ask_delete(&mut self, ui: &mut Ui, i: usize) {
        let Some(o) = self.occ(i).cloned() else {
            return;
        };
        let target = Target::Event {
            cal: o.cal,
            item: o.item,
            rid: o.rid,
        };
        if self.needs_scope(&target) {
            self.scope_dialog(ui, target, None);
        } else {
            let spec = MessageDialog::confirm(
                "Delete the event?",
                "It cannot be brought back.",
                "Delete event",
            )
            .destructive()
            .change(format!("{} ({})", o.summary, day_text(o.first_day())));
            ui.open_dialog_tagged(spec.spec(), Pending::Confirm(target));
        }
    }

    fn shift(&mut self, ui: &mut Ui, i: usize, minutes: i64, resize: bool) {
        let Some(o) = self.occ(i).cloned() else {
            return;
        };
        let Some(item) = self.cals.get(o.cal).and_then(|c| c.items.get(o.item)) else {
            return;
        };
        let Some(comp) = item.component_at(o.rid) else {
            return;
        };
        let mut form = item.form(comp, o.rid, &self.local);
        form.calendar = o.cal;
        let by = SignedDuration::from_secs(minutes * 60);
        form.end = form.end.checked_add(by).unwrap_or(form.end);
        if !resize {
            form.start = form.start.checked_add(by).unwrap_or(form.start);
        }
        let target = Target::Event {
            cal: o.cal,
            item: o.item,
            rid: o.rid,
        };
        self.submit(ui, target, form);
    }

    fn timegrid_action(&mut self, ui: &mut Ui) {
        let action = ui
            .get_mut(self.grid)
            .and_then(|c| c.update(|g| g.action.take()));
        match action {
            Some(Action::Create { start, end }) => self.new_event(ui, Some((start, end))),
            Some(Action::Open(i)) => self.edit_occ(ui, i),
            Some(Action::Shift {
                occ,
                minutes,
                resize,
            }) => self.shift(ui, occ, minutes, resize),
            None => {}
        }
    }

    fn calendar_dialog(&mut self, ui: &mut Ui, index: Option<usize>) {
        let (name, color) = match index.and_then(|i| self.cals.get(i)) {
            Some(c) => (c.name.clone(), c.color),
            None => (
                String::new(),
                store::default_color(self.cals.len(), &self.tokens),
            ),
        };
        let title = if index.is_some() {
            "Edit calendar"
        } else {
            "New calendar"
        };
        let body = Box::new(move |ui: &mut Ui, body: WidgetId| {
            let m = ui.theme().metrics;
            let grid = ui.add(
                body,
                Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Center),
            );
            ui.add(
                grid,
                Label::new("Name"),
                Layout::default().width(m.form_label_w),
            );
            let n = ui.add(
                grid,
                TextInput::new().with_value(name.clone()),
                Layout::default().grow(1.0),
            );
            ui.set_name(n, "name");
            ui.add(grid, Label::new("Colour"), Layout::default());
            let c = ui.add(
                grid,
                ColorButton::new(color),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(c, "color");
            ui.set_focus(Some(n.id()));
        });
        let mut spec = DialogSpec::new(title, DialogBody::Custom(body)).button(DialogButton::new(
            0,
            "Cancel",
            ButtonRole::Cancel,
        ));
        if index.is_some() {
            spec = spec.button(
                DialogButton::new(CAL_DELETE, "Delete", ButtonRole::Secondary).destructive(),
            );
        }
        spec = spec.button(DialogButton::new(CAL_SAVE, "Save", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Pending::Calendar(index));
    }

    fn calendar_saved(&mut self, ui: &mut Ui, index: Option<usize>, r: &DialogResult) {
        let name = r.text("name").unwrap_or_default().trim().to_owned();
        if name.is_empty() {
            self.problem(ui, "A calendar needs a name.");
            return;
        }
        let color = r
            .text("color")
            .and_then(|t| Rgba::parse(t).ok())
            .unwrap_or(self.tokens.colors.accent);
        let result = match index.and_then(|i| self.cals.get(i).cloned()) {
            Some(mut c) => {
                c.name = name;
                c.color = color;
                store::write_meta(&c)
            }
            None => store::root().and_then(|root| store::create(&root, &name, color).map(|_| ())),
        };
        if let Err(e) = result {
            self.problem(ui, format!("Cannot save the calendar: {e:#}"));
        }
        self.reload(ui);
    }

    fn active_calendar(&self) -> Option<&Cal> {
        self.cals.get(self.active)
    }

    fn pick_import(&mut self, ui: &mut Ui) {
        let dlg = FileDialog::open()
            .title("Import iCalendar file")
            .filter("iCalendar", &["*.ics", "*.ical", "*.ifb"])
            .filter("All files", &[]);
        let id = ui.open_file_dialog(dlg);
        self.file = Some((id, FileKind::Import));
    }

    fn pick_export(&mut self, ui: &mut Ui) {
        let Some(c) = self.active_calendar() else {
            return;
        };
        let dlg = FileDialog::save(format!("{}.ics", c.name))
            .title("Export calendar")
            .filter("iCalendar", &["*.ics"]);
        let id = ui.open_file_dialog(dlg);
        self.file = Some((id, FileKind::Export));
    }

    fn import_path(&mut self, ui: &mut Ui, path: &std::path::Path) {
        let parsed =
            rot_sys::fsutil::read_capped(path, 64 << 20).and_then(|t| store::parse_import(&t));
        match parsed {
            Ok(items) if items.is_empty() => {
                self.problem(ui, format!("{} has no events.", path.display()));
            }
            Ok(items) => {
                let n = items.iter().filter(|i| i.has_events()).count();
                let names: Vec<String> = self.cals.iter().map(|c| c.name.clone()).collect();
                let at = self.active;
                let file = path
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let body = Box::new(move |ui: &mut Ui, body: WidgetId| {
                    ui.add(
                        body,
                        Label::new(format!(
                            "{file} holds {}. Choose the calendar to import them into. Events already in that calendar are skipped.",
                            rot_core::fmt::count(n, "event", "events")
                        ))
                        .wrap(true),
                        Layout::default(),
                    );
                    let c = ui.add(
                        body,
                        ComboBox::new(names.clone(), Some(at)),
                        Layout::default().align_self(Align::Start),
                    );
                    ui.set_name(c, "cal");
                });
                let spec = DialogSpec::new("Import events", DialogBody::Custom(body))
                    .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
                    .button(DialogButton::new(CAL_SAVE, "Import", ButtonRole::Primary));
                ui.open_dialog_tagged(spec, Pending::Import(items));
            }
            Err(e) => self.problem(ui, format!("Cannot import {}: {e:#}", path.display())),
        }
    }

    fn imported(&mut self, ui: &mut Ui, items: Vec<Item>, r: &DialogResult) {
        let ci = r.index("cal").unwrap_or(self.active);
        let Some(cal) = self.cals.get(ci) else { return };
        let known: HashSet<String> = cal.items.iter().map(Item::uid).collect();
        let (mut added, mut skipped) = (0, 0);
        for item in items {
            if known.contains(&item.uid()) {
                skipped += 1;
                continue;
            }
            if self.commit(ui, ci, None, item) {
                added += 1;
            }
        }
        self.say(
            ui,
            format!(
                "Imported {}; skipped {} already there.",
                rot_core::fmt::count(added, "item", "items"),
                skipped
            ),
        );
        self.reload_after(ui);
    }

    fn file_chosen(&mut self, ui: &mut Ui, kind: FileKind, r: &DialogResult) {
        if !r.is(FILE_OK) {
            return;
        }
        let Some(path) = r.paths().into_iter().next() else {
            return;
        };
        match kind {
            FileKind::Import => self.import_path(ui, &path),
            FileKind::Export => {
                let Some(c) = self.active_calendar() else {
                    return;
                };
                let text = store::export(c);
                match rot_sys::fsutil::atomic_write(&path, text.as_bytes(), 0o644) {
                    Ok(()) => self.say(ui, format!("Exported to {}.", path.display())),
                    Err(e) => self.problem(ui, format!("Cannot export: {e:#}")),
                }
            }
        }
    }

    fn goto_dialog(&mut self, ui: &mut Ui) {
        let d = self.selected;
        let body = Box::new(move |ui: &mut Ui, body: WidgetId| {
            let e = ui.add(
                body,
                DateEdit::new(cd(d)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(e, "date");
            ui.set_focus(Some(e.id()));
        });
        let spec = DialogSpec::new("Go to date", DialogBody::Custom(body))
            .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(CAL_SAVE, "Go", ButtonRole::Primary));
        ui.open_dialog_tagged(spec, Pending::Goto);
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
            Command::Quit | Command::Close => ui.quit(),
            Command::Refresh => self.reload(ui),
            Command::Undo => self.step_history(ui, false),
            Command::Redo => self.step_history(ui, true),
            Command::Toolbar => self.toolbar_view.toggle(ui, self.toolbar, self.menu),
            Command::Find => ui.set_focus(Some(self.search_field.id())),
            Command::NewEvent => self.new_event(ui, None),
            Command::NewTask => self.task_dialog(ui, None),
            Command::Sync => self.sync(ui),
            Command::AddAccount => self.add_account_dialog(ui),
            Command::RemoveAccount => self.remove_account_dialog(ui),
            Command::ToggleTask => self.toggle_task(ui),
            Command::NewCalendar => self.calendar_dialog(ui, None),
            Command::EditCalendar => {
                let a = self.active;
                self.calendar_dialog(ui, Some(a));
            }
            Command::DeleteCalendar => {
                let a = self.active;
                self.ask_delete_calendar(ui, a);
            }
            Command::Import => self.pick_import(ui),
            Command::Export => self.pick_export(ui),
            Command::Edit if self.view == View::Tasks => match self.current_task(ui) {
                Some(i) => self.task_dialog(ui, Some(i)),
                None => self.task_dialog(ui, None),
            },
            Command::Delete if self.view == View::Tasks => match self.current_task(ui) {
                Some(i) => self.ask_delete_task(ui, i),
                None => self.say(ui, "Select a task to delete."),
            },
            Command::Edit => match self.current_occ(ui) {
                Some(i) => self.edit_occ(ui, i),
                None => self.new_event(ui, None),
            },
            Command::Delete => match self.current_occ(ui) {
                Some(i) => self.ask_delete(ui, i),
                None => self.say(ui, "Select an event to delete."),
            },
            Command::Today => {
                self.go(ui, today());
            }
            Command::Goto => self.goto_dialog(ui),
            Command::Next => self.step(ui, 1),
            Command::Previous => self.step(ui, -1),
            Command::DayNext => self.go(ui, plus_days(self.selected, 1)),
            Command::DayPrevious => self.go(ui, plus_days(self.selected, -1)),
            Command::WeekNext => self.go(ui, plus_days(self.selected, 7)),
            Command::WeekPrevious => self.go(ui, plus_days(self.selected, -7)),
            Command::ViewDay => self.set_view(ui, View::Day),
            Command::ViewWeek => self.set_view(ui, View::Week),
            Command::ViewMonth => self.set_view(ui, View::Month),
            Command::ViewYear => self.set_view(ui, View::Year),
            Command::ViewAgenda => self.set_view(ui, View::Agenda),
            Command::ViewTasks => self.set_view(ui, View::Tasks),
        }
    }

    fn ask_delete_calendar(&mut self, ui: &mut Ui, index: usize) {
        let Some(c) = self.cals.get(index) else {
            return;
        };
        if self.cals.len() <= 1 {
            self.problem(ui, "Keep at least one calendar.");
            return;
        }
        let spec = MessageDialog::confirm(
            "Delete the calendar?",
            "Its events are deleted with it and cannot be brought back.",
            "Delete calendar",
        )
        .destructive()
        .change(format!(
            "{} ({})",
            c.name,
            rot_core::fmt::count(c.items.len(), "event", "events")
        ));
        ui.open_dialog_tagged(spec.spec(), Pending::DeleteCalendar(index));
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        if let Some((fid, kind)) = self.file
            && fid == id
        {
            self.file = None;
            self.file_chosen(ui, kind, &r);
            return;
        }
        let Some(p) = ui.take_dialog_tag::<Pending>(id) else {
            return;
        };
        match p {
            Pending::Edit { out, target } => {
                if r.is(editor::DELETE) {
                    if let Target::Event { cal, item, rid } = target {
                        let occ = self
                            .occs
                            .iter()
                            .position(|o| o.cal == cal && o.item == item && o.rid == rid);
                        if let Some(i) = occ {
                            self.ask_delete(ui, i);
                        }
                    }
                } else if r.is(editor::SAVE) {
                    let form = out.borrow_mut().take();
                    if let Some(f) = form {
                        self.submit(ui, target, f);
                    }
                }
            }
            Pending::Scope { target, form } => {
                let scope = match r.button {
                    Some(SCOPE_THIS) => Scope::This,
                    Some(SCOPE_FOLLOWING) => Scope::Following,
                    Some(SCOPE_ALL) => Scope::All,
                    _ => return,
                };
                match form {
                    Some(f) => self.save(ui, target, *f, scope),
                    None => self.delete(ui, target, scope),
                }
            }
            Pending::Confirm(target) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.delete(ui, target, Scope::All);
                }
            }
            Pending::Calendar(index) => {
                if r.is(CAL_SAVE) {
                    self.calendar_saved(ui, index, &r);
                } else if r.is(CAL_DELETE)
                    && let Some(i) = index
                {
                    self.ask_delete_calendar(ui, i);
                }
            }
            Pending::DeleteCalendar(i) => {
                if r.is(MESSAGE_CONFIRM)
                    && let Some(c) = self.cals.get(i).cloned()
                {
                    if let Err(e) = store::remove(&c) {
                        self.problem(ui, format!("{e:#}"));
                    }
                    self.active = 0;
                    self.history.clear();
                    self.reload(ui);
                }
            }
            Pending::Goto => {
                if r.is(CAL_SAVE)
                    && let Some(d) = r.text("date").and_then(|t| t.parse::<Date>().ok())
                {
                    self.go(ui, d);
                }
            }
            Pending::Import(items) => {
                if r.is(CAL_SAVE) {
                    self.imported(ui, items, &r);
                }
            }
            Pending::Task(target) => {
                if r.is(CAL_SAVE) {
                    self.task_saved(ui, target, &r);
                } else if r.is(CAL_DELETE)
                    && let Some((ci, ii)) = target
                {
                    self.ask_delete_task_at(ui, ci, ii);
                }
            }
            Pending::AddAccount => {
                if r.is(CAL_SAVE) {
                    self.account_added(ui, r);
                }
            }
            Pending::RemoveAccount => {
                if r.is(CAL_SAVE) {
                    self.account_removed(ui, &r);
                }
            }
            Pending::DeleteTask(ci, ii) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.drop_item(ui, ci, ii);
                    self.reload_after(ui);
                }
            }
        }
    }

    fn sidebar_event(&mut self, ui: &mut Ui, e: &Event) -> bool {
        match e {
            Event::Toggled(w, on) => {
                let Some(i) = self.rows.iter().position(|r| *w == r.check) else {
                    return false;
                };
                self.active = i;
                if let Some(c) = self.cals.get_mut(i) {
                    c.visible = *on;
                }
                if let Err(e) = store::write_hidden(&self.cals) {
                    self.problem(ui, format!("Cannot remember the visible calendars: {e:#}"));
                }
                self.refresh(ui);
                true
            }
            Event::Changed(w) => {
                let Some(i) = self.rows.iter().position(|r| *w == r.color) else {
                    return false;
                };
                self.active = i;
                let color = self
                    .rows
                    .get(i)
                    .and_then(|r| ui.get(r.color))
                    .map(ColorButton::value);
                if let (Some(color), Some(c)) = (color, self.cals.get_mut(i)) {
                    c.color = color;
                    if let Err(e) = store::write_meta(c) {
                        let m = format!("Cannot save the colour: {e:#}");
                        self.problem(ui, m);
                    }
                }
                self.refresh(ui);
                true
            }
            _ => false,
        }
    }

    fn open_start(&mut self, ui: &mut Ui) {
        if let Some(start) = self.start.take() {
            if let Some(d) = start.date {
                self.selected = d;
                self.refresh(ui);
            }
            if let Some(f) = start.preferences
                && let Some(e) = self.component.open_preferences(ui, f.as_deref())
            {
                self.problem(ui, e);
            }
            if let Some(p) = start.files.first() {
                self.import_path(ui, p);
            }
            if let (Some(feed), Some(w)) = (start.feeds.first().cloned(), self.waker.clone()) {
                self.say(ui, "Downloading the calendar\u{2026}");
                if let Err(e) = w.spawn_job("feed", move || {
                    FeedFetched(caldav::fetch_feed(&feed).map_err(|e| format!("{e:#}")))
                }) {
                    self.problem(ui, format!("Cannot start a worker thread: {e}"));
                }
            }
        }
    }

    fn schedule(&self) {
        if let Some(w) = &self.waker {
            w.send_after(Duration::from_secs(60), Tick);
        }
    }
}

fn rebase(item: &Item, edited: &Form, rid: DateTime, local: &TimeZone) -> Form {
    let Some(m) = item.master() else {
        return edited.clone();
    };
    let base = item.form(m, None, local);
    let delta = edited.start.duration_since(rid);
    let len = edited.end.duration_since(edited.start);
    let start = base.start.checked_add(delta).unwrap_or(base.start);
    let end = start.checked_add(len).unwrap_or(start);
    Form {
        start,
        end,
        ..edited.clone()
    }
}

impl App for Calendar {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        if let Ok(root) = store::root() {
            let _ = std::fs::create_dir_all(&root);
        }
        let warming = waker.spawn_job("timezones", || {
            locale::timezones();
        });
        self.waker = Some(waker);
        if let Err(e) = warming {
            self.problem(ui, format!("Cannot start a worker thread: {e}"));
        }
        self.schedule();
        ui.set_focus(Some(self.month.id()));
        self.reload(ui);
        self.sync(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Tick>() {
            Ok(_) => {
                self.refresh(ui);
                self.schedule();
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<StoreLoaded>() {
            Ok(l) => return self.loaded(ui, *l),
            Err(m) => m,
        };
        let msg = match msg.downcast::<SyncDone>() {
            Ok(d) => return self.synced(ui, *d),
            Err(m) => m,
        };
        let msg = match msg.downcast::<FeedFetched>() {
            Ok(fetched) => {
                match fetched.0 {
                    Ok(path) => self.import_path(ui, &path),
                    Err(e) => self.problem(ui, format!("Cannot download the calendar: {e}")),
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<RemindersUnit>() {
            Ok(r) => {
                if let Err(e) = r.0 {
                    self.problem(ui, format!("Reminders service: {e}"));
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<SyncTick>() {
            Ok(_) => {
                self.sync(ui);
                self.schedule_sync();
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<StoreChanged>() {
            Ok(_) => {
                self.reload(ui);
                return;
            }
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn theme_changed(&mut self, ui: &mut Ui, tokens: &rot_ui::Tokens) {
        self.tokens = tokens.clone();
        self.reload(ui);
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        if self.sidebar_event(ui, &e) {
            return;
        }
        match e {
            Event::CloseRequested => ui.quit(),
            Event::Command(c) => self.command(ui, &c),
            Event::Dropped(_, data, _) => {
                let first = data
                    .produce("text/uri-list")
                    .and_then(|bytes| rot_ui::uri_list_paths(&bytes).into_iter().next());
                if let Some(path) = first {
                    self.import_path(ui, &path);
                }
            }
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::Cancel if !self.search.is_empty() => {
                self.clear_search(ui);
                self.refresh(ui);
            }
            Event::Changed(w) if w == self.search_field => {
                let text = ui
                    .get(self.search_field)
                    .map(|s| s.value().trim().to_owned())
                    .unwrap_or_default();
                if self.search.is_empty() {
                    self.before_search = self.view;
                }
                self.search = text;
                if self.search.is_empty() {
                    self.view = self.before_search;
                }
                self.refresh(ui);
            }
            Event::SelectionChanged(w, _) if w == self.mini => {
                if let Some(g) = ui.get(self.mini) {
                    self.selected = jd(g.selected());
                    self.refresh(ui);
                }
            }
            Event::SelectionChanged(w, _) if w == self.month => {
                if let Some(g) = ui.get(self.month) {
                    self.selected = jd(g.selected());
                    ui.update(self.mini, |m| m.select(cd(self.selected)));
                    let t = self.title_text(self.view);
                    ui.update(self.title, |l| l.set_text(t));
                }
            }
            Event::Changed(w) if w == self.month => {
                if let Some(g) = ui.get(self.month) {
                    self.selected = jd(g.selected());
                    self.refresh(ui);
                }
            }
            Event::SelectionChanged(w, i) if w == self.grid => {
                let day = if self.view == View::Day {
                    Some(self.selected)
                } else {
                    Some(plus_days(self.week_start(), i64::try_from(i).unwrap_or(0)))
                };
                if let Some(d) = day {
                    self.selected = d;
                    ui.update(self.mini, |m| m.select(cd(d)));
                    let t = self.title_text(self.view);
                    ui.update(self.title, |l| l.set_text(t));
                }
            }
            Event::Activated(w, ACT_DONE) if w == self.grid => self.timegrid_action(ui),
            Event::Activated(w, _) if w == self.month => {
                if let Some(g) = ui.get(self.month) {
                    self.selected = jd(g.selected());
                }
                self.new_event(ui, None);
            }
            Event::RowActivated(w, key) if w == self.month => {
                if let Ok(i) = usize::try_from(key) {
                    self.edit_occ(ui, i);
                }
            }
            Event::RowActivated(w, key) if w == self.tasks => {
                self.task_dialog(ui, usize::try_from(key).ok());
            }
            Event::RowActivated(w, key) if w == self.agenda => {
                if let Ok(i) = usize::try_from(key) {
                    self.edit_occ(ui, i);
                }
            }
            Event::RowActivated(w, key) if self.years.iter().any(|y| w == *y) => {
                if let Ok(i) = usize::try_from(key) {
                    self.edit_occ(ui, i);
                }
            }
            Event::SelectionChanged(w, _) if self.years.iter().any(|y| w == *y) => {
                let d = self
                    .years
                    .iter()
                    .find(|y| w == **y)
                    .and_then(|y| ui.get(*y))
                    .map(|g| jd(g.selected()));
                if let Some(d) = d {
                    self.selected = d;
                    self.view = View::Month;
                    self.refresh(ui);
                }
            }
            _ => {}
        }
    }
}

impl StatusReport for Calendar {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl Configured for Calendar {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> Standard<'_> {
        Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: ABOUT,
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        {
            let loaded = self.component.reload::<Config>(texts);
            let problem = problem_line(&loaded.problems);
            let reminders = loaded.value.calendar.reminders != self.cfg.calendar.reminders;
            self.cfg = loaded.value;
            if reminders {
                self.apply_reminders(ui);
            }
            self.bind_keys(ui);
            let (first, numbers) = (self.cfg.first_weekday(), self.cfg.calendar.week_numbers);
            for grid in [self.mini, self.month] {
                ui.update(grid, |g| {
                    g.set_week_numbers(numbers) | g.set_first_weekday(first)
                });
            }
            for grid in self.years.clone() {
                ui.update(grid, |g| g.set_first_weekday(first));
            }
            if let Some(p) = problem {
                self.problem(ui, p);
            }
            self.refresh(ui);
        }
    }
}
