use crate::cmd::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::{
    App, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, Event, JobFailed, Layout,
    MESSAGE_CONFIRM, MenuBar, MenuItem, MenuSpec, Message, MessageDialog, Separator, SidebarStack,
    StatusBar, ToolItem, Toolbar, Ui, Waker,
};

use crate::config::{Config, Page};
use crate::moment::{clock_text, until_boundary};
use crate::pages::alarms::{self, AlarmsPage};
use crate::pages::stopwatch::WatchPage;
use crate::pages::timers::{Action, TimersPage};
use crate::pages::world::{self, SharedChooser, WorldPage};
use crate::pages::{self, Ctx};
use crate::recur;
use crate::ring;
use crate::state::{Alarm, Phase, State, Store, Timer, clean_label, new_id};
use crate::stopwatch::{self, Stopwatch};
use crate::units;
use crate::zones::{self, Zone};
use rot_core::config::{LayerTexts, Loaded};
use rot_ui::standard::{Component, problem_line};

const TITLES: [&str; 4] = ["World", "Alarms", "Timers", "Stopwatch"];

impl Page {
    fn index(self) -> usize {
        Page::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }
}

struct Tick(u64);

struct StateChanged;

struct Synced {
    available: bool,
    notes: Vec<String>,
    errors: Vec<String>,
}

struct TimerJob {
    what: String,
    error: Option<String>,
}

struct WakeProbed(Result<(), String>);

enum Target {
    Place(String),
    Alarm(String),
    Timer(String),
}

enum Pending {
    AddPlace(SharedChooser),
    Alarm { base: Alarm, adding: bool },
    Delete(Target),
    Report,
}

const ABOUT: rot_ui::About = rot_ui::about!("Clock", "org.rot.Clock");

pub struct Clock {
    cfg: Config,
    component: Component,
    menu: rot_ui::Id<MenuBar>,
    preferences: Option<Option<String>>,
    store: Option<Store>,
    state: State,
    zones: Option<Rc<Vec<Zone>>>,
    local: TimeZone,
    page: Page,
    visible: bool,

    systemd: bool,
    waker: Option<Waker>,
    generation: u64,
    stopwatch: Stopwatch,
    toolbar: rot_ui::Id<Toolbar>,
    toolbar_view: rot_ui::ToolbarView,
    stack: rot_ui::Id<SidebarStack>,
    status: rot_ui::Id<StatusBar>,
    world: WorldPage,
    alarms: AlarmsPage,
    timers: TimersPage,
    watch: WatchPage,
}

fn unix_ms() -> u128 {
    u128::try_from(Timestamp::now().as_millisecond()).unwrap_or(0)
}

impl Clock {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        page: Option<String>,
        preferences: Option<Option<String>>,
    ) -> Clock {
        let problem = problem_line(&loaded.problems);
        let mut cfg = loaded.value;
        if let Some(p) = page {
            cfg.clock.page = p;
        }
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(rot_ui::Align::Stretch));
        let toolbar_view = rot_ui::ToolbarView::load("clock");
        let menu = ui.add(root, menu_bar(toolbar_view.shown()), Layout::default());
        let toolbar = ui.add(root, Toolbar::new(Vec::new()), Layout::default());
        toolbar_view.apply(ui, toolbar);
        ui.add(root, Separator::horizontal(), Layout::default());
        let stack = ui.add(
            root,
            SidebarStack::new(TITLES),
            Layout::row().align(rot_ui::Align::Stretch).grow(1.0),
        );
        let world = WorldPage::build(ui, stack);
        let alarms = AlarmsPage::build(ui, stack);
        let timers = TimersPage::build(ui, stack);
        let watch = WatchPage::build(ui, stack);
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let (store, state, store_problem) = match Store::open() {
            Ok(mut s) => match s.load() {
                Ok(st) => (Some(s), st, None),
                Err(e) => (Some(s), State::default(), Some(state_problem(&e))),
            },
            Err(e) => (None, State::default(), Some(state_problem(&e))),
        };
        let page = Page::parse(&cfg.clock.page).unwrap_or(Page::World);
        let mut c = Clock {
            cfg,
            component,
            menu,
            preferences,
            store,
            state,
            zones: None,
            local: rot_core::locale::system_zone(),
            page,
            visible: true,
            systemd: true,
            waker: None,
            generation: 0,
            stopwatch: Stopwatch::default(),
            toolbar,
            toolbar_view,
            stack,
            status,
            world,
            alarms,
            timers,
            watch,
        };
        c.bind_keys(ui);
        if let Some(p) = problem.or(store_problem) {
            c.problem(ui, p);
        }
        if ring::player().is_none() {
            ui.update(c.status, |s| {
                s.set_field("sound", "No pw-play: alarms ring without sound")
            });
        }
        c.show_page(ui, page);
        c
    }

    fn now(&self) -> Zoned {
        Timestamp::now().to_zoned(self.local.clone())
    }

    fn zones(&mut self) -> Rc<Vec<Zone>> {
        self.zones
            .get_or_insert_with(|| Rc::new(zones::load()))
            .clone()
    }

    fn update_chrome(&mut self, ui: &mut Ui) {
        let sw = &self.stopwatch;
        let items = match self.page {
            Page::World => vec![
                ToolItem::new(Command::New, "Add place…"),
                ToolItem::new(Command::Delete, "Remove…"),
                ToolItem::separator(),
                ToolItem::new(Command::MoveUp, "Move up"),
                ToolItem::new(Command::MoveDown, "Move down"),
            ],
            Page::Alarms => vec![
                ToolItem::new(Command::New, "New alarm…"),
                ToolItem::new(Command::Edit, "Edit…"),
                ToolItem::new(Command::Toggle, "Turn on or off"),
                ToolItem::separator(),
                ToolItem::new(Command::Delete, "Delete…"),
            ],
            Page::Timers => vec![
                ToolItem::new(Command::New, "New timer"),
                ToolItem::new(Command::StartStop, "Start or pause"),
                ToolItem::new(Command::Reset, "Reset"),
                ToolItem::separator(),
                ToolItem::new(Command::Delete, "Remove…"),
            ],
            Page::Stopwatch => vec![
                ToolItem::new(
                    Command::StartStop,
                    if sw.running() { "Stop" } else { "Start" },
                ),
                ToolItem::new(Command::Lap, "Lap").enabled(sw.running()),
                ToolItem::new(Command::Reset, "Reset").enabled(!sw.is_zero()),
                ToolItem::separator(),
                ToolItem::new(Command::CopyLaps, "Copy laps").enabled(sw.lap_count() > 0),
            ],
        };
        ui.update(self.toolbar, |t| t.set_items(items));
        let page = self.page;
        let (running, laps) = (sw.running(), sw.lap_count() > 0);
        let timing = matches!(page, Page::Timers | Page::Stopwatch);
        ui.update(self.menu, |m| {
            let rules = [
                ("start_stop", timing),
                ("reset", timing),
                ("lap", page == Page::Stopwatch && running),
                ("copy_laps", page == Page::Stopwatch && laps),
                ("edit", page == Page::Alarms),
                ("toggle", page == Page::Alarms),
                ("move_up", page == Page::World),
                ("move_down", page == Page::World),
                ("delete", page != Page::Stopwatch),
            ];
            rules
                .into_iter()
                .fold(false, |c, (cmd, on)| m.set_enabled(cmd, on) | c)
        });
        let now = self.now();
        let summary = match self.page {
            Page::World => rot_core::fmt::count(self.state.places.len(), "place", "places"),
            Page::Alarms => alarms::next_summary(&self.state, &now),
            Page::Timers => pages::timers::summary(&self.state, now.timestamp().as_second()),
            Page::Stopwatch => rot_core::fmt::count(self.stopwatch.lap_count(), "lap", "laps"),
        };
        ui.update(self.status, |s| s.set_field("summary", summary));
    }

    fn show_page(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        ui.update(self.stack, |s| s.set_value(page.index()));
        self.refresh_page(ui);
        self.update_chrome(ui);
        let focus = match page {
            Page::World => Some(self.world.table().id()),
            Page::Alarms => Some(self.alarms.table().id()),
            Page::Timers | Page::Stopwatch => None,
        };
        if focus.is_some() {
            ui.set_focus(focus);
        }
        self.schedule();
    }

    fn refresh_page(&mut self, ui: &mut Ui) {
        let cx = Ctx {
            now: Timestamp::now(),
            local: &self.local,
            cfg: &self.cfg,
            state: &self.state,
            systemd: self.systemd,
        };
        match self.page {
            Page::World => self.world.refresh(ui, &cx),
            Page::Alarms => self.alarms.refresh(ui, &cx),
            Page::Timers => self.timers.refresh(ui, &cx),
            Page::Stopwatch => self.watch.refresh(ui, &self.stopwatch, Instant::now()),
        }
    }

    fn alarm_time(&self, a: &Alarm) -> String {
        clock_text(a.hour, a.minute, 0, self.cfg.time_format(), false)
    }

    fn next_delay(&self) -> Option<Duration> {
        if !self.visible {
            return None;
        }
        let now = unix_ms();
        let minute = Duration::from_secs(60);
        let second = Duration::from_secs(1);
        match self.page {
            Page::World if self.cfg.clock.seconds => Some(until_boundary(now, second)),
            Page::World | Page::Alarms => Some(until_boundary(now, minute)),
            Page::Timers => self
                .state
                .timers
                .iter()
                .any(|t| t.running)
                .then(|| until_boundary(now, second)),
            Page::Stopwatch => self
                .stopwatch
                .running()
                .then_some(Duration::from_millis(10)),
        }
    }

    fn schedule(&mut self) {
        self.generation += 1;
        let (Some(w), Some(d)) = (&self.waker, self.next_delay()) else {
            return;
        };

        w.send_after(d + Duration::from_millis(5), Tick(self.generation));
    }

    fn tick(&mut self, ui: &mut Ui, t: &Tick) {
        if t.0 != self.generation {
            return;
        }
        self.refresh_page(ui);
        if matches!(self.page, Page::Alarms | Page::Timers) {
            self.update_chrome(ui);
        }
        self.schedule();
    }

    fn reload_if_changed(&mut self, ui: &mut Ui) {
        let Some(store) = &mut self.store else { return };
        if !store.changed() {
            return;
        }
        match store.load() {
            Ok(s) => self.state = s,
            Err(e) => self.problem(ui, state_problem(&e)),
        }
    }

    fn change<R>(&mut self, ui: &mut Ui, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let Some(store) = &mut self.store else {
            self.problem(
                ui,
                "Cannot save: the state directory is unknown (HOME is not set).",
            );
            return None;
        };
        match store.update(f) {
            Ok((s, r)) => {
                self.state = s;
                Some(r)
            }
            Err(e) => {
                self.problem(ui, state_problem(&e));
                None
            }
        }
    }

    fn settle(&mut self, ui: &mut Ui) {
        let now = self.now();
        let unix = now.timestamp().as_second();
        let missed: Vec<String> = self
            .state
            .alarms
            .iter()
            .filter(|a| recur::missed(a, &now))
            .map(|a| format!("{} ({})", a.title(), self.alarm_time(a)))
            .collect();
        let stale = self
            .state
            .timers
            .iter()
            .any(|t| t.running && t.phase(unix) == Phase::Finished);
        if missed.is_empty() && !stale {
            return;
        }
        self.change(ui, |s| {
            for a in &mut s.alarms {
                if recur::missed(a, &now) {
                    a.enabled = false;
                }
            }
            for t in &mut s.timers {
                if t.running && t.phase(unix) == Phase::Finished {
                    t.finish();
                }
            }
        });
        if !missed.is_empty() {
            self.say(
                ui,
                format!("Missed while the computer was off: {}.", missed.join(", ")),
            );
        }
    }

    fn sync(&mut self, startup: bool) {
        let Some(w) = &self.waker else { return };
        let alarms = self.state.alarms.clone();
        let timers = self.state.timers.clone();
        let wake = self.cfg.clock.wake_system;
        let now = Timestamp::now().as_second();
        let job = move || {
            if !units::available() {
                return Synced {
                    available: false,
                    notes: Vec::new(),
                    errors: Vec::new(),
                };
            }
            let (mut notes, mut errors) = match units::reconcile(&alarms, wake) {
                Ok(r) => r,
                Err(e) => (Vec::new(), vec![format!("{e:#}")]),
            };
            if startup {
                for t in timers.iter().filter(|t| t.running && t.deadline > now) {
                    if units::countdown_active(&t.id) {
                        continue;
                    }
                    let left = u64::try_from(t.deadline - now).unwrap_or(1);
                    match units::start_countdown(&t.id, left, &t.title()) {
                        Ok(()) => notes.push(format!("Restored the timer {}.", t.title())),
                        Err(e) => {
                            errors.push(format!("Cannot restore the timer {}: {e:#}", t.title()))
                        }
                    }
                }
            }
            Synced {
                available: true,
                notes,
                errors,
            }
        };
        let _ = w.spawn_job("clock-units", job);
    }

    fn synced(&mut self, ui: &mut Ui, s: Synced) {
        self.systemd = s.available;
        let mut lines = s.notes;
        lines.extend(s.errors.iter().cloned());
        match (s.errors.first(), lines.as_slice()) {
            (Some(e), _) => {
                let e = e.clone();
                self.problem(ui, e);
            }
            (None, [one]) => {
                let one = one.clone();
                self.say(ui, one);
            }
            (None, [first, ..]) => {
                let n = rot_core::fmt::count(lines.len(), "alarm change", "alarm changes");
                self.say(ui, format!("{n}. {first}"));
            }
            _ => {}
        }
        if lines.len() > 1 {
            ui.open_dialog_tagged(report_dialog(&lines), Pending::Report);
        }
        if matches!(self.page, Page::Alarms | Page::Timers) {
            self.refresh_page(ui);
        }
    }

    fn timer_job(&mut self, what: &str, job: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
        let Some(w) = &self.waker else { return };
        let what = what.to_owned();
        let _ = w.spawn_job("clock-timer", move || TimerJob {
            error: job().err().map(|e| format!("{e:#}")),
            what,
        });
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
            Command::Refresh => {
                if let Some(s) = &mut self.store {
                    match s.load() {
                        Ok(st) => self.state = st,
                        Err(e) => self.problem(ui, state_problem(&e)),
                    }
                }
                self.sync(false);
                self.refresh_page(ui);
                self.update_chrome(ui);
            }
            Command::Toolbar => self.toolbar_view.toggle(ui, self.toolbar, self.menu),
            Command::New => self.new_item(ui),
            Command::Edit => self.edit_alarm(ui),
            Command::Delete => self.delete(ui),
            Command::Toggle => self.toggle_alarm(ui),
            Command::StartStop => self.start_stop(ui),
            Command::Lap => self.lap(ui),
            Command::Reset => self.reset(ui),
            Command::MoveUp => self.move_place(ui, -1),
            Command::MoveDown => self.move_place(ui, 1),
            Command::Copy => {
                if self.page == Page::Stopwatch {
                    self.copy_laps(ui);
                }
            }
            Command::CopyLaps => self.copy_laps(ui),
            Command::PageWorld => self.show_page(ui, Page::World),
            Command::PageAlarms => self.show_page(ui, Page::Alarms),
            Command::PageTimers => self.show_page(ui, Page::Timers),
            Command::PageStopwatch => self.show_page(ui, Page::Stopwatch),
        }
    }

    fn new_item(&mut self, ui: &mut Ui) {
        match self.page {
            Page::World => {
                let zones = self.zones();
                if zones.is_empty() {
                    self.problem(
                        ui,
                        "Cannot list time zones: /usr/share/zoneinfo/tzdata.zi is missing. Install the tzdata package.",
                    );
                    return;
                }
                let chooser = world::Chooser::new(zones);
                let spec = world::chooser_dialog(&chooser);
                ui.open_dialog_tagged(spec, Pending::AddPlace(chooser));
            }
            Page::Alarms => {
                let a = Alarm {
                    id: new_id(),
                    snooze_minutes: self.cfg.clock.snooze_minutes,
                    ring_minutes: self.cfg.clock.ring_minutes,
                    ..Alarm::default()
                };
                self.alarm_dialog(ui, a, true);
            }
            Page::Timers => self.timers.focus_new(ui),
            Page::Stopwatch => self.say(ui, "The stopwatch has no list to add to."),
        }
    }

    fn alarm_dialog(&mut self, ui: &mut Ui, base: Alarm, adding: bool) {
        let spec = alarms::edit_dialog(&base, self.cfg.time_format(), adding);
        ui.open_dialog_tagged(spec, Pending::Alarm { base, adding });
    }

    fn selected_alarm(&self, ui: &Ui) -> Option<Alarm> {
        let id = self.alarms.selected(ui)?;
        self.state.alarms.iter().find(|a| a.id == id).cloned()
    }

    fn edit_alarm(&mut self, ui: &mut Ui) {
        if self.page != Page::Alarms {
            return;
        }
        match self.selected_alarm(ui) {
            Some(a) => self.alarm_dialog(ui, a, false),
            None => self.say(ui, "Select an alarm to edit."),
        }
    }

    fn toggle_alarm(&mut self, ui: &mut Ui) {
        if self.page != Page::Alarms {
            return;
        }
        let Some(a) = self.selected_alarm(ui) else {
            self.say(ui, "Select an alarm to turn on or off.");
            return;
        };
        let t = alarms::toggled(&a, &self.now());
        let word = if t.enabled { "on" } else { "off" };
        let note = format!("Turned {} {word}.", a.title());
        self.save_alarm(ui, t);
        self.say(ui, note);
    }

    fn save_alarm(&mut self, ui: &mut Ui, a: Alarm) {
        let id = a.id.clone();
        let saved = self.change(ui, |s| match s.alarm_mut(&id) {
            Some(x) => *x = a,
            None => s.alarms.push(a),
        });
        if saved.is_some() {
            self.sync(false);
            self.refresh_page(ui);
            self.update_chrome(ui);
        }
    }

    fn delete(&mut self, ui: &mut Ui) {
        let (title, body, button, line, target) = match self.page {
            Page::World => {
                let Some(z) = self.world.selected(ui) else {
                    self.say(ui, "Select a place to remove.");
                    return;
                };
                (
                    "Remove the place?",
                    "It disappears from the world clocks.",
                    "Remove place",
                    format!("Remove {}", zones::city_of(&z)),
                    Target::Place(z),
                )
            }
            Page::Alarms => {
                let Some(a) = self.selected_alarm(ui) else {
                    self.say(ui, "Select an alarm to delete.");
                    return;
                };
                (
                    "Delete the alarm?",
                    "It will not ring again and cannot be brought back.",
                    "Delete alarm",
                    format!("Delete the alarm {} ({})", a.title(), self.alarm_time(&a)),
                    Target::Alarm(a.id),
                )
            }
            Page::Timers => {
                let Some(t) = self
                    .timers
                    .current(ui)
                    .and_then(|id| self.state.timers.iter().find(|t| t.id == id))
                else {
                    self.say(ui, "Press one of a timer's buttons first to choose it.");
                    return;
                };
                (
                    "Remove the timer?",
                    "It stops and cannot be brought back.",
                    "Remove timer",
                    format!("Remove the timer {}", t.title()),
                    Target::Timer(t.id.clone()),
                )
            }
            Page::Stopwatch => return,
        };
        let spec = MessageDialog::confirm(title, body, button)
            .destructive()
            .change(line);
        ui.open_dialog_tagged(spec.spec(), Pending::Delete(target));
    }

    fn start_stop(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Stopwatch => {
                self.stopwatch.toggle(Instant::now());
                self.stopwatch_changed(ui);
            }
            Page::Timers => match self.timers.current(ui) {
                Some(id) => self.timer_action(ui, &id, Action::Toggle),
                None => self.say(ui, "Press one of a timer's buttons first to choose it."),
            },
            _ => {}
        }
    }

    fn lap(&mut self, ui: &mut Ui) {
        if self.page != Page::Stopwatch {
            return;
        }
        if !self.stopwatch.lap(Instant::now()) {
            self.say(ui, "Nothing to lap: the stopwatch is not running.");
        }
        self.stopwatch_changed(ui);
    }

    fn reset(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Stopwatch => {
                self.stopwatch.reset();
                self.stopwatch_changed(ui);
            }
            Page::Timers => match self.timers.current(ui) {
                Some(id) => self.timer_action(ui, &id, Action::Reset),
                None => self.say(ui, "Press one of a timer's buttons first to choose it."),
            },
            _ => {}
        }
    }

    fn stopwatch_changed(&mut self, ui: &mut Ui) {
        self.refresh_page(ui);
        self.update_chrome(ui);
        self.schedule();
    }

    fn copy_laps(&mut self, ui: &mut Ui) {
        let laps = self.stopwatch.laps();
        if laps.is_empty() {
            self.say(ui, "There are no laps to copy.");
            return;
        }
        ui.set_clipboard(stopwatch::laps_text(&laps));
        let n = rot_core::fmt::count(laps.len(), "lap", "laps");
        self.say(ui, format!("Copied {n}."));
    }

    fn add_place(&mut self, ui: &mut Ui, zone: &str) {
        let name = zone.to_owned();
        let added = self.change(ui, |s| {
            if s.places.contains(&name) {
                false
            } else {
                s.places.push(name);
                true
            }
        });
        match added {
            Some(true) => {
                self.say(ui, format!("Added {}.", zones::city_of(zone)));
                self.refresh_page(ui);
                self.world.select(ui, zone);
                self.update_chrome(ui);
            }
            Some(false) => self.say(
                ui,
                format!("{} is already in the list.", zones::city_of(zone)),
            ),
            None => {}
        }
    }

    fn move_place(&mut self, ui: &mut Ui, by: isize) {
        if self.page != Page::World {
            return;
        }
        let Some(zone) = self.world.selected(ui) else {
            return;
        };
        let Some(i) = self.state.places.iter().position(|p| *p == zone) else {
            return;
        };
        let Some(j) = i
            .checked_add_signed(by)
            .filter(|j| *j < self.state.places.len())
        else {
            return;
        };
        if self.change(ui, |s| s.places.swap(i, j)).is_some() {
            self.refresh_page(ui);
            self.world.select(ui, &zone);
        }
    }

    fn add_timer(&mut self, ui: &mut Ui, secs: u64, label: &str) {
        if secs == 0 {
            self.say(ui, "Set a time first: a timer needs at least one second.");
            return;
        }
        let now = Timestamp::now().as_second();
        let mut t = Timer::new(new_id(), clean_label(label), secs);
        t.start(now);
        let (id, title) = (t.id.clone(), t.title());
        if self.change(ui, |s| s.timers.push(t)).is_some() {
            self.timers.clear_label(ui);
            self.countdown(&id, secs, &title);
            self.timers_changed(ui);
        }
    }

    fn countdown(&mut self, id: &str, secs: u64, title: &str) {
        let (id, title) = (id.to_owned(), title.to_owned());
        self.timer_job("start the timer", move || {
            units::start_countdown(&id, secs, &title)
        });
    }

    fn timer_action(&mut self, ui: &mut Ui, id: &str, a: Action) {
        let now = Timestamp::now().as_second();
        let Some(phase) = self
            .state
            .timers
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.phase(now))
        else {
            return;
        };
        match a {
            Action::Toggle if phase == Phase::Running => {
                let tid = id.to_owned();
                if self
                    .change(ui, |s| s.timer_mut(&tid).map(|t| t.pause(now)))
                    .is_some()
                {
                    self.stop_countdown(id);
                }
            }
            Action::Toggle => {
                let tid = id.to_owned();
                let started = self.change(ui, |s| {
                    s.timer_mut(&tid).map(|t| {
                        t.start(now);
                        (t.remaining(now), t.title())
                    })
                });
                if let Some(Some((left, title))) = started {
                    self.countdown(id, left, &title);
                }
            }
            Action::Reset => {
                let tid = id.to_owned();
                if self
                    .change(ui, |s| s.timer_mut(&tid).map(Timer::reset))
                    .is_some()
                {
                    self.stop_countdown(id);
                }
            }
            Action::Remove => {
                let tid = id.to_owned();
                if self
                    .change(ui, |s| s.timers.retain(|t| t.id != tid))
                    .is_some()
                {
                    self.stop_countdown(id);
                }
            }
        }
        self.timers_changed(ui);
    }

    fn stop_countdown(&mut self, id: &str) {
        let id = id.to_owned();
        self.timer_job("stop the timer", move || {
            units::stop_countdown(&id);
            Ok(())
        });
    }

    fn timers_changed(&mut self, ui: &mut Ui) {
        self.refresh_page(ui);
        self.update_chrome(ui);
        self.schedule();
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, r: DialogResult) {
        let Some(p) = ui.take_dialog_tag::<Pending>(id) else {
            return;
        };
        match p {
            Pending::AddPlace(ch) => {
                if r.is(world::ADD) {
                    let name = ch.borrow().selected().map(str::to_owned);
                    match name {
                        Some(n) => self.add_place(ui, &n),
                        None => self.say(ui, "Choose a place from the list first."),
                    }
                }
            }
            Pending::Alarm { base, adding } => {
                if r.is(alarms::SAVE) {
                    match alarms::alarm_from(&r, &base, &self.now()) {
                        Ok(a) => {
                            let note = format!(
                                "{} {}.",
                                if adding {
                                    "Added the alarm"
                                } else {
                                    "Saved the alarm"
                                },
                                a.title()
                            );
                            self.save_alarm(ui, a);
                            self.say(ui, note);
                        }
                        Err(e) => self.problem(ui, e),
                    }
                }
            }
            Pending::Delete(t) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.delete_confirmed(ui, t);
                }
            }
            Pending::Report => {}
        }
    }

    fn delete_confirmed(&mut self, ui: &mut Ui, t: Target) {
        match t {
            Target::Place(z) => {
                let name = z.clone();
                if self
                    .change(ui, |s| s.places.retain(|p| *p != name))
                    .is_some()
                {
                    self.say(ui, format!("Removed {}.", zones::city_of(&z)));
                    self.refresh_page(ui);
                    self.update_chrome(ui);
                }
            }
            Target::Alarm(id) => {
                let tid = id.clone();
                if self
                    .change(ui, |s| s.alarms.retain(|a| a.id != tid))
                    .is_some()
                {
                    self.say(ui, "Deleted the alarm.");
                    self.sync(false);
                    self.refresh_page(ui);
                    self.update_chrome(ui);
                }
            }
            Target::Timer(id) => self.timer_action(ui, &id, Action::Remove),
        }
    }

    fn dialog_event(&mut self, ui: &mut Ui, did: DialogId, e: Event) {
        let Some(Pending::AddPlace(ch)) = ui.dialog_tag::<Pending>(did) else {
            return;
        };
        let ch = ch.clone();
        self.chooser_event(ui, did, &ch, e);
    }

    fn chooser_event(&mut self, ui: &mut Ui, did: DialogId, ch: &SharedChooser, e: Event) {
        match e {
            Event::Changed(w) if ch.borrow().search_id() == Some(w) => {
                let ch = ch.clone();
                ui.update_dialog(did, move |dui| ch.borrow_mut().apply_filter(dui));
            }
            Event::RowSelected(w, key) if ch.borrow().table_id() == Some(w) => {
                ch.borrow_mut().select_key(key);
            }
            Event::RowActivated(w, key) if ch.borrow().table_id() == Some(w) => {
                let name = ch.borrow().name_of_key(key);
                if let Some(n) = name {
                    ui.close_dialog(did);
                    self.add_place(ui, &n);
                }
            }
            _ => {}
        }
    }

    fn wake_probed(&mut self, ui: &mut Ui, r: WakeProbed) {
        if let Err(e) = r.0 {
            self.problem(
                ui,
                format!(
                    "clock.wake_system: cannot wake the computer for alarms: {e}. The user manager may not set wake alarms; alarms ring only while the computer is awake."
                ),
            );
        }
    }
}

fn state_problem(e: &anyhow::Error) -> String {
    format!("Cannot use the clock state: {e:#}. Fix or remove ~/.local/state/rot/clock/state.toml.")
}

fn report_dialog(lines: &[String]) -> DialogSpec {
    DialogSpec::new("Alarm changes", DialogBody::Text(lines.join("\n"))).button(DialogButton::new(
        0,
        "Close",
        rot_ui::ButtonRole::Cancel,
    ))
}

fn menu_bar(toolbar: bool) -> MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        file: vec![MenuItem::new("New…", Command::New)],
        edit: vec![
            MenuItem::new("Delete…", Command::Delete),
            MenuItem::new("Copy laps", Command::CopyLaps),
        ],
        view: vec![
            MenuItem::new("World", Command::PageWorld),
            MenuItem::new("Alarms", Command::PageAlarms),
            MenuItem::new("Timers", Command::PageTimers),
            MenuItem::new("Stopwatch", Command::PageStopwatch),
            MenuItem::separator(),
            MenuItem::new("Refresh", Command::Refresh),
        ],
        menus: vec![(
            "Clock".to_owned(),
            vec![
                MenuItem::new("Start or stop", Command::StartStop),
                MenuItem::new("Lap", Command::Lap),
                MenuItem::new("Reset", Command::Reset),
                MenuItem::separator(),
                MenuItem::new("Edit alarm…", Command::Edit),
                MenuItem::new("Turn alarm on or off", Command::Toggle),
                MenuItem::separator(),
                MenuItem::new("Move place up", Command::MoveUp),
                MenuItem::new("Move place down", Command::MoveDown),
            ],
        )],
        toolbar: Some(toolbar),
        ..MenuSpec::default()
    })
}

impl App for Clock {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        if let Some(store) = &self.store {
            let w = waker.clone();
            if let Err(e) = store.watch(move || w.send(StateChanged)) {
                self.problem(
                    ui,
                    format!("Cannot watch the state file for changes: {e:#}"),
                );
            }
        }
        self.waker = Some(waker);
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
        self.settle(ui);
        self.sync(true);
        self.refresh_page(ui);
        self.update_chrome(ui);
        self.schedule();
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Tick>() {
            Ok(t) => return self.tick(ui, &t),
            Err(m) => m,
        };
        let msg = match msg.downcast::<StateChanged>() {
            Ok(_) => {
                self.reload_if_changed(ui);
                self.refresh_page(ui);
                self.update_chrome(ui);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Synced>() {
            Ok(s) => return self.synced(ui, *s),
            Err(m) => m,
        };
        let msg = match msg.downcast::<TimerJob>() {
            Ok(j) => {
                if let Some(e) = j.error {
                    self.problem(
                        ui,
                        format!("Cannot {}: {e}. The timer shows but will not ring.", j.what),
                    );
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<WakeProbed>() {
            Ok(r) => return self.wake_probed(ui, *r),
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => ui.quit(),
            Event::Visible(v) => {
                self.visible = v;
                if v {
                    self.reload_if_changed(ui);
                    self.refresh_page(ui);
                }
                self.schedule();
            }
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::Dialog(id, inner) => self.dialog_event(ui, id, *inner),
            Event::SelectionChanged(w, i) if w == self.stack => {
                if let Some(p) = Page::ALL.get(i) {
                    self.show_page(ui, *p);
                }
            }
            Event::RowActivated(w, key) if w == self.alarms.table() => {
                if let Some(id) = self.alarms.id_of_key(ui, key)
                    && let Some(a) = self.state.alarms.iter().find(|a| a.id == id).cloned()
                {
                    self.alarm_dialog(ui, a, false);
                }
            }
            Event::Clicked(w) => {
                if let Some(secs) = self.timers.preset_of(w) {
                    self.add_timer(ui, secs, "");
                } else if self.timers.is_start(w) {
                    let (secs, label) = self.timers.custom(ui);
                    self.add_timer(ui, secs, &label);
                } else if let Some((id, a)) = self.timers.action_of(w) {
                    self.timer_action(ui, &id, a);
                } else if self.watch.is_start(w) {
                    self.start_stop_watch(ui);
                } else if self.watch.is_lap(w) {
                    self.lap(ui);
                } else if self.watch.is_reset(w) {
                    self.reset(ui);
                }
            }
            Event::Submitted(w) if self.timers.is_label(w) => {
                let (secs, label) = self.timers.custom(ui);
                self.add_timer(ui, secs, &label);
            }
            _ => {}
        }
    }
}

impl Clock {
    fn start_stop_watch(&mut self, ui: &mut Ui) {
        self.stopwatch.toggle(Instant::now());
        self.stopwatch_changed(ui);
    }
}

impl StatusReport for Clock {
    fn status_bar(&self) -> rot_ui::Id<rot_ui::StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Clock {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: ABOUT,
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let wake_changed = loaded.value.clock.wake_system != self.cfg.clock.wake_system;
        self.cfg = loaded.value;
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
        if wake_changed {
            if self.cfg.clock.wake_system
                && let Some(w) = self.waker.clone()
            {
                let _ = w.spawn_job("clock-wake-probe", || {
                    WakeProbed(units::probe_wake_system().map_err(|e| format!("{e:#}")))
                });
            }
            self.sync(false);
        }
        self.refresh_page(ui);
        self.update_chrome(ui);
        self.schedule();
    }
}
