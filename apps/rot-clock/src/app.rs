//! The window: menu bar, toolbar, the four pages as a sidebar stack (built
//! once, kept while hidden, updated in place) and the status bar.
//!
//! The app owns the data (`State`, the stopwatch). Alarms and timers are
//! systemd units: this window only edits and shows them, and reconciles the
//! unit files with the state at start and after every change.

use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use rot_ui::{
    App, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, Event, JobFailed, Layout,
    MESSAGE_CONFIRM, MenuBar, MenuItem, MenuSpec, Message, MessageDialog, Separator, SidebarStack,
    StatusBar, Tone, ToolItem, Toolbar, Ui, Waker,
};

use crate::config::{self, Config};
use crate::moment::{clock_text, until_boundary};
use crate::pages::alarms::{self, AlarmsPage};
use crate::pages::stopwatch::WatchPage;
use crate::pages::timers::{Action, TimersPage};
use crate::pages::world::{self, SharedChooser, WorldPage};
use crate::pages::{self, Ctx};
use crate::prefs::{self, Change};
use crate::recur;
use crate::ring;
use crate::state::{Alarm, Phase, State, Store, Timer, clean_label, new_id};
use crate::stopwatch::{self, Stopwatch};
use crate::units;
use crate::zones::{self, Zone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    World,
    Alarms,
    Timers,
    Stopwatch,
}

const PAGES: [Page; 4] = [Page::World, Page::Alarms, Page::Timers, Page::Stopwatch];
const TITLES: [&str; 4] = ["World", "Alarms", "Timers", "Stopwatch"];

impl Page {
    fn index(self) -> usize {
        PAGES.iter().position(|p| *p == self).unwrap_or(0)
    }

    fn named(name: &str) -> Page {
        config::PAGES
            .iter()
            .position(|p| *p == name)
            .and_then(|i| PAGES.get(i).copied())
            .unwrap_or(Page::World)
    }
}

// ── messages from workers and timers ────────────────────────────────────────

/// The page tick `0` is the newest; older ones are ignored.
struct Tick(u64);

/// The state file's directory changed.
struct StateChanged;

/// A unit sync finished.
struct Synced {
    available: bool,
    notes: Vec<String>,
    errors: Vec<String>,
}

/// A systemd call for a timer finished.
struct TimerJob {
    what: String,
    error: Option<String>,
}

/// A preference to write, read from the dialog.
struct PrefSet {
    key: &'static str,
    value: String,
}

/// Whether wake alarms may be set.
struct WakeProbed(Result<(), String>);

// ── what an open dialog is about ────────────────────────────────────────────

enum Target {
    Place(String),
    Alarm(String),
    Timer(String),
}

enum Pending {
    AddPlace(SharedChooser),
    Alarm { base: Alarm, adding: bool },
    Delete(Target),
    Prefs(prefs::Shared),
    Report,
}

pub struct Clock {
    cfg: Config,
    store: Option<Store>,
    state: State,
    zones: Option<Rc<Vec<Zone>>>,
    local: TimeZone,
    page: Page,
    visible: bool,
    /// A systemd user manager answers (until a sync says otherwise).
    systemd: bool,
    waker: Option<Waker>,
    generation: u64,
    stopwatch: Stopwatch,
    prefs_dialog: Option<DialogId>,
    toolbar: rot_ui::Id<Toolbar>,
    stack: rot_ui::Id<SidebarStack>,
    status: rot_ui::Id<StatusBar>,
    world: WorldPage,
    alarms: AlarmsPage,
    timers: TimersPage,
    watch: WatchPage,
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

impl Clock {
    pub fn build(ui: &mut Ui, cfg: Config, problem: Option<String>) -> Clock {
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(rot_ui::Align::Stretch));
        ui.add(root, menu_bar(), Layout::default());
        let toolbar = ui.add(root, Toolbar::new(Vec::new()), Layout::default());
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
        let page = Page::named(&cfg.clock.page);
        let mut c = Clock {
            cfg,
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
            prefs_dialog: None,
            toolbar,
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

    // ── chrome ──────────────────────────────────────────────────────────

    fn bind_keys(&mut self, ui: &mut Ui) {
        let errors = rot_ui::bind_keys(ui, &self.cfg.keys, config::KEYS);
        if !errors.is_empty() {
            let msg = format!("{}: {}", config::FILE, errors.join("; "));
            self.problem(ui, msg);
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

    fn now(&self) -> Zoned {
        Timestamp::now().to_zoned(self.local.clone())
    }

    fn zones(&mut self) -> Rc<Vec<Zone>> {
        self.zones
            .get_or_insert_with(|| Rc::new(zones::load()))
            .clone()
    }

    /// Toolbar and the status bar's summary for the shown page.
    fn update_chrome(&mut self, ui: &mut Ui) {
        let sw = &self.stopwatch;
        let items = match self.page {
            Page::World => vec![
                ToolItem::new("new", "Add place…"),
                ToolItem::new("delete", "Remove…"),
                ToolItem::separator(),
                ToolItem::new("move_up", "Move up"),
                ToolItem::new("move_down", "Move down"),
            ],
            Page::Alarms => vec![
                ToolItem::new("new", "New alarm…"),
                ToolItem::new("edit", "Edit…"),
                ToolItem::new("toggle", "Turn on or off"),
                ToolItem::separator(),
                ToolItem::new("delete", "Delete…"),
            ],
            Page::Timers => vec![
                ToolItem::new("new", "New timer"),
                ToolItem::new("start_stop", "Start or pause"),
                ToolItem::new("reset", "Reset"),
                ToolItem::separator(),
                ToolItem::new("delete", "Remove…"),
            ],
            Page::Stopwatch => vec![
                ToolItem::new("start_stop", if sw.running() { "Stop" } else { "Start" }),
                ToolItem::new("lap", "Lap").enabled(sw.running()),
                ToolItem::new("reset", "Reset").enabled(!sw.is_zero()),
                ToolItem::separator(),
                ToolItem::new("copy_laps", "Copy laps").enabled(sw.lap_count() > 0),
            ],
        };
        ui.update(self.toolbar, |t| t.set_items(items));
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

    /// When `a` rings, as the user's time format writes it.
    fn alarm_time(&self, a: &Alarm) -> String {
        clock_text(a.hour, a.minute, 0, self.cfg.time_format(), false)
    }

    // ── ticking ─────────────────────────────────────────────────────────

    /// How long until the shown page next changes: whole minutes for the
    /// clock and the alarm list, whole seconds for seconds and running
    /// timers, 10 ms for a running stopwatch; nothing while hidden.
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

    /// (Re)start the one tick: an older one still in flight is ignored.
    fn schedule(&mut self) {
        self.generation += 1;
        let (Some(w), Some(d)) = (&self.waker, self.next_delay()) else {
            return;
        };
        // A few ms past the boundary, so the clock reads the new second.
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

    /// Pick up what ring mode wrote (a one-shot alarm turned off, a timer
    /// that finished).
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

    // ── state ───────────────────────────────────────────────────────────

    /// Change the state under the lock; `None` (and a message) when it
    /// cannot be saved.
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

    /// At start: one-shot alarms that were missed while the computer was
    /// off, and timers that ran out meanwhile, are settled.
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

    /// Bring the alarm units in line with the state (and, at start, restore
    /// the countdowns of timers that were running).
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

    // ── commands ────────────────────────────────────────────────────────

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" | "close" => ui.quit(),
            "help" => {
                ui.open_dialog(rot_ui::standard::help_dialog("Clock", crate::USAGE));
            }
            "about" => {
                ui.open_dialog(rot_ui::standard::about_dialog(
                    "Rot Clock",
                    env!("CARGO_PKG_VERSION"),
                    "World clocks, alarms, timers and a stopwatch.",
                ));
            }
            "preferences" => self.preferences(ui),
            "refresh" => {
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
            "new" => self.new_item(ui),
            "edit" => self.edit_alarm(ui),
            "delete" => self.delete(ui),
            "toggle" => self.toggle_alarm(ui),
            "start_stop" => self.start_stop(ui),
            "lap" => self.lap(ui),
            "reset" => self.reset(ui),
            "move_up" => self.move_place(ui, -1),
            "move_down" => self.move_place(ui, 1),
            "copy" if self.page == Page::Stopwatch => self.copy_laps(ui),
            "copy_laps" => self.copy_laps(ui),
            _ => {
                if let Some(i) = c
                    .strip_prefix("page.")
                    .and_then(|n| config::PAGES.iter().position(|p| *p == n))
                    && let Some(p) = PAGES.get(i)
                {
                    self.show_page(ui, *p);
                }
            }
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
        let spec = MessageDialog::confirm(title, body, button).change(line);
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

    // ── places ──────────────────────────────────────────────────────────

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

    // ── timers ──────────────────────────────────────────────────────────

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

    /// Start the systemd countdown for a running timer.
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

    // ── dialogs ─────────────────────────────────────────────────────────

    fn preferences(&mut self, ui: &mut Ui) {
        if self.prefs_dialog.is_some() {
            self.say(ui, "The preferences are already open.");
            return;
        }
        let ids = prefs::shared();
        let spec = prefs::dialog(&self.cfg, &ids);
        self.prefs_dialog = Some(ui.open_dialog_tagged(spec, Pending::Prefs(ids)));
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
            Pending::Prefs(_) => self.prefs_dialog = None,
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

    /// An event of a widget inside an open dialog.
    fn dialog_event(&mut self, ui: &mut Ui, did: DialogId, e: Event) {
        enum Which {
            Chooser(SharedChooser),
            Prefs(prefs::Shared),
        }
        let which = match ui.dialog_tag::<Pending>(did) {
            Some(Pending::AddPlace(c)) => Which::Chooser(c.clone()),
            Some(Pending::Prefs(p)) => Which::Prefs(p.clone()),
            _ => return,
        };
        match which {
            Which::Chooser(ch) => self.chooser_event(ui, did, &ch, e),
            Which::Prefs(ids) => self.prefs_event(ui, did, &ids, &e),
        }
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

    fn prefs_event(&mut self, ui: &mut Ui, did: DialogId, ids: &prefs::Shared, e: &Event) {
        let Some(change) = prefs::change(&ids.borrow(), e) else {
            return;
        };
        let Some(w) = self.waker.clone() else { return };
        match change {
            Change::Set(key, value) => self.write_pref(ui, key, &value),
            Change::Spin(key, id) => ui.update_dialog(did, move |dui| {
                if let Some(s) = dui.get(id) {
                    w.send(PrefSet {
                        key,
                        value: format!("{}", s.value().round() as i64),
                    });
                }
            }),
            Change::Text(key, id) => ui.update_dialog(did, move |dui| {
                if let Some(t) = dui.get(id) {
                    w.send(PrefSet {
                        key,
                        value: prefs::toml_string(t.value()),
                    });
                }
            }),
            Change::Wake(false) => self.write_pref(ui, "wake_system", "false"),
            Change::Wake(true) => {
                let _ = w.spawn_job("clock-wake-probe", || {
                    WakeProbed(units::probe_wake_system().map_err(|e| format!("{e:#}")))
                });
            }
        }
    }

    fn write_pref(&mut self, ui: &mut Ui, key: &str, value: &str) {
        if let Err(e) = config::set(key, value) {
            self.problem(ui, format!("Cannot save the preference: {e:#}."));
        }
    }

    fn wake_probed(&mut self, ui: &mut Ui, r: WakeProbed) {
        match r.0 {
            Ok(()) => self.write_pref(ui, "wake_system", "true"),
            Err(e) => {
                self.problem(
                    ui,
                    format!(
                        "Cannot wake the computer for alarms: {e}. The user manager may not set wake alarms; alarms ring only while the computer is awake."
                    ),
                );
                let sw = self
                    .prefs_dialog
                    .and_then(|did| match ui.dialog_tag::<Pending>(did) {
                        Some(Pending::Prefs(ids)) => {
                            prefs::wake_switch(&ids.borrow()).map(|s| (did, s))
                        }
                        _ => None,
                    });
                if let Some((did, sw)) = sw {
                    ui.update_dialog(did, move |dui| {
                        dui.update(sw, |s| s.set_value(false));
                    });
                }
            }
        }
    }

    fn reload_config(&mut self, ui: &mut Ui) {
        let (cfg, problem) = rot_ui::load_config(config::load, Some(self.cfg.clone()));
        let wake_changed = cfg.clock.wake_system != self.cfg.clock.wake_system;
        self.cfg = cfg;
        match problem {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, format!("{} reloaded.", config::FILE)),
        }
        self.bind_keys(ui);
        if wake_changed {
            self.sync(false);
        }
        self.refresh_page(ui);
        self.update_chrome(ui);
        self.schedule();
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

fn menu_bar() -> MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        file: vec![MenuItem::new("&New…", "new")],
        edit: vec![
            MenuItem::new("&Delete…", "delete"),
            MenuItem::new("Copy &laps", "copy_laps"),
        ],
        view: vec![
            MenuItem::new("&World", "page.world"),
            MenuItem::new("&Alarms", "page.alarms"),
            MenuItem::new("&Timers", "page.timers"),
            MenuItem::new("&Stopwatch", "page.stopwatch"),
            MenuItem::separator(),
            MenuItem::new("&Refresh", "refresh"),
        ],
        menus: vec![(
            "&Clock".to_owned(),
            vec![
                MenuItem::new("&Start or stop", "start_stop"),
                MenuItem::new("&Lap", "lap"),
                MenuItem::new("&Reset", "reset"),
                MenuItem::separator(),
                MenuItem::new("&Edit alarm…", "edit"),
                MenuItem::new("Turn alarm on or &off", "toggle"),
                MenuItem::separator(),
                MenuItem::new("Move place &up", "move_up"),
                MenuItem::new("Move place &down", "move_down"),
            ],
        )],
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
        let msg = match msg.downcast::<PrefSet>() {
            Ok(p) => return self.write_pref(ui, p.key, &p.value),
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

    fn config_changed(&mut self, ui: &mut Ui, name: &str) {
        if name == config::FILE {
            self.reload_config(ui);
        }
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
                if let Some(p) = PAGES.get(i) {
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
    /// The stopwatch's Start/Stop button works whichever page has the keys.
    fn start_stop_watch(&mut self, ui: &mut Ui) {
        self.stopwatch.toggle(Instant::now());
        self.stopwatch_changed(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_found_by_their_config_names() {
        for (i, name) in config::PAGES.iter().enumerate() {
            assert_eq!(Page::named(name).index(), i);
        }
        assert_eq!(Page::named("nonsense"), Page::World);
        assert_eq!(TITLES.len(), PAGES.len());
    }
}
