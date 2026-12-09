//! The window: menu bar, search field, the categories as pages of a sidebar
//! stack (built once, updated in place) plus one page for search results,
//! and the status bar. Everything shown comes from [`crate::model`]; this
//! file only turns items into widgets and widget events into writes.

use std::time::Duration;

use anyhow::{Result, anyhow};
use rot_sys::secret::Secret;
use rot_ui::{
    Align, App, Button, ComboBox, Container, DialogId, DialogResult, Event, Id, JobFailed, Label,
    Layout, List, ListRow, LookOverride, MESSAGE_CONFIRM, MenuItem, MenuSpec, Message,
    MessageDialog, RadioGroup, SearchField, Separator, SidebarStack, Space, SpinBox, StatusBar,
    Switch, TextInput, Tone, Track, Ui, Waker, WidgetId, Wire,
};

use crate::backends::bluez::{AgentEvent, Answer, AskKind};
use crate::backends::bus::{self, Svc};
use crate::backends::outputs::Cmd as OutCmd;
use crate::backends::{audio, login, mime, outputs, users};
use crate::config::{self, Config};
use crate::debounce::{self, Debounce};
use crate::dialogs;
use crate::live::{Feed, Op, Update};
use crate::model::{self, Action, Control, Item, Kind, Page, State, Toggle};
use crate::pages::about::About;
use crate::pages::displays::{self, Applied, DisplayState, KEEP_SECONDS, Reverter};
use crate::pages::updates::NewsItem;
use crate::pages::{
    self, Data, about, appearance, bluetooth, defaults, login as login_page, network,
    power as power_page, sound, updates, users as users_page,
};
use crate::store::{self, Env, Layers, Target};
use crate::sys::{self, TimerState};
use rot_core::pacman::Recorded;

enum Ctl {
    Combo(Id<ComboBox>),
    Radio(Id<RadioGroup>),
    Spin(Id<SpinBox>),
    Switch(Id<Switch>),
    Text(Id<TextInput>),
    Button(Id<Button>),
    /// A button and an optional second one.
    Do(Id<Button>, Option<Id<Button>>),
    Rows {
        filter: Option<Id<TextInput>>,
        list: Option<Id<List>>,
    },
    /// Read-only text.
    Value(Id<Label>),
    /// Nothing to operate (an empty list, a setting without a control).
    Static,
}

impl Ctl {
    fn is(&self, w: WidgetId) -> bool {
        match self {
            Ctl::Combo(i) => i.id() == w,
            Ctl::Radio(i) => i.id() == w,
            Ctl::Spin(i) => i.id() == w,
            Ctl::Switch(i) => i.id() == w,
            Ctl::Text(i) => i.id() == w,
            Ctl::Button(i) => i.id() == w,
            Ctl::Do(a, b) => a.id() == w || b.is_some_and(|b| b.id() == w),
            Ctl::Rows { filter, .. } => filter.is_some_and(|f| f.id() == w),
            Ctl::Value(_) | Ctl::Static => false,
        }
    }

    /// Every focusable widget of the control, in tab order.
    fn focusable(&self) -> Vec<WidgetId> {
        match self {
            Ctl::Combo(i) => vec![i.id()],
            Ctl::Radio(i) => vec![i.id()],
            Ctl::Spin(i) => vec![i.id()],
            Ctl::Switch(i) => vec![i.id()],
            Ctl::Text(i) => vec![i.id()],
            Ctl::Button(i) => vec![i.id()],
            Ctl::Do(a, b) => [Some(a.id()), b.map(|b| b.id())]
                .into_iter()
                .flatten()
                .collect(),
            Ctl::Rows { filter, list } => [filter.map(|f| f.id()), list.map(|l| l.id())]
                .into_iter()
                .flatten()
                .collect(),
            Ctl::Value(_) | Ctl::Static => Vec::new(),
        }
    }
}

/// An item on screen and the widgets that edit it.
struct Shown {
    item: Item,
    ctl: Ctl,
    reset: Option<Id<Button>>,
}

impl Shown {
    /// The control's focusable widgets, then its Reset button.
    fn focusable(&self) -> Vec<WidgetId> {
        let mut w = self.ctl.focusable();
        w.extend(self.reset.map(|r| r.id()));
        w
    }
}

/// One page of the stack: the container its sections live in, what is
/// built in it and the shape of that (see [`Settings::refresh_view`]).
struct View {
    content: Id<Container>,
    shown: Vec<Shown>,
    shape: Vec<String>,
}

/// What runs after a successful write, so tests can leave the system alone.
type AfterWrite = fn(&Env, Target) -> Result<(), String>;

fn after_write(env: &Env, target: Target) -> Result<(), String> {
    match target {
        Target::Rot => sys::theme_apply(),
        Target::Wm => match &env.wm_sock {
            Some(s) => sys::wm_reload(s),
            None => Ok(()),
        },
    }
}

/// What runs a live control's action, so tests can leave the system alone.
type Act = fn(&Op, Option<&Secret>) -> Result<(), String>;

/// Run one action on whoever owns it.
fn act(op: &Op, secret: Option<&Secret>) -> Result<(), String> {
    match op {
        Op::AudioDefault { .. } | Op::AudioVolume { .. } | Op::AudioMute { .. } => audio::act(op),
        Op::MimeDefault { .. } => mime::act(op),
        Op::UserPassword => users::change_password(),
        Op::LoginSession { .. } | Op::LoginFlag { .. } => login::act(op),
        // D-Bus actions go to the worker (`Settings::act_async`).
        _ => {
            let _ = secret;
            Err("The D-Bus worker is not running.".into())
        }
    }
}

/// What a dialog of the Users page is for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FormKind {
    FullName { user: String },
    AddUser,
    RemoveUser { user: String, uid: u32 },
}

/// What an open dialog is about: the tag it is opened with and taken back
/// from when it closes.
enum Ask {
    /// The Wi-Fi password for this connect.
    Wifi(Op),
    /// A Bluetooth pairing question (the agent's request id).
    Bluetooth {
        id: u64,
        kind: AskKind,
    },
    Form(FormKind),
    /// "Keep these display settings?" for the apply with this token.
    Keep(u64),
}

/// Backends started by opening their page, and the way back to them.
#[derive(Default)]
struct Started {
    audio: Option<rot_desktop::audio::Reader>,
    /// The one D-Bus worker (network, power, Bluetooth).
    bus: Option<bus::Handle>,
    mime: bool,
    users: bool,
    login: bool,
    /// Sends a command to the output-management client; false when it is
    /// not available.
    outputs: Option<Box<dyn Fn(OutCmd) -> bool>>,
}

/// A slow thing that runs on a worker thread; the control that started it
/// shows a busy state until its result message arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Updates,
    News,
    About,
    Timer,
    Open,
}

/// What worker threads and timers send back to the UI thread.
enum Msg {
    /// The quiet time of a continuous control ended (see [`Debounce`]).
    Debounce {
        key: String,
        seq: u64,
    },
    Applied {
        target: Target,
        label: String,
        result: Result<(), String>,
    },
    /// A setting was written (or reset) on a worker; `layers` is the files
    /// as they are afterwards when something changed.
    Written {
        target: Target,
        label: String,
        result: Result<bool, String>,
        layers: Option<(Result<Layers, String>, Result<Layers, String>)>,
        /// Show the stored values again when the write failed / changed
        /// nothing (the control may hold what was refused).
        refresh_on_err: bool,
        refresh_on_same: bool,
        /// Said when the write changed nothing.
        same_note: Option<&'static str>,
    },
    Updates {
        pending: Result<Recorded, String>,
        timer: Result<TimerState, String>,
    },
    News(Result<Vec<NewsItem>, String>),
    About(Result<About, String>),
    Timer {
        on: bool,
        set: Result<(), String>,
        state: Result<TimerState, String>,
    },
    Opened(Result<(), String>),
    /// From a backend thread of a live page.
    Live(Update),
    /// The time to keep new display settings ran out.
    KeepTimeout {
        token: u64,
    },
}

fn job_of(kind: &Kind) -> Option<Job> {
    match kind {
        Kind::Action { action, .. } => match action {
            Action::EditWmToml => Some(Job::Open),
            Action::ReloadUpdates => Some(Job::Updates),
            Action::ShowNews => Some(Job::News),
            Action::CopyAbout => None,
        },
        Kind::Switch {
            toggle: Toggle::UpdateTimer,
            ..
        } => Some(Job::Timer),
        _ => None,
    }
}

pub struct Settings {
    env: Env,
    data: Data,
    pages: Vec<Page>,
    current: usize,
    rot: Layers,
    wm: Layers,
    stack: Id<SidebarStack>,
    search: Id<SearchField>,
    status: Id<StatusBar>,
    /// One view per page, then the search results.
    views: Vec<View>,
    query: String,
    /// Who wrote the status line; a result clears only its own message.
    status_owner: Option<&'static str>,
    after_write: AfterWrite,
    /// Set by `App::start`; before that (tests) jobs run inline.
    waker: Option<Waker>,
    debounce: Debounce<State>,
    jobs: Vec<Job>,
    /// Targets whose `after_write` is running, and those that changed again
    /// meanwhile (one more run follows; runs never overlap).
    applying: Vec<Target>,
    reapply: Vec<Target>,
    /// Quit was requested while work was in flight.
    quitting: bool,
    act: Act,
    started: Started,
    reverter: Reverter,
    /// The "Keep these settings?" dialog and the apply it belongs to (its
    /// tag says the same; this one lets a timeout close it).
    keep: Option<(DialogId, u64)>,
    /// Open Bluetooth questions by agent request id (BlueZ may cancel one).
    bt_open: Vec<(u64, DialogId)>,
    /// A Login change is waiting for polkit or the installer.
    login_busy: bool,
    config: Config,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Settings {
    pub fn build(ui: &mut Ui, env: Env, open: Option<&str>) -> Result<Settings> {
        let data = Data {
            palettes: appearance::palette_choices(&env),
            ..Data::default()
        };
        let pages = pages::build_all(&env, &data);
        let current = match open {
            None => 0,
            Some(p) => pages.iter().position(|x| x.id == p).ok_or_else(|| {
                anyhow!(
                    "no page named {p:?} (pages: {})",
                    pages.iter().map(|x| x.id).collect::<Vec<_>>().join(", ")
                )
            })?,
        };

        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                view: vec![
                    MenuItem::new("&Search settings", "find"),
                    MenuItem::separator(),
                    MenuItem::new("&Previous category", "prev-category"),
                    MenuItem::new("&Next category", "next-category"),
                ],
                no_preferences: true,
                ..MenuSpec::default()
            }),
            Layout::default(),
        );
        let bar = ui.add(
            root,
            Container::new(),
            Layout::row().align(Align::Center).pad(Space::Sm),
        );
        let search = ui.add(
            bar,
            SearchField::new().placeholder("Search settings (Ctrl+F)"),
            Layout::default().grow(1.0),
        );
        let titles: Vec<&str> = pages
            .iter()
            .map(|p| p.title)
            .chain(["Search results"])
            .collect();
        let stack = ui.add(
            root,
            SidebarStack::new(titles).fixed_width(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let views = (0..=pages.len())
            .map(|_| View {
                content: ui.add(
                    stack,
                    Container::new(),
                    Layout::scroll()
                        .gap(Space::Lg)
                        .pad_xy(Space::Md, Space::Sm)
                        .grow(1.0),
                ),
                shown: Vec::new(),
                shape: Vec::new(),
            })
            .collect();
        ui.update(stack, |s| s.set_filter(Some((0..pages.len()).collect())));
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let (config, config_problem) = rot_ui::load_config(config::load, None);
        let mut s = Settings {
            env,
            data,
            pages,
            current,
            rot: Layers::default(),
            wm: Layers::default(),
            stack,
            search,
            status,
            views,
            query: String::new(),
            status_owner: None,
            after_write,
            waker: None,
            debounce: Debounce::default(),
            jobs: Vec::new(),
            applying: Vec::new(),
            reapply: Vec::new(),
            quitting: false,
            act,
            started: Started::default(),
            reverter: Reverter::default(),
            keep: None,
            bt_open: Vec::new(),
            login_busy: false,
            config,
        };
        let layers_problem = s.reload_layers();
        for v in 0..s.views.len() {
            s.refresh_view(ui, v);
        }
        ui.update(stack, |w| w.set_value(current));
        s.bind_keys(ui);
        // Page data loads in `App::start`, once there is a loop to deliver it.
        if let Some(p) = config_problem.or(layers_problem) {
            s.say(ui, &p, true);
        }
        ui.set_focus(Some(stack.id()));
        Ok(s)
    }

    /// Bind the standard and Settings' own commands with the user's `[keys]`.
    fn bind_keys(&mut self, ui: &mut Ui) {
        let errors = rot_ui::bind_keys(ui, &self.config.keys, config::KEYS);
        if !errors.is_empty() {
            let msg = format!("{}: {}", config::FILE, errors.join("; "));
            self.say(ui, &msg, true);
        }
    }

    /// Re-read both config files; returns a problem to show.
    fn reload_layers(&mut self) -> Option<String> {
        let mut problem = None;
        match Layers::load(&self.env, Target::Rot) {
            Ok(l) => self.rot = l,
            Err(e) => problem = Some(e),
        }
        match Layers::load(&self.env, Target::Wm) {
            Ok(l) => self.wm = l,
            Err(e) => problem = problem.or(Some(e)),
        }
        problem
    }

    fn layers(&self, t: Target) -> &Layers {
        match t {
            Target::Rot => &self.rot,
            Target::Wm => &self.wm,
        }
    }

    /// The view that is on screen: the search results while there is a
    /// query, else the current page.
    fn active(&self) -> usize {
        if self.query.trim().is_empty() {
            self.current
        } else {
            self.pages.len()
        }
    }

    fn shown(&self) -> &[Shown] {
        self.views
            .get(self.active())
            .map_or(&[], |v| v.shown.as_slice())
    }

    fn shown_at(&self, idx: usize) -> Option<&Shown> {
        self.shown().get(idx)
    }

    /// Show `msg` on behalf of `owner` (None: the user's own action).
    fn say_as(&mut self, ui: &mut Ui, owner: Option<&'static str>, msg: &str, error: bool) {
        self.status_owner = owner;
        let text = one_line(msg);
        let tone = if error { Tone::Urgent } else { Tone::Normal };
        ui.update(self.status, |s| {
            if text.is_empty() {
                s.clear_message()
            } else {
                s.set_message(text, tone)
            }
        });
    }

    /// Clear the status line only if `owner` wrote what it shows.
    fn clear_as(&mut self, ui: &mut Ui, owner: &'static str) {
        if self.status_owner == Some(owner) {
            self.say_as(ui, None, "", false);
        }
    }

    fn say(&mut self, ui: &mut Ui, msg: &str, error: bool) {
        self.say_as(ui, None, msg, error);
    }

    // -- pages -----------------------------------------------------------

    fn open_page(&mut self, ui: &mut Ui, i: usize) {
        self.flush_pending(ui);
        // Focus that was inside the old page would be lost with it and Tab
        // would start at the menu bar. Focus stays where the user navigated
        // (sidebar, search field); from anywhere else it goes to the
        // sidebar, so the next Tab enters the new page.
        let inside = ui
            .focused()
            .is_some_and(|f| self.shown().iter().any(|s| s.focusable().contains(&f)));
        self.current = i;
        self.query.clear();
        ui.update(self.search, |s| s.set_value(""));
        self.pages = pages::build_all(&self.env, &self.data);
        self.refresh_view(ui, i);
        ui.update(self.stack, |s| s.set_value(i));
        self.say(ui, "", false);
        if inside || ui.focused().is_none() {
            ui.set_focus(Some(self.stack.id()));
        }
        self.ensure_data(ui);
    }

    /// Start loading what the current page shows and does not have yet.
    fn ensure_data(&mut self, ui: &mut Ui) {
        let Some(id) = self.pages.get(self.current).map(|p| p.id) else {
            return;
        };
        match id {
            updates::ID if self.data.updates.is_none() => self.start_updates(ui),
            about::ID if self.data.about.is_none() => self.start_about(ui),
            id => self.start_backend(id),
        }
    }

    /// Start the backend of a live page the first time it is shown. Without
    /// a loop (tests) nothing starts.
    fn start_backend(&mut self, page: &str) {
        let Some(w) = self.waker.clone() else { return };
        match page {
            sound::ID if self.started.audio.is_none() => {
                self.started.audio = Some(audio::spawn(w));
            }
            network::ID => self.start_feed(w, Svc::Net),
            power_page::ID => self.start_feed(w, Svc::Power),
            bluetooth::ID => self.start_feed(w, Svc::Bluetooth),
            users_page::ID => {
                self.start_feed(w.clone(), Svc::Users);
                if !self.started.users {
                    self.started.users = true;
                    self.reload_users();
                }
            }
            login_page::ID if !self.started.login => {
                self.started.login = true;
                self.reload_login();
            }
            defaults::ID if !self.started.mime => {
                self.started.mime = true;
                self.reload_mime();
            }
            _ => {}
        }
    }

    /// Run `f` on a worker thread and deliver its result to `message`. A
    /// panic reaches the app as `JobFailed`. Without a loop (tests) nothing
    /// starts.
    fn work<T: Send + 'static>(&self, name: &str, f: impl FnOnce() -> T + Send + 'static) {
        if let Some(w) = &self.waker
            && let Err(e) = w.spawn_job(name, f)
        {
            eprintln!("rot-settings: cannot start a worker thread: {e}");
        }
    }

    /// Read the accounts again, off the UI thread.
    fn reload_users(&self) {
        self.work("users-read", || Update::Users(users::read_state()));
    }

    fn reload_mime(&self) {
        self.work("mime-read", || Update::Mime(mime::read_state()));
    }

    fn reload_login(&self) {
        let (path, dirs) = (
            self.env.greetd_config.clone(),
            self.env.session_dirs.clone(),
        );
        self.work("login-read", move || {
            Update::Login(login::read_state(&path, &dirs))
        });
    }

    /// Start `svc`'s feed on the D-Bus worker (which starts with the
    /// first one); asking again does nothing.
    fn start_feed(&mut self, w: Waker, svc: Svc) {
        if self.started.bus.is_none() {
            self.started.bus = bus::Handle::spawn(w);
        }
        if let Some(h) = &self.started.bus {
            h.start(svc);
        }
    }

    // -- jobs ------------------------------------------------------------

    fn busy(&self, job: Job) -> bool {
        self.jobs.contains(&job)
    }

    fn idle(&self) -> bool {
        self.jobs.is_empty() && self.applying.is_empty() && !self.reverter.busy()
    }

    /// Run `work` on a worker thread and deliver its message to `handle`.
    /// Without a loop (tests) it runs inline.
    fn spawn(&mut self, ui: &mut Ui, work: impl FnOnce() -> Msg + Send + 'static) {
        match &self.waker {
            Some(_) => self.work("settings-job", work),
            None => self.handle(ui, work()),
        }
    }

    /// Mark `job` busy and run it, then show the busy state.
    fn start(&mut self, ui: &mut Ui, job: Job, work: impl FnOnce() -> Msg + Send + 'static) {
        if self.busy(job) {
            return;
        }
        self.jobs.push(job);
        self.rebuild(ui);
        self.spawn(ui, work);
    }

    fn start_updates(&mut self, ui: &mut Ui) {
        let path = self.env.updates_json.clone();
        self.start(ui, Job::Updates, move || Msg::Updates {
            pending: updates::load_pending(&path),
            timer: sys::timer_state(),
        });
    }

    fn start_about(&mut self, ui: &mut Ui) {
        self.start(ui, Job::About, || Msg::About(about::load()));
    }

    fn start_apply(&mut self, ui: &mut Ui, target: Target, label: &str) {
        if self.applying.contains(&target) {
            if !self.reapply.contains(&target) {
                self.reapply.push(target);
            }
            return;
        }
        self.applying.push(target);
        self.say(ui, &format!("{label} saved. Applying\u{2026}"), false);
        let (env, apply, label) = (self.env.clone(), self.after_write, label.to_string());
        self.spawn(ui, move || Msg::Applied {
            target,
            result: apply(&env, target),
            label,
        });
    }

    /// A worker's or timer's message, on the UI thread.
    fn handle(&mut self, ui: &mut Ui, msg: Msg) {
        match msg {
            Msg::Debounce { key, seq } => {
                if let Some(state) = self.debounce.due(&key, seq) {
                    self.commit_key(ui, &key, state, true);
                }
            }
            Msg::Applied {
                target,
                label,
                result,
            } => {
                self.applying.retain(|t| *t != target);
                if let Some(i) = self.reapply.iter().position(|t| *t == target) {
                    self.reapply.remove(i);
                    self.start_apply(ui, target, &label);
                } else {
                    self.applied(ui, target, &label, result);
                }
            }
            Msg::Written {
                target,
                label,
                result,
                layers,
                refresh_on_err,
                refresh_on_same,
                same_note,
            } => match result {
                Err(e) => {
                    if refresh_on_err {
                        self.refresh_values(ui);
                    }
                    self.say(ui, &format!("{label}: {e}"), true);
                }
                Ok(false) => {
                    if refresh_on_same {
                        self.refresh_values(ui);
                    }
                    if let Some(note) = same_note {
                        self.say(ui, note, false);
                    }
                }
                Ok(true) => self.written(ui, target, &label, layers),
            },
            Msg::Updates { pending, timer } => {
                self.jobs.retain(|j| *j != Job::Updates);
                self.data.updates = Some(pending);
                self.data.timer = Some(timer);
                self.rebuild(ui);
            }
            Msg::News(r) => {
                self.jobs.retain(|j| *j != Job::News);
                let err = r.as_ref().err().cloned();
                self.data.news = Some(r);
                self.rebuild(ui);
                match err {
                    Some(e) => self.say_as(ui, Some("news"), &e, true),
                    None => self.clear_as(ui, "news"),
                }
            }
            Msg::About(r) => {
                self.jobs.retain(|j| *j != Job::About);
                self.data.about = Some(r);
                self.rebuild(ui);
            }
            Msg::Timer { on, set, state } => {
                self.jobs.retain(|j| *j != Job::Timer);
                self.data.timer = Some(state);
                self.rebuild(ui);
                match set {
                    Ok(()) => self.say(
                        ui,
                        if on {
                            "Update check enabled."
                        } else {
                            "Update check disabled."
                        },
                        false,
                    ),
                    Err(e) => self.say(ui, &e, true),
                }
            }
            Msg::Opened(r) => {
                self.jobs.retain(|j| *j != Job::Open);
                self.rebuild(ui);
                if let Err(e) = r {
                    self.say(ui, &e, true);
                }
            }
            Msg::Live(u) => self.live(ui, u),
            Msg::KeepTimeout { token } => self.revert_displays(ui, token),
        }
        if self.quitting && self.idle() {
            ui.quit();
        }
    }

    /// Write what the continuous controls are still holding back, now.
    fn flush_pending(&mut self, ui: &mut Ui) {
        for (key, state) in self.debounce.take_all() {
            self.commit_key(ui, &key, state, true);
        }
    }

    /// Quit once nothing is in flight; a second request quits at once.
    fn request_quit(&mut self, ui: &mut Ui) {
        self.flush_pending(ui);
        if let Some((_, token)) = self.keep {
            // Unconfirmed display settings do not outlive the window.
            self.revert_displays(ui, token);
        }
        if self.quitting || self.idle() {
            ui.quit();
        } else {
            self.quitting = true;
            self.say(
                ui,
                "Finishing before quit. Press Ctrl+Q again to quit now.",
                false,
            );
        }
    }

    /// Rebuild the page model from current files and data, then show it.
    fn rebuild(&mut self, ui: &mut Ui) {
        self.pages = pages::build_all(&self.env, &self.data);
        let v = self.active();
        self.refresh_view(ui, v);
    }

    /// (heading, items) for view `v`: a page's groups, or the search hits.
    fn sections(&self, v: usize) -> Vec<(String, Vec<Item>)> {
        if let Some(page) = self.pages.get(v) {
            return page
                .groups
                .iter()
                .map(|g| (g.title.clone(), g.items.clone()))
                .collect();
        }
        let mut out: Vec<(usize, String, Vec<Item>)> = Vec::new();
        for h in model::search(&self.pages, &self.query) {
            let Some(page) = self.pages.get(h.page) else {
                continue;
            };
            let Some(item) = page
                .groups
                .get(h.group)
                .and_then(|g| g.items.get(h.item))
                .cloned()
            else {
                continue;
            };
            if out
                .iter()
                .any(|(_, _, v)| v.iter().any(|i| i.id == item.id))
            {
                continue;
            }
            match out.iter_mut().find(|(p, _, _)| *p == h.page) {
                Some((_, _, v)) => v.push(item),
                None => out.push((h.page, page.title.to_string(), vec![item])),
            }
        }
        out.into_iter().map(|(_, t, v)| (t, v)).collect()
    }

    /// What an item's widgets are made of; values and enabled states are
    /// not part of it (they change in place).
    fn shape_of(item: &Item) -> String {
        let kind = match &item.kind {
            Kind::Setting(s) => format!("setting {:?} {:?}", s.target, s.control),
            Kind::Action { button, .. } => format!("action {button}"),
            Kind::Switch { .. } => "switch".into(),
            Kind::Value(_) => "value".into(),
            Kind::Pick { options, radio, .. } => format!("pick {radio} {options:?}"),
            Kind::Level {
                min,
                max,
                step,
                decimals,
                suffix,
                ..
            } => format!("level {min} {max} {step} {decimals} {suffix}"),
            Kind::Flip { .. } => "flip".into(),
            Kind::Do { button, extra, .. } => {
                format!("do {button} {:?}", extra.as_ref().map(|e| &e.0))
            }
            Kind::Rows {
                rows,
                filter,
                empty,
            } => format!("rows {} {filter} {empty}", rows.is_empty()),
        };
        format!("{}|{}|{}|{kind}", item.id, item.label, item.description)
    }

    /// Bring view `v` up to date with the model. The widgets stay: when the
    /// view holds the same items in the same shape only their values and
    /// enabled states change (focus, caret and scroll position survive a
    /// backend update). A different shape (a device appeared, a search
    /// started) rebuilds the view's sections, and the focused control of an
    /// item that is still shown gets the focus back.
    fn refresh_view(&mut self, ui: &mut Ui, v: usize) {
        let sections = self.sections(v);
        let mut shape = Vec::new();
        for (title, items) in &sections {
            shape.push(format!("# {title}"));
            shape.extend(items.iter().map(Self::shape_of));
        }
        let searching = v == self.pages.len() && !self.query.trim().is_empty();
        if sections.is_empty() && searching {
            shape.push(format!("none {}", self.query.trim()));
        }
        let Some(view) = self.views.get_mut(v) else {
            return;
        };
        if view.shape == shape {
            let mut shown = std::mem::take(&mut view.shown);
            let items = sections.into_iter().flat_map(|(_, items)| items);
            for (sh, item) in shown.iter_mut().zip(items) {
                self.update_item(ui, sh, item);
            }
            if let Some(view) = self.views.get_mut(v) {
                view.shown = shown;
            }
            return;
        }
        let focused = ui.focused().and_then(|f| {
            view.shown.iter().find_map(|s| {
                let at = s.focusable().iter().position(|w| *w == f)?;
                Some((s.item.id.clone(), at))
            })
        });
        let parent = view.content.id();
        for k in ui.children(parent).to_vec() {
            ui.remove(k);
        }
        let mut shown = Vec::new();
        if sections.is_empty() && searching {
            ui.add(
                parent,
                Label::new(format!(
                    "No settings match \u{201c}{}\u{201d}.",
                    self.query.trim()
                ))
                .tone(Tone::Muted),
                Layout::default(),
            );
        }
        for (title, items) in sections {
            let grp = ui.add(parent, Container::new(), Layout::column().gap(Space::Sm));
            let h = ui.add(grp, Label::new(title), Layout::default());
            ui.set_look(
                h.id(),
                LookOverride {
                    text: Some(rot_ui::TextRole::Strong),
                    ..LookOverride::default()
                },
            );
            ui.add(grp, Separator::horizontal(), Layout::default());
            for item in items {
                shown.push(self.add_item(ui, grp.id(), item));
            }
        }
        let target = focused.and_then(|(id, at)| {
            shown
                .iter()
                .find(|s| s.item.id == id)
                .and_then(|s| s.focusable().get(at).copied())
        });
        if let Some(view) = self.views.get_mut(v) {
            view.shown = shown;
            view.shape = shape;
        }
        if let Some(w) = target {
            ui.set_focus(Some(w));
        }
    }

    fn add_item(&self, ui: &mut Ui, grp: WidgetId, item: Item) -> Shown {
        // Lists get a column of their own: heading, filter, rows.
        if let Kind::Rows {
            rows,
            filter,
            empty,
        } = &item.kind
        {
            let col = ui.add(grp, Container::new(), Layout::column().gap(Space::Xs));
            ui.add(col, Label::new(item.label.clone()), Layout::default());
            if !item.description.is_empty() {
                ui.add(
                    col,
                    Label::new(item.description.clone())
                        .wrap(true)
                        .tone(Tone::Muted),
                    Layout::default(),
                );
            }
            if rows.is_empty() {
                ui.add(
                    col,
                    Label::new(empty.clone()).tone(Tone::Muted),
                    Layout::default(),
                );
                return Shown {
                    item,
                    ctl: Ctl::Static,
                    reset: None,
                };
            }
            let filter_id = filter.then(|| {
                ui.add(
                    col,
                    TextInput::new().placeholder("Filter"),
                    Layout::default(),
                )
            });
            let list = ui.add(
                col,
                List::new(row_widgets(rows, None)).visible_rows(rows.len().clamp(1, 12)),
                Layout::default(),
            );
            return Shown {
                item,
                ctl: Ctl::Rows {
                    filter: filter_id,
                    list: Some(list),
                },
                reset: None,
            };
        }

        let m = ui.theme().metrics;
        if let Kind::Value(v) = &item.kind {
            let row = ui.add(
                grp,
                Container::new(),
                Layout::grid_cols(&[Track::Px(m.form_label_w), Track::Fr(1.0)])
                    .gap(Space::Md)
                    .align(Align::Baseline),
            );
            ui.add(row, Label::new(item.label.clone()), Layout::default());
            let value = ui.add(row, Label::new(v.clone()).wrap(true), Layout::default());
            return Shown {
                item,
                ctl: Ctl::Value(value),
                reset: None,
            };
        }
        let row = ui.add(
            grp,
            Container::new(),
            Layout::grid_cols(&[Track::Fr(1.0), Track::Px(m.form_control_w)])
                .gap(Space::Md)
                .align(Align::Baseline),
        );
        let left = ui.add(row, Container::new(), Layout::column().gap(Space::Xs));
        ui.add(left, Label::new(item.label.clone()), Layout::default());
        if !item.description.is_empty() {
            ui.add(
                left,
                Label::new(item.description.clone())
                    .wrap(true)
                    .tone(Tone::Muted),
                Layout::default(),
            );
        }
        let cell = ui.add(row, Container::new(), Layout::row().gap(Space::Sm));
        let grow = Layout::default().grow(1.0);
        let busy = job_of(&item.kind).is_some_and(|j| self.busy(j));
        let mut reset = None;
        let ctl = match &item.kind {
            Kind::Setting(s) => {
                let layers = self.layers(s.target);
                let st = s.control.state(layers.effective(s.key).as_ref());
                let ctl = match (&s.control, st) {
                    (
                        Control::Choice {
                            options,
                            radio: true,
                        },
                        State::Choice(i),
                    ) => Ctl::Radio(
                        ui.add(
                            cell,
                            RadioGroup::new(
                                options.iter().map(|o| o.label.clone()),
                                i.unwrap_or(0),
                            )
                            .horizontal(true),
                            grow,
                        ),
                    ),
                    (Control::Choice { options, .. }, State::Choice(i)) => Ctl::Combo(ui.add(
                        cell,
                        ComboBox::new(options.iter().map(|o| o.label.clone()), i),
                        grow,
                    )),
                    (
                        Control::Number {
                            min,
                            max,
                            step,
                            integer,
                            suffix,
                        },
                        State::Number(n),
                    ) => Ctl::Spin(
                        ui.add(
                            cell,
                            SpinBox::new(*min, *max, n)
                                .step(*step)
                                .decimals(if *integer { 0 } else { 1 })
                                .suffix(*suffix),
                            grow,
                        ),
                    ),
                    (Control::Switch, State::On(b)) => {
                        Ctl::Switch(ui.add(cell, Switch::new("", b), grow))
                    }
                    (Control::Text { .. }, State::Text(t)) => {
                        Ctl::Text(ui.add(cell, TextInput::new().with_value(t), grow))
                    }
                    _ => Ctl::Static,
                };
                let b = ui.add(cell, Button::new("Reset"), Layout::default().shrink(0.0));
                ui.set_disabled(b, !layers.differs(s.key));
                reset = Some(b);
                ctl
            }
            Kind::Pick {
                options,
                selected,
                radio,
                ..
            } => {
                if *radio {
                    Ctl::Radio(ui.add(
                        cell,
                        RadioGroup::new(options.iter().cloned(), selected.unwrap_or(0)),
                        grow,
                    ))
                } else {
                    Ctl::Combo(ui.add(
                        cell,
                        ComboBox::new(options.iter().cloned(), *selected),
                        grow,
                    ))
                }
            }
            Kind::Level {
                min,
                max,
                step,
                decimals,
                value,
                suffix,
                ..
            } => Ctl::Spin(
                ui.add(
                    cell,
                    SpinBox::new(*min, *max, *value)
                        .step(*step)
                        .decimals(*decimals)
                        .suffix(*suffix),
                    grow,
                ),
            ),
            Kind::Flip { on, .. } => Ctl::Switch(ui.add(cell, Switch::new("", *on), grow)),
            Kind::Do {
                button,
                extra,
                enabled,
                ..
            } => {
                let a = ui.add(cell, Button::new(button.clone()), grow);
                let b = extra
                    .as_ref()
                    .map(|(l, _)| ui.add(cell, Button::new(l.clone()), Layout::default()));
                for id in std::iter::once(a).chain(b) {
                    ui.set_disabled(id, !*enabled);
                }
                Ctl::Do(a, b)
            }
            Kind::Action { button, .. } => {
                let b = ui.add(cell, Button::new(action_label(button, busy)), grow);
                ui.set_disabled(b, busy);
                Ctl::Button(b)
            }
            Kind::Switch { on, .. } => {
                let sw = ui.add(cell, Switch::new("", *on), grow);
                ui.set_disabled(sw, busy);
                Ctl::Switch(sw)
            }
            Kind::Value(_) | Kind::Rows { .. } => Ctl::Static,
        };
        Shown { item, ctl, reset }
    }

    /// Put `item`'s current values into the widgets built for the same
    /// shape of item, and replace the stored item (its ops are the fresh
    /// ones).
    fn update_item(&self, ui: &mut Ui, sh: &mut Shown, item: Item) {
        let busy = job_of(&item.kind).is_some_and(|j| self.busy(j));
        match (&sh.ctl, &item.kind) {
            (Ctl::Value(l), Kind::Value(v)) => {
                ui.update(*l, |w| w.set_text(v.clone()));
            }
            (Ctl::Combo(c), Kind::Pick { selected, .. }) => {
                ui.update(*c, |w| w.set_value(*selected));
            }
            (Ctl::Radio(r), Kind::Pick { selected, .. }) => {
                ui.update(*r, |w| w.set_value(selected.unwrap_or(0)));
            }
            // A field the user is typing in keeps its text.
            (Ctl::Spin(s), Kind::Level { value, .. }) if ui.focused() != Some(s.id()) => {
                ui.update(*s, |w| w.set_value(*value));
            }
            (Ctl::Switch(s), Kind::Flip { on, .. }) => {
                ui.update(*s, |w| w.set_value(*on));
            }
            (Ctl::Switch(s), Kind::Switch { on, .. }) => {
                ui.update(*s, |w| w.set_value(*on));
                ui.set_disabled(*s, busy);
            }
            (Ctl::Do(a, b), Kind::Do { enabled, .. }) => {
                for id in std::iter::once(*a).chain(*b) {
                    ui.set_disabled(id, !*enabled);
                }
            }
            (Ctl::Button(b), Kind::Action { button, .. }) => {
                ui.update(*b, |w| w.set_label(action_label(button, busy)));
                ui.set_disabled(*b, busy);
            }
            (
                Ctl::Rows {
                    filter,
                    list: Some(l),
                },
                Kind::Rows { rows, .. },
            ) => {
                let q = filter
                    .and_then(|f| ui.get(f))
                    .map(|t| t.value().to_string())
                    .unwrap_or_default();
                let keep = model::filter_rows(rows, &q);
                ui.update(*l, |w| w.set_rows(row_widgets(rows, Some(&keep))));
            }
            _ => {}
        }
        sh.item = item;
        self.sync_setting(ui, sh);
    }

    /// Put a setting's value from the files into its widgets and update
    /// Reset.
    fn sync_setting(&self, ui: &mut Ui, sh: &Shown) {
        let Kind::Setting(s) = &sh.item.kind else {
            return;
        };
        let layers = self.layers(s.target);
        let st = s.control.state(layers.effective(s.key).as_ref());
        match (&sh.ctl, st) {
            (Ctl::Combo(id), State::Choice(i)) => {
                ui.update(*id, |w| w.set_value(i));
            }
            (Ctl::Radio(id), State::Choice(i)) => {
                ui.update(*id, |w| w.set_value(i.unwrap_or(0)));
            }
            (Ctl::Spin(id), State::Number(n)) => {
                ui.update(*id, |w| w.set_value(n));
            }
            (Ctl::Switch(id), State::On(b)) => {
                ui.update(*id, |w| w.set_value(b));
            }
            (Ctl::Text(id), State::Text(t)) => {
                ui.update(*id, |w| w.set_value(t));
            }
            _ => {}
        }
        if let Some(b) = sh.reset {
            ui.set_disabled(b, !layers.differs(s.key));
        }
    }

    /// Put the files' values back into the widgets and update Reset.
    fn refresh_values(&mut self, ui: &mut Ui) {
        for sh in self.shown() {
            self.sync_setting(ui, sh);
        }
    }

    // -- writes ----------------------------------------------------------

    /// Validate and write one setting, then apply it. `keep_input`: the
    /// value came from typing or stepping, so a refusal leaves the field as
    /// it is (it only says why).
    fn commit(&mut self, ui: &mut Ui, idx: usize, state: State, keep_input: bool) {
        let Some(sh) = self.shown_at(idx) else {
            return;
        };
        if let Kind::Level { op, .. } = &sh.item.kind {
            if let State::Number(v) = state {
                let op = op.with_level(v);
                self.run_op(ui, op);
            }
            return;
        }
        let Kind::Setting(s) = sh.item.kind.clone() else {
            return;
        };
        let label = sh.item.label.clone();
        let text_ctl = matches!(sh.ctl, Ctl::Text(_));
        let value = match s.control.to_value(&state) {
            Ok(v) => v,
            Err(e) => {
                if !keep_input || !text_ctl {
                    self.refresh_values(ui);
                }
                self.say(ui, &format!("{label}: {e}"), true);
                return;
            }
        };
        let env = self.env.clone();
        self.spawn(ui, move || {
            let _files = store::FILES.lock();
            let result = store::write(&env, s.target, s.key, &value);
            Msg::Written {
                target: s.target,
                label,
                layers: matches!(result, Ok(true)).then(|| store::load_both(&env)),
                result,
                refresh_on_err: !keep_input || !text_ctl,
                refresh_on_same: !keep_input,
                same_note: None,
            }
        });
    }

    fn commit_key(&mut self, ui: &mut Ui, key: &str, state: State, keep_input: bool) {
        if let Some(idx) = self.shown().iter().position(|s| s.item.id == key) {
            self.commit(ui, idx, state, keep_input);
        }
    }

    /// Hold a continuous control's value until it has been quiet for
    /// [`debounce::DELAY`].
    fn schedule(&mut self, idx: usize, state: State) {
        let Some(key) = self.shown_at(idx).map(|s| s.item.id.clone()) else {
            return;
        };
        let seq = self.debounce.touch(&key, state);
        if let Some(w) = &self.waker {
            w.send_after(debounce::DELAY, Msg::Debounce { key, seq });
        }
    }

    fn reset(&mut self, ui: &mut Ui, idx: usize) {
        let Some(sh) = self.shown_at(idx) else {
            return;
        };
        let Kind::Setting(s) = sh.item.kind.clone() else {
            return;
        };
        let label = sh.item.label.clone();
        let id = sh.item.id.clone();
        self.debounce.cancel(&id);
        let env = self.env.clone();
        self.spawn(ui, move || {
            let _files = store::FILES.lock();
            let result = store::reset(&env, s.target, s.key);
            Msg::Written {
                target: s.target,
                label,
                layers: matches!(result, Ok(true)).then(|| store::load_both(&env)),
                result,
                refresh_on_err: false,
                refresh_on_same: true,
                same_note: None,
            }
        });
    }

    /// A write changed the files: take the layers the worker read, show
    /// the values and apply the change.
    fn written(
        &mut self,
        ui: &mut Ui,
        target: Target,
        label: &str,
        layers: Option<(Result<Layers, String>, Result<Layers, String>)>,
    ) {
        let mut problem = None;
        if let Some((rot, wm)) = layers {
            match rot {
                Ok(l) => self.rot = l,
                Err(e) => problem = Some(e),
            }
            match wm {
                Ok(l) => self.wm = l,
                Err(e) => problem = problem.or(Some(e)),
            }
        }
        self.refresh_values(ui);
        match problem {
            Some(p) => self.say(ui, &p, true),
            None => self.start_apply(ui, target, label),
        }
    }

    /// `after_write` finished.
    fn applied(&mut self, ui: &mut Ui, target: Target, label: &str, result: Result<(), String>) {
        match result {
            Err(e) => self.say(
                ui,
                &format!("{label} saved, but applying it failed: {e}"),
                true,
            ),
            Ok(()) if target == Target::Wm && self.env.wm_sock.is_none() => self.say(
                ui,
                &format!("{label} saved. rot-wm is not running here; it reads the file at start."),
                false,
            ),
            Ok(()) => self.say(ui, &format!("{label} saved."), false),
        }
    }

    // -- actions ---------------------------------------------------------

    fn action(&mut self, ui: &mut Ui, a: Action) {
        match a {
            Action::EditWmToml => {
                let f = Target::Wm.user_path(&self.env);
                if !f.exists()
                    && let Err(e) = rot_sys::fsutil::atomic_write(
                        &f,
                        b"schema = 1\n# Overrides of /usr/share/rot/wm.toml; list only the keys you change.\n",
                        0o644,
                    )
                {
                    self.say(ui, &format!("{}: {e:#}", f.display()), true);
                    return;
                }
                self.say(
                    ui,
                    &format!(
                        "Opening {}. If nothing opens, edit the file in your editor.",
                        f.display()
                    ),
                    false,
                );
                self.start(ui, Job::Open, move || Msg::Opened(sys::open_file(&f)));
            }
            Action::ReloadUpdates => {
                self.start_updates(ui);
                self.say(ui, "", false);
            }
            Action::ShowNews => {
                self.start(ui, Job::News, || {
                    Msg::News(sys::rot_json(&["news"]).and_then(|j| updates::parse_news(&j)))
                });
                self.say(ui, "", false);
            }
            Action::CopyAbout => match &self.data.about {
                Some(Ok(a)) => {
                    ui.set_clipboard(a.text());
                    self.say(ui, "Copied to the clipboard.", false);
                }
                _ => self.say(ui, "System information is not available.", true),
            },
        }
    }

    fn toggle(&mut self, ui: &mut Ui, t: Toggle, on: bool) {
        match t {
            Toggle::UpdateTimer => self.start(ui, Job::Timer, move || Msg::Timer {
                on,
                set: sys::set_timer(on),
                state: sys::timer_state(),
            }),
        }
    }

    // -- live pages ------------------------------------------------------

    /// A backend thread reported.
    fn live(&mut self, ui: &mut Ui, u: Update) {
        let page = match u {
            Update::Audio(r) => {
                self.data.audio = Feed::from_result(r);
                sound::ID
            }
            Update::Net(r) => {
                self.data.net = Feed::from_result(r);
                network::ID
            }
            Update::Profiles(r) => {
                self.data.profiles = Feed::from_result(r);
                power_page::ID
            }
            Update::Battery(b) => {
                self.data.battery = b;
                power_page::ID
            }
            Update::Mime(r) => {
                self.data.mime = Feed::from_result(r);
                defaults::ID
            }
            Update::Bt(r) => {
                self.data.bt = Feed::from_result(r);
                bluetooth::ID
            }
            Update::Users(r) => {
                self.data.users = Feed::from_result(r);
                users_page::ID
            }
            Update::Accounts(on) => {
                self.data.accounts = Some(on);
                users_page::ID
            }
            Update::Login(r) => {
                self.data.login = Feed::from_result(r);
                login_page::ID
            }
            Update::BtAgent(e) => {
                self.bt_agent(ui, e);
                return;
            }
            Update::Outputs(Ok(heads)) => {
                match &mut self.data.displays {
                    Feed::Up(st) => st.update(heads, true),
                    d => *d = Feed::Up(DisplayState::new(heads)),
                }
                displays::ID
            }
            Update::Outputs(Err(e)) => {
                self.data.displays = Feed::Down(e);
                displays::ID
            }
            Update::OutputsApplied { token, result } => {
                self.outputs_applied(ui, token, result);
                return;
            }
            Update::Done { op, result } => {
                self.done(ui, &op, result);
                return;
            }
        };
        self.pages = pages::build_all(&self.env, &self.data);
        if self.pages.get(self.current).is_some_and(|p| p.id == page)
            || !self.query.trim().is_empty()
        {
            let v = self.active();
            self.refresh_view(ui, v);
        }
    }

    /// The name of a Bluetooth device (its address, else the path).
    fn bt_name(&self, path: &str) -> String {
        match &self.data.bt {
            Feed::Up(st) => st.devices.iter().find(|d| d.path == path).map_or_else(
                || path.rsplit('/').next().unwrap_or(path).to_string(),
                |d| d.name.clone(),
            ),
            _ => path.rsplit('/').next().unwrap_or(path).to_string(),
        }
    }

    /// The pairing agent wants something from the user.
    fn bt_agent(&mut self, ui: &mut Ui, e: AgentEvent) {
        match e {
            AgentEvent::Ask { id, device, kind } => {
                let name = self.bt_name(&device);
                let (title, text) = bluetooth::ask_text(&name, &kind);
                let spec = match kind {
                    AskKind::Confirm { .. } => MessageDialog::confirm(title, text, "Pair")
                        .cancel_label("Cancel")
                        .spec(),
                    AskKind::Pin => dialogs::code(title, text, "PIN code"),
                    AskKind::Passkey => dialogs::code(title, text, "Passkey"),
                };
                let dialog = ui.open_dialog_tagged(spec, Ask::Bluetooth { id, kind });
                self.bt_open.push((id, dialog));
            }
            AgentEvent::Cancelled(ids) => {
                for (_, d) in self.bt_open.extract_if(.., |(id, _)| ids.contains(id)) {
                    ui.close_dialog(d);
                    drop(ui.take_dialog_tag::<Ask>(d));
                }
                self.say(ui, "Pairing was cancelled.", true);
            }
            e @ (AgentEvent::ShowPin { .. } | AgentEvent::ShowPasskey { .. }) => {
                let (AgentEvent::ShowPin { device, .. } | AgentEvent::ShowPasskey { device, .. }) =
                    &e
                else {
                    return;
                };
                let name = self.bt_name(device);
                if let Some(t) = bluetooth::event_text(&name, &e) {
                    self.say(ui, &t, false);
                }
            }
        }
    }

    /// The user closed a pairing question.
    fn bt_answered(&mut self, ui: &mut Ui, id: u64, kind: AskKind, mut r: DialogResult) {
        self.bt_open.retain(|(i, _)| *i != id);
        let typed = r.take_text(dialogs::CODE).unwrap_or_default();
        let answer = match (&kind, r.button) {
            (AskKind::Confirm { .. }, Some(MESSAGE_CONFIRM)) => Answer::Yes,
            (AskKind::Pin, Some(dialogs::CONNECT)) if !typed.trim().is_empty() => {
                Answer::Pin(typed.trim().to_string())
            }
            (AskKind::Passkey, Some(dialogs::CONNECT)) => match typed.trim().parse::<u32>() {
                Ok(k) if k <= 999_999 => Answer::Passkey(k),
                _ => {
                    self.say(ui, "A passkey is up to six digits.", true);
                    Answer::No
                }
            },
            _ => Answer::No,
        };
        if let Some(h) = &self.started.bus {
            h.answer(id, answer);
        }
    }

    /// An action of a live control finished.
    fn done(&mut self, ui: &mut Ui, op: &Op, result: Result<(), String>) {
        // The services announce their own changes; `pactl` and `mimeapps.list`
        // need a nudge.
        match op {
            Op::AudioDefault { .. } | Op::AudioVolume { .. } | Op::AudioMute { .. } => {
                if let Some(k) = &self.started.audio {
                    k.refresh();
                }
            }
            Op::MimeDefault { .. } => {
                self.reload_mime();
            }
            _ => {}
        }
        if op.is_accounts() {
            self.reload_users();
        }
        if op.is_login() {
            self.login_busy = false;
            self.reload_login();
        }
        match (result, op) {
            (Err(e), _) => self.say_as(ui, Some("op"), &e, true),
            (Ok(()), Op::UserAdd { user, .. }) => self.say(
                ui,
                &format!(
                    "User {user} added without a password. An administrator sets one with: \
                     sudo passwd {user}"
                ),
                false,
            ),
            (Ok(()), Op::LoginSession { .. } | Op::LoginFlag { .. }) => {
                self.say(
                    ui,
                    "Saved. The change shows at the next login screen.",
                    false,
                );
            }
            (Ok(()), Op::WifiConnect { ssid, .. }) => {
                self.say(ui, &format!("Connecting to {ssid}\u{2026}"), false);
            }
            (Ok(()), _) => self.clear_as(ui, "op"),
        }
    }

    /// Run `op` on a worker thread and report through [`Update::Done`].
    fn act_async(&mut self, ui: &mut Ui, op: Op, secret: Option<Secret>) {
        if op.is_bus()
            && let Some(h) = &self.started.bus
        {
            h.act(op, secret);
            return;
        }
        let act = self.act;
        self.spawn(ui, move || {
            let result = act(&op, secret.as_ref());
            Msg::Live(Update::Done { op, result })
        });
    }

    /// What a live control does.
    fn run_op(&mut self, ui: &mut Ui, op: Op) {
        match op {
            Op::OutEnabled { .. }
            | Op::OutMode { .. }
            | Op::OutScalePreset { .. }
            | Op::OutScale { .. }
            | Op::OutX { .. }
            | Op::OutY { .. }
            | Op::OutTransform { .. } => self.edit_display(ui, &op),
            Op::OutReset => {
                if let Feed::Up(st) = &mut self.data.displays {
                    st.discard();
                }
                self.say(ui, "", false);
                self.rebuild(ui);
            }
            Op::OutApply => self.apply_displays(ui),
            Op::OutSave => self.save_displays(ui),
            Op::WifiConnect { .. } => self.connect(ui, op),
            Op::AskFullName { user } => self.ask(ui, FormKind::FullName { user }),
            Op::AskAddUser => self.ask(ui, FormKind::AddUser),
            Op::AskRemoveUser { user, uid } => self.ask(ui, FormKind::RemoveUser { user, uid }),
            Op::LoginSession { .. } | Op::LoginFlag { .. } => {
                if self.login_busy {
                    self.say(ui, "Waiting for the previous login change to finish.", true);
                    self.rebuild(ui);
                } else {
                    self.login_busy = true;
                    self.say(ui, "Saving the login configuration\u{2026}", false);
                    self.act_async(ui, op, None);
                }
            }
            _ => self.act_async(ui, op, None),
        }
    }

    fn connect(&mut self, ui: &mut Ui, op: Op) {
        let Op::WifiConnect { ssid, security, .. } = &op else {
            return;
        };
        let known = matches!(&self.data.net, Feed::Up(n)
            if n.aps.iter().any(|a| &a.ssid == ssid && a.known));
        if security.needs_password() && !known {
            ui.open_dialog_tagged(dialogs::wifi(ssid), Ask::Wifi(op));
        } else {
            self.act_async(ui, op, None);
        }
    }

    /// Open the dialog of a Users action.
    fn ask(&mut self, ui: &mut Ui, kind: FormKind) {
        let spec = match &kind {
            FormKind::FullName { user } => dialogs::form(
                "Change full name",
                format!("The name shown for {user} on the login screen and in Settings."),
                &[("full", "Full name")],
                "Change",
            ),
            FormKind::AddUser => dialogs::form(
                "Add user",
                "A standard account with a home directory and no password yet.".into(),
                &[("user", "User name (lowercase)"), ("full", "Full name")],
                "Add user",
            ),
            FormKind::RemoveUser { user, .. } => MessageDialog::confirm(
                format!("Remove {user}?"),
                "The account can no longer log in.",
                "Remove user",
            )
            .change("The home directory and its files are kept.")
            .spec(),
        };
        ui.open_dialog_tagged(spec, Ask::Form(kind));
    }

    fn form_closed(&mut self, ui: &mut Ui, kind: FormKind, r: &DialogResult) {
        let text = |key: &str| r.text(key).unwrap_or_default().trim().to_string();
        let op = match kind {
            FormKind::FullName { user } => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                let full = text("full");
                match users::valid_full_name(&full) {
                    Ok(()) => Op::UserFullName { user, full },
                    Err(e) => return self.say(ui, &e, true),
                }
            }
            FormKind::AddUser => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                let (user, full) = (text("user"), text("full"));
                if let Err(e) = users::valid_login(&user).and(users::valid_full_name(&full)) {
                    return self.say(ui, &e, true);
                }
                Op::UserAdd { user, full }
            }
            FormKind::RemoveUser { user, uid } => {
                if !r.is(MESSAGE_CONFIRM) {
                    return;
                }
                Op::UserRemove { user, uid }
            }
        };
        self.act_async(ui, op, None);
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, mut r: DialogResult) {
        let Some(ask) = ui.take_dialog_tag::<Ask>(id) else {
            return;
        };
        match ask {
            Ask::Form(kind) => self.form_closed(ui, kind, &r),
            Ask::Bluetooth { id, kind } => self.bt_answered(ui, id, kind, r),
            Ask::Wifi(op) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match r.take_text(dialogs::PASSWORD).filter(|t| !t.is_empty()) {
                    Some(typed) => self.act_async(ui, op, Some(Secret::new(typed))),
                    None => self.say(ui, "A password is needed to connect.", true),
                }
            }
            Ask::Keep(token) => {
                self.keep = None;
                if r.is(MESSAGE_CONFIRM) {
                    if self.reverter.keep(token) {
                        self.say(
                            ui,
                            "Display settings kept. Save them to make them permanent.",
                            false,
                        );
                        self.displays_changed(ui);
                    } else {
                        self.say(ui, "These display settings were already reverted.", true);
                    }
                } else {
                    self.revert_displays(ui, token);
                }
            }
        }
    }

    // -- displays --------------------------------------------------------

    fn displays_changed(&mut self, ui: &mut Ui) {
        self.data.displays_busy = self.reverter.busy();
        self.rebuild(ui);
    }

    fn edit_display(&mut self, ui: &mut Ui, op: &Op) {
        if self.reverter.busy() {
            self.say(ui, "Wait for the current display change to finish.", true);
            self.rebuild(ui);
            return;
        }
        let Feed::Up(st) = &mut self.data.displays else {
            return;
        };
        match st.edit(op) {
            Err(e) => {
                self.say(ui, &e, true);
                self.rebuild(ui);
            }
            Ok(()) if op.is_draft_edit() => self.sync_apply_buttons(ui),
            Ok(()) => self.rebuild(ui),
        }
    }

    /// Typing in a position or scale field must not rebuild the page under
    /// the cursor: only the Apply and Save buttons follow the draft.
    fn sync_apply_buttons(&mut self, ui: &mut Ui) {
        self.pages = pages::build_all(&self.env, &self.data);
        let Feed::Up(st) = &self.data.displays else {
            return;
        };
        let dirty = st.dirty();
        for sh in self.shown() {
            let Ctl::Do(a, b) = &sh.ctl else { continue };
            let on = match sh.item.id.as_str() {
                "displays.apply" => dirty,
                "displays.save" => !dirty,
                _ => continue,
            };
            for id in std::iter::once(*a).chain(*b) {
                ui.set_disabled(id, !on);
            }
        }
    }

    fn apply_displays(&mut self, ui: &mut Ui) {
        let Feed::Up(st) = &self.data.displays else {
            return;
        };
        if let Err(e) = st.validate() {
            self.say(ui, &e, true);
            return;
        }
        let (cfg, previous) = (st.draft.clone(), st.current());
        let Some(token) = self.reverter.start(previous) else {
            return;
        };
        let sent = self.started.outputs.as_ref().is_some_and(|send| {
            send(OutCmd::Apply {
                token,
                cfg,
                test_first: true,
            })
        });
        if sent {
            self.say(ui, "Testing the new display settings\u{2026}", false);
        } else {
            let _ = self
                .reverter
                .applied(token, Err("Output management is not available.".into()));
            self.say(ui, "Output management is not available.", true);
        }
        self.displays_changed(ui);
    }

    fn outputs_applied(&mut self, ui: &mut Ui, token: u64, result: Result<(), String>) {
        match self.reverter.applied(token, result) {
            Applied::AskToKeep { token } => {
                let spec = MessageDialog::confirm(
                    "Keep these display settings?",
                    format!(
                        "The new settings are active. They are reverted in {KEEP_SECONDS} seconds unless you keep them."
                    ),
                    "Keep settings",
                )
                .cancel_label("Revert")
                .spec();
                let id = ui.open_dialog_tagged(spec, Ask::Keep(token));
                self.keep = Some((id, token));
                if let Some(w) = &self.waker {
                    w.send_after(
                        Duration::from_secs(KEEP_SECONDS),
                        Msg::KeepTimeout { token },
                    );
                }
                self.say(ui, "Display settings applied. Keep them?", false);
            }
            Applied::Failed(e) => {
                self.say(ui, &format!("Display settings not applied: {e}"), true);
                self.displays_changed(ui);
            }
            Applied::Reverted => {
                if let Feed::Up(st) = &mut self.data.displays {
                    st.discard();
                }
                self.say(ui, "The previous display settings are back.", false);
                self.displays_changed(ui);
            }
            Applied::Stale => {}
        }
    }

    /// Put the previous settings back (the timer ran out, the user chose
    /// Revert, or Settings is quitting). Does nothing when they were kept.
    fn revert_displays(&mut self, ui: &mut Ui, token: u64) {
        let Some((rt, cfg)) = self.reverter.expired(token) else {
            return;
        };
        // The question is moot now: take the dialog down (no result comes).
        if let Some((dialog, t)) = self.keep
            && t == token
        {
            self.keep = None;
            ui.close_dialog(dialog);
            drop(ui.take_dialog_tag::<Ask>(dialog));
        }
        let sent = self.started.outputs.as_ref().is_some_and(|send| {
            send(OutCmd::Apply {
                token: rt,
                cfg,
                test_first: false,
            })
        });
        if sent {
            self.say(ui, "Restoring the previous display settings\u{2026}", false);
        } else {
            let _ = self
                .reverter
                .applied(rt, Err("Output management is not available.".into()));
            self.displays_changed(ui);
        }
    }

    fn save_displays(&mut self, ui: &mut Ui) {
        let Feed::Up(st) = &self.data.displays else {
            return;
        };
        if st.dirty() || self.reverter.busy() {
            self.say(ui, "Apply or discard the changes first.", true);
            return;
        }
        let (env, current) = (self.env.clone(), st.current());
        self.spawn(ui, move || {
            let _files = store::FILES.lock();
            let result = displays::save(&env, &current);
            Msg::Written {
                target: Target::Wm,
                label: "Display layout".into(),
                layers: matches!(result, Ok(true)).then(|| store::load_both(&env)),
                result,
                refresh_on_err: false,
                refresh_on_same: false,
                same_note: Some("The display layout is already saved."),
            }
        });
    }

    // -- events ----------------------------------------------------------

    fn position(&self, w: WidgetId) -> Option<usize> {
        self.shown().iter().position(|s| s.ctl.is(w))
    }

    fn reset_position(&self, w: WidgetId) -> Option<usize> {
        self.shown()
            .iter()
            .position(|s| s.reset.is_some_and(|b| b.id() == w))
    }

    /// The query changed: show the matches, or the current page again when
    /// it is empty.
    fn on_search(&mut self, ui: &mut Ui) {
        let q = ui
            .get(self.search)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        if q == self.query {
            return;
        }
        self.flush_pending(ui);
        self.query = q;
        let v = self.active();
        self.pages = pages::build_all(&self.env, &self.data);
        self.refresh_view(ui, v);
        ui.update(self.stack, |s| s.set_value(v));
        self.say(ui, "", false);
    }

    fn filter_rows(&mut self, ui: &mut Ui, idx: usize) {
        let Some(sh) = self.shown_at(idx) else {
            return;
        };
        let (
            Ctl::Rows {
                filter: Some(f),
                list: Some(l),
            },
            Kind::Rows { rows, .. },
        ) = (&sh.ctl, &sh.item.kind)
        else {
            return;
        };
        let q = ui
            .get(*f)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let keep = model::filter_rows(rows, &q);
        let rows = row_widgets(rows, Some(&keep));
        ui.update(*l, |list| list.set_rows(rows));
    }

    fn step_category(&mut self, ui: &mut Ui, delta: isize) {
        let n = self.pages.len() as isize;
        let to = (self.current as isize + delta).clamp(0, n - 1) as usize;
        if to != self.current || !self.query.is_empty() {
            self.open_page(ui, to);
        }
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" | "close" => self.request_quit(ui),
            "find" => ui.set_focus(Some(self.search.id())),
            "prev-category" => self.step_category(ui, -1),
            "next-category" => self.step_category(ui, 1),
            "help" => {
                ui.open_dialog(rot_ui::standard::help_dialog("Settings", crate::USAGE));
            }
            "about" => {
                ui.open_dialog(rot_ui::standard::about_dialog(
                    "Rot Settings",
                    env!("CARGO_PKG_VERSION"),
                    "System-wide settings for the Rot desktop. Application preferences \
                     live in each application (Ctrl+,).",
                ));
            }
            _ => {}
        }
    }

    fn config_reloaded(&mut self, ui: &mut Ui) {
        let (cfg, problem) = rot_ui::load_config(config::load, Some(self.config.clone()));
        self.config = cfg;
        match problem {
            Some(p) => self.say(ui, &p, true),
            None => self.say(ui, &format!("{} reloaded.", config::FILE), false),
        }
        self.bind_keys(ui);
    }
}

/// The text of a job's button.
fn action_label(button: &str, busy: bool) -> String {
    if busy {
        "Working\u{2026}".into()
    } else {
        button.to_string()
    }
}

fn row_widgets(rows: &[(String, String)], only: Option<&[usize]>) -> Vec<ListRow> {
    let mk = |(a, b): &(String, String)| ListRow::new(a.clone()).detail(b.clone());
    match only {
        None => rows.iter().map(mk).collect(),
        Some(ix) => ix.iter().filter_map(|i| rows.get(*i)).map(mk).collect(),
    }
}

impl Settings {
    /// Apply held text of fields the focus has left.
    fn commit_unfocused_text(&mut self, ui: &mut Ui) {
        let focus = ui.focused();
        let left: Vec<String> = self
            .shown()
            .iter()
            .filter(|s| matches!(s.ctl, Ctl::Text(id) if Some(id.id()) != focus))
            .map(|s| s.item.id.clone())
            .collect();
        for key in left {
            if let Some(state) = self.debounce.take(&key) {
                self.commit_key(ui, &key, state, true);
            }
        }
    }

    fn on_event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.request_quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::Cancel => {
                if !self.query.is_empty() {
                    ui.update(self.search, |t| t.set_value(""));
                    self.on_search(ui);
                }
            }
            Event::SelectionChanged(w, i) if w == self.stack.id() => {
                if i < self.pages.len() {
                    self.open_page(ui, i);
                }
            }
            Event::SelectionChanged(w, i) => {
                if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                    && matches!(sh.ctl, Ctl::Combo(_) | Ctl::Radio(_))
                {
                    if let Kind::Pick { ops, .. } = &sh.item.kind {
                        if let Some(op) = ops.get(i).cloned() {
                            self.run_op(ui, op);
                        }
                    } else {
                        self.commit(ui, idx, State::Choice(Some(i)), false);
                    }
                }
            }
            Event::Changed(w) if w == self.search.id() => self.on_search(ui),
            Event::Changed(w) => {
                if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                {
                    match sh.ctl {
                        Ctl::Spin(id) => {
                            let v = ui.get(id).map_or(0.0, SpinBox::value);
                            // Edits of the display draft change nothing
                            // outside Settings: no need to wait.
                            let draft = match &sh.item.kind {
                                Kind::Level { op, .. } if op.is_draft_edit() => {
                                    Some(op.with_level(v))
                                }
                                _ => None,
                            };
                            match draft {
                                Some(op) => self.run_op(ui, op),
                                None => self.schedule(idx, State::Number(v)),
                            }
                        }
                        Ctl::Text(id) => {
                            // Text fields apply on Enter or when the focus
                            // leaves them, never while typing: hold the
                            // text without a timer.
                            let t = ui
                                .get(id)
                                .map(|t| t.value().to_string())
                                .unwrap_or_default();
                            let key = sh.item.id.clone();
                            self.debounce.touch(&key, State::Text(t));
                        }
                        Ctl::Rows { .. } => self.filter_rows(ui, idx),
                        _ => {}
                    }
                }
            }
            Event::Submitted(w) => {
                if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                    && let Ctl::Text(id) = sh.ctl
                {
                    let t = ui
                        .get(id)
                        .map(|t| t.value().to_string())
                        .unwrap_or_default();
                    let key = sh.item.id.clone();
                    self.debounce.cancel(&key);
                    self.commit(ui, idx, State::Text(t), false);
                }
            }
            Event::Toggled(w, on) => {
                if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                {
                    match sh.item.kind.clone() {
                        Kind::Setting(_) => self.commit(ui, idx, State::On(on), false),
                        Kind::Flip { op, .. } => self.run_op(ui, op.with_on(on)),
                        Kind::Switch { toggle, .. } => self.toggle(ui, toggle, on),
                        _ => {}
                    }
                }
            }
            Event::Clicked(w) => {
                if let Some(idx) = self.reset_position(w) {
                    self.reset(ui, idx);
                } else if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                {
                    match (&sh.ctl, sh.item.kind.clone()) {
                        (_, Kind::Action { action, .. }) => self.action(ui, action),
                        (Ctl::Do(a, _), Kind::Do { op, extra, .. }) => {
                            let op = if a.id() == w {
                                Some(op)
                            } else {
                                extra.map(|e| e.1)
                            };
                            if let Some(op) = op {
                                self.run_op(ui, op);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            _ => {}
        }
    }
}

impl App for Settings {
    fn wire(&mut self, wire: &mut Wire<'_>, waker: &Waker) {
        if let Some(o) = outputs::Outputs::bind(wire, waker.clone()) {
            self.started.outputs = Some(Box::new(move |c| o.command(c)));
        }
    }

    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.ensure_data(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<Msg>() {
            Ok(m) => return self.handle(ui, *m),
            Err(other) => other,
        };
        let msg = match msg.downcast::<Update>() {
            Ok(u) => return self.handle(ui, Msg::Live(*u)),
            Err(other) => other,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            // Whatever the worker was doing is over; nothing waits for it.
            self.jobs.clear();
            self.applying.clear();
            self.login_busy = false;
            self.rebuild(ui);
            self.say(ui, &f.to_string(), true);
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, name: &str) {
        if name == config::FILE {
            self.config_reloaded(ui);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.on_event(ui, e);
        self.commit_unfocused_text(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testenv::Tmp;
    use rot_ui::theme::builtin_tokens;
    use rot_ui::{SurfaceRequest, Value};

    fn no_apply(_: &Env, _: Target) -> Result<(), String> {
        Ok(())
    }

    fn app(tmp: &Tmp, open: &str) -> (Ui, Settings) {
        let mut ui = Ui::new(&builtin_tokens());
        let mut s = Settings::build(&mut ui, tmp.env(), Some(open)).unwrap();
        s.after_write = no_apply;
        (ui, s)
    }

    /// What the status bar says.
    fn status(ui: &Ui, s: &Settings) -> String {
        ui.get(s.status)
            .and_then(|b| b.message().map(|(t, _)| t.to_string()))
            .unwrap_or_default()
    }

    /// The dialogs opened since the last call.
    fn opened(ui: &mut Ui) -> Vec<DialogId> {
        ui.take_surface_requests()
            .into_iter()
            .filter_map(|r| match r {
                SurfaceRequest::OpenDialog { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    /// The result of a dialog that ended with `button` and these text values.
    fn answer(button: u32, values: &[(&str, &str)]) -> DialogResult {
        DialogResult {
            button: Some(button),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), Value::Text(v.to_string())))
                .collect(),
        }
    }

    fn shown_idx(s: &Settings, id: &str) -> usize {
        s.shown().iter().position(|x| x.item.id == id).unwrap()
    }

    #[test]
    fn a_refresh_updates_the_widgets_in_place_and_keeps_the_focus() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "windows");
        let i = shown_idx(&s, "windows.gaps_inner");
        let Ctl::Spin(old) = s.shown()[i].ctl else {
            panic!("a spin box")
        };
        ui.set_focus(Some(old.id()));
        s.rebuild(&mut ui);
        let Ctl::Spin(new) = s.shown()[shown_idx(&s, "windows.gaps_inner")].ctl else {
            panic!("a spin box")
        };
        assert_eq!(old.id(), new.id(), "the widgets stay");
        assert_eq!(ui.focused(), Some(new.id()));
        // Focus outside the page content (the search field) is left alone.
        ui.set_focus(Some(s.search.id()));
        s.rebuild(&mut ui);
        assert_eq!(ui.focused(), Some(s.search.id()));
    }

    #[test]
    fn a_changed_shape_rebuilds_the_page_and_the_focused_control_returns() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "sound");
        let before = s.shown().len();
        s.data.audio = Feed::Up(AudioState {
            sinks: vec![dev(9001, "Speakers")],
            default_sink: Some(9001),
            ..AudioState::default()
        });
        s.rebuild(&mut ui);
        assert!(s.shown().len() > before, "the device controls appeared");
        let Ctl::Switch(mute) = s.shown()[shown_idx(&s, "sound.out.mute")].ctl else {
            panic!("a switch")
        };
        ui.set_focus(Some(mute.id()));
        s.data.audio = Feed::Up(AudioState {
            sinks: vec![dev(9001, "Speakers"), dev(9002, "Headphones")],
            default_sink: Some(9001),
            ..AudioState::default()
        });
        s.rebuild(&mut ui);
        let Ctl::Switch(mute) = s.shown()[shown_idx(&s, "sound.out.mute")].ctl else {
            panic!("a switch")
        };
        assert_eq!(ui.focused(), Some(mute.id()));
    }

    #[test]
    fn appearance_page_lists_every_setting_with_a_control() {
        let tmp = Tmp::new();
        let (_ui, s) = app(&tmp, "appearance");
        for id in [
            "appearance.palette",
            "appearance.mode",
            "appearance.accent",
            "appearance.font",
            "appearance.size",
            "appearance.mono_font",
            "appearance.density",
            "appearance.motion",
        ] {
            let sh = &s.shown()[shown_idx(&s, id)];
            assert!(!matches!(sh.ctl, Ctl::Static), "{id} has no control");
            assert!(sh.reset.is_some());
        }
    }

    #[test]
    fn changing_a_control_writes_the_file_and_reset_removes_it() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.mode");
        let Ctl::Radio(id) = s.shown()[i].ctl else {
            panic!("mode is a radio group")
        };
        // Reset starts disabled: nothing differs from the default.
        let rb = s.shown()[i].reset.unwrap();
        assert!(!ui.get(rb).is_none());
        s.event(&mut ui, Event::SelectionChanged(id.id(), 1));
        let file = Target::Rot.user_path(&tmp.env());
        let text = rot_sys::fsutil::read_capped(&file, 1 << 20).unwrap();
        assert!(text.contains("mode = \"light\""), "{text}");
        // Same selection again writes nothing new.
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        s.event(&mut ui, Event::SelectionChanged(id.id(), 1));
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );

        s.event(&mut ui, Event::Clicked(rb.id()));
        let text = rot_sys::fsutil::read_capped(&file, 1 << 20).unwrap();
        assert!(!text.contains("mode"), "{text}");
        assert_eq!(ui.get(id).unwrap().value(), 2, "back to Auto");
    }

    #[test]
    fn invalid_text_is_refused_with_a_message_and_the_file_is_untouched() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.accent-hex");
        let Ctl::Text(id) = s.shown()[i].ctl else {
            panic!("custom accent is text")
        };
        ui.get_mut(id).unwrap().set_value("not a colour");
        s.event(&mut ui, Event::Submitted(id.id()));
        assert!(!Target::Rot.user_path(&tmp.env()).exists());
        let msg = status(&ui, &s);
        assert!(msg.contains("not a colour"), "{msg}");
        assert_eq!(ui.get(id).unwrap().value(), "palette", "reverted");
    }

    #[test]
    fn typing_in_a_text_field_writes_nothing_until_enter_or_focus_leaves() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.accent-hex");
        let Ctl::Text(id) = s.shown()[i].ctl else {
            panic!("custom accent is text")
        };
        let file = Target::Rot.user_path(&tmp.env());
        ui.set_focus(Some(id.id()));
        for t in ["#", "#1", "#12", "#123456"] {
            ui.get_mut(id).unwrap().set_value(t);
            s.event(&mut ui, Event::Changed(id.id()));
        }
        assert!(!file.exists(), "nothing written while typing");
        s.handle(
            &mut ui,
            Msg::Debounce {
                key: "appearance.accent-hex".into(),
                seq: 0,
            },
        );
        assert!(!file.exists(), "no timer applies it either");
        s.event(&mut ui, Event::Submitted(id.id()));
        assert!(
            rot_sys::fsutil::read_capped(&file, 1 << 20)
                .unwrap()
                .contains("#123456")
        );
    }

    #[test]
    fn leaving_a_text_field_applies_what_was_typed() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        let i = shown_idx(&s, "appearance.accent-hex");
        let Ctl::Text(id) = s.shown()[i].ctl else {
            panic!("custom accent is text")
        };
        let file = Target::Rot.user_path(&tmp.env());
        ui.set_focus(Some(id.id()));
        ui.get_mut(id).unwrap().set_value("#abcdef");
        s.event(&mut ui, Event::Changed(id.id()));
        assert!(!file.exists());
        ui.set_focus(Some(s.stack.id()));
        s.event(&mut ui, Event::Cancel);
        assert!(
            rot_sys::fsutil::read_capped(&file, 1 << 20)
                .unwrap()
                .contains("#abcdef")
        );
    }

    #[test]
    fn windows_spin_box_writes_integers() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "windows");
        let i = shown_idx(&s, "windows.gaps_inner");
        let Ctl::Spin(id) = s.shown()[i].ctl else {
            panic!("gaps are spin boxes")
        };
        let file = Target::Wm.user_path(&tmp.env());
        // Stepping holds the write back until the value is quiet.
        for v in [9.0, 10.0, 11.0, 12.0] {
            ui.get_mut(id).unwrap().set_value(v);
            s.event(&mut ui, Event::Changed(id.id()));
        }
        assert!(!file.exists(), "nothing written while stepping");
        s.flush_pending(&mut ui);
        let text = rot_sys::fsutil::read_capped(&file, 1 << 20).unwrap();
        assert!(text.contains("gaps_inner = 12"), "{text}");
    }

    #[test]
    fn debounce_message_writes_once_and_stale_ones_do_nothing() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "windows");
        let i = shown_idx(&s, "windows.gaps_inner");
        let Ctl::Spin(id) = s.shown()[i].ctl else {
            panic!("gaps are spin boxes")
        };
        let key = "windows.gaps_inner".to_string();
        let file = Target::Wm.user_path(&tmp.env());
        ui.get_mut(id).unwrap().set_value(7.0);
        s.event(&mut ui, Event::Changed(id.id()));
        let stale = s.debounce.touch(&key, State::Number(7.0)) - 1;
        s.handle(
            &mut ui,
            Msg::Debounce {
                key: key.clone(),
                seq: stale,
            },
        );
        assert!(!file.exists());
        let seq = s.debounce.touch(&key, State::Number(7.0));
        s.handle(&mut ui, Msg::Debounce { key, seq });
        assert!(
            rot_sys::fsutil::read_capped(&file, 1 << 20)
                .unwrap()
                .contains("gaps_inner = 7")
        );
    }

    #[test]
    fn slow_jobs_show_a_busy_control_until_their_message_arrives() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "updates");
        let news = s
            .shown()
            .iter()
            .position(|x| {
                matches!(
                    x.item.kind,
                    Kind::Action {
                        action: Action::ShowNews,
                        ..
                    }
                )
            })
            .unwrap();
        assert!(matches!(s.shown()[news].ctl, Ctl::Button(_)));
        let Ctl::Button(b) = s.shown()[news].ctl else {
            panic!("a button")
        };
        s.jobs.push(Job::News);
        s.rebuild(&mut ui);
        assert!(ui.is_disabled(b), "busy: the button cannot start it twice");
        assert_eq!(ui.get(b).unwrap().label(), "Working\u{2026}");
        s.handle(&mut ui, Msg::News(Err("offline".into())));
        assert!(s.jobs.is_empty());
        assert!(!ui.is_disabled(b));
        assert!(status(&ui, &s).contains("offline"));
    }

    #[test]
    fn a_result_clears_only_its_own_message() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        s.say(&mut ui, "Saving failed: disk full", true);
        s.jobs.push(Job::News);
        s.handle(&mut ui, Msg::News(Ok(vec![])));
        assert!(status(&ui, &s).contains("disk full"));
        s.jobs.push(Job::Updates);
        s.handle(
            &mut ui,
            Msg::Updates {
                pending: Err("x".into()),
                timer: Err("y".into()),
            },
        );
        assert!(status(&ui, &s).contains("disk full"));
        s.say_as(&mut ui, Some("news"), "offline", true);
        s.handle(&mut ui, Msg::News(Ok(vec![])));
        assert_eq!(status(&ui, &s), "");
    }

    #[test]
    fn quit_waits_for_work_in_flight_and_a_second_request_forces_it() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        s.applying.push(Target::Rot);
        s.request_quit(&mut ui);
        assert!(!ui.should_quit());
        s.handle(
            &mut ui,
            Msg::Applied {
                target: Target::Rot,
                label: "x".into(),
                result: Ok(()),
            },
        );
        assert!(ui.should_quit());
        let (mut ui, mut s) = app(&tmp, "appearance");
        s.jobs.push(Job::About);
        s.request_quit(&mut ui);
        s.request_quit(&mut ui);
        assert!(ui.should_quit());
    }

    #[test]
    fn search_shows_matches_from_other_pages_and_clears() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        ui.get_mut(s.search).unwrap().set_value("gap");
        s.event(&mut ui, Event::Changed(s.search.id()));
        let ids: Vec<&str> = s.shown().iter().map(|x| x.item.id.as_str()).collect();
        assert!(ids.contains(&"windows.gaps_inner"), "{ids:?}");
        assert!(!ids.contains(&"appearance.mode"));
        s.event(&mut ui, Event::Cancel);
        assert!(s.shown().iter().any(|x| x.item.id == "appearance.mode"));
    }

    #[test]
    fn alt_up_down_moves_between_categories_and_clamps() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "appearance");
        s.event(&mut ui, Event::Command("next-category".into()));
        assert_eq!(s.pages[s.current].id, "displays");
        s.event(&mut ui, Event::Command("prev-category".into()));
        s.event(&mut ui, Event::Command("prev-category".into()));
        assert_eq!(s.current, 0);
        assert_eq!(ui.get(s.stack).unwrap().value(), 0);
    }

    #[test]
    fn unknown_page_is_an_error_naming_the_pages() {
        let tmp = Tmp::new();
        let mut ui = Ui::new(&builtin_tokens());
        let e = Settings::build(&mut ui, tmp.env(), Some("storage"))
            .err()
            .unwrap();
        assert!(e.to_string().contains("appearance"), "{e}");
    }

    #[test]
    fn no_placeholder_pages_are_listed() {
        let tmp = Tmp::new();
        let (_ui, s) = app(&tmp, "appearance");
        let ids: Vec<&str> = s.pages.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            [
                "appearance",
                "displays",
                "sound",
                "network",
                "bluetooth",
                "power",
                "windows",
                "keyboard",
                "default-applications",
                "users",
                "login",
                "updates",
                "about"
            ]
        );
    }

    #[test]
    fn pages_lay_out_and_paint_off_screen() {
        let tmp = Tmp::new();
        for page in [
            "appearance",
            "displays",
            "sound",
            "network",
            "power",
            "windows",
            "keyboard",
            "default-applications",
            "users",
            "login",
        ] {
            let (mut ui, mut s) = app(&tmp, page);
            for q in ["", "font", "zzzz"] {
                ui.get_mut(s.search).unwrap().set_value(q);
                s.event(&mut ui, Event::Changed(s.search.id()));
                ui.resize(960.0, 640.0, 1.0);
                let (w, h) = ui.buffer_size();
                let mut buf = vec![0u8; (w * h * 4) as usize];
                let damage = ui.take_damage();
                let mut p = rot_ui::Painter::new(&mut buf, w, h, rot_ui::PixelOrder::Bgra);
                ui.paint(&mut p, damage.rects());
                assert!(buf.iter().any(|b| *b != 0), "{page} {q:?} painted nothing");
            }
        }
    }

    // -- live pages ------------------------------------------------------

    use crate::backends::audio::{AudioState, Device};
    use crate::backends::nm::{Ap, DevKind, DevState, Device as NetDevice, NetState, Security};
    use crate::backends::outputs::{Head, Mode, Transform};
    use std::sync::Mutex;

    /// Actions recorded by [`record`] (tests of one binary share it, so
    /// each test filters on its own ids).
    static ACTS: Mutex<Vec<(Op, bool)>> = Mutex::new(Vec::new());

    fn record(op: &Op, secret: Option<&Secret>) -> Result<(), String> {
        ACTS.lock()
            .unwrap()
            .push((op.clone(), secret.is_some_and(|s| s.expose() == "hunter22")));
        Ok(())
    }

    fn acted(f: impl Fn(&Op) -> bool) -> Vec<(Op, bool)> {
        ACTS.lock()
            .unwrap()
            .iter()
            .filter(|(o, _)| f(o))
            .cloned()
            .collect()
    }

    fn live_app(tmp: &Tmp, page: &str) -> (Ui, Settings) {
        let (ui, mut s) = app(tmp, page);
        s.act = record;
        (ui, s)
    }

    fn dev(id: u32, label: &str) -> Device {
        Device {
            id,
            name: format!("n{id}"),
            label: label.into(),
            percent: 40,
            muted: false,
        }
    }

    #[test]
    fn sound_controls_send_ops_for_the_chosen_device_and_volume() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "sound");
        s.data.audio = Feed::Up(AudioState {
            sinks: vec![dev(9001, "Speakers"), dev(9002, "Headphones")],
            default_sink: Some(9001),
            ..AudioState::default()
        });
        s.rebuild(&mut ui);
        let Ctl::Combo(c) = s.shown()[shown_idx(&s, "sound.out.device")].ctl else {
            panic!("a combo")
        };
        s.event(&mut ui, Event::SelectionChanged(c.id(), 1));
        assert_eq!(
            acted(|o| matches!(o, Op::AudioDefault { id: 9002 })).len(),
            1
        );
        let vol = shown_idx(&s, "sound.out.volume");
        let Ctl::Spin(v) = s.shown()[vol].ctl else {
            panic!("a spin box")
        };
        ui.get_mut(v).unwrap().set_value(65.0);
        s.event(&mut ui, Event::Changed(v.id()));
        s.flush_pending(&mut ui);
        assert_eq!(
            acted(|o| matches!(o, Op::AudioVolume { id: 9001, percent } if *percent == 65.0)).len(),
            1
        );
        let Ctl::Switch(m) = s.shown()[shown_idx(&s, "sound.out.mute")].ctl else {
            panic!("a switch")
        };
        s.event(&mut ui, Event::Toggled(m.id(), true));
        assert_eq!(
            acted(|o| matches!(o, Op::AudioMute { id: 9001, on: true })).len(),
            1
        );
    }

    fn net_state() -> NetState {
        NetState {
            wifi_enabled: true,
            wwan_enabled: true,
            devices: vec![NetDevice {
                path: "/d/2".into(),
                iface: "wlan0".into(),
                kind: DevKind::Wifi,
                state: DevState::Disconnected,
                ip4: None,
                connection: None,
            }],
            aps: vec![Ap {
                path: "/ap/1".into(),
                device: "/d/2".into(),
                ssid: "Cafe9001".into(),
                strength: 60,
                security: Security::WpaPsk,
                active: false,
                known: false,
            }],
        }
    }

    #[test]
    fn a_new_wifi_network_asks_for_the_password_and_only_nm_gets_it() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "network");
        s.data.net = Feed::Up(net_state());
        s.rebuild(&mut ui);
        let i = shown_idx(&s, "network.wifi.Cafe9001");
        let Ctl::Do(connect, _) = s.shown()[i].ctl else {
            panic!("a button")
        };
        s.event(&mut ui, Event::Clicked(connect.id()));
        let dialog = opened(&mut ui).pop().expect("password dialog open");
        assert!(
            acted(|o| matches!(o, Op::WifiConnect { ssid, .. } if ssid == "Cafe9001")).is_empty(),
            "nothing runs before the password is typed"
        );
        let Some(Ask::Wifi(op)) = ui.dialog_tag::<Ask>(dialog) else {
            panic!("tagged with the connect")
        };
        assert!(!format!("{op:?}").contains("hunter22"));
        s.event(
            &mut ui,
            Event::DialogClosed(
                dialog,
                answer(dialogs::CONNECT, &[(dialogs::PASSWORD, "hunter22")]),
            ),
        );
        let ran = acted(|o| matches!(o, Op::WifiConnect { ssid, .. } if ssid == "Cafe9001"));
        assert_eq!(ran.len(), 1);
        assert!(ran[0].1, "the secret reached the action");
        assert!(ui.dialog_tag::<Ask>(dialog).is_none());
        // Cancelling runs nothing.
        s.event(&mut ui, Event::Clicked(connect.id()));
        let dialog = opened(&mut ui).pop().expect("asks again");
        s.event(
            &mut ui,
            Event::DialogClosed(dialog, answer(dialogs::CANCEL, &[])),
        );
        assert_eq!(
            acted(|o| matches!(o, Op::WifiConnect { ssid, .. } if ssid == "Cafe9001")).len(),
            1
        );
    }

    #[test]
    fn bluetooth_controls_run_their_ops() {
        use crate::backends::bluez::{Adapter, BtDevice, BtState};
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "bluetooth");
        s.data.bt = Feed::Up(BtState {
            adapter: Some(Adapter {
                path: "/org/bluez/hci0".into(),
                name: "laptop".into(),
                powered: true,
                discoverable: false,
                discovering: false,
            }),
            devices: vec![BtDevice {
                path: "/org/bluez/hci0/dev_1".into(),
                address: "11:22".into(),
                name: "Buds".into(),
                icon: None,
                paired: false,
                connected: false,
                trusted: false,
                battery: None,
            }],
        });
        s.rebuild(&mut ui);
        let i = shown_idx(&s, "bluetooth.11:22.act");
        let Ctl::Do(pair, Some(remove)) = s.shown()[i].ctl else {
            panic!("two buttons")
        };
        s.event(&mut ui, Event::Clicked(pair.id()));
        assert_eq!(acted(|o| matches!(o, Op::BtPair { .. })).len(), 1);
        s.event(&mut ui, Event::Clicked(remove.id()));
        assert_eq!(acted(|o| matches!(o, Op::BtRemove { .. })).len(), 1);
        let i = shown_idx(&s, "bluetooth.scan");
        let Ctl::Do(scan, _) = s.shown()[i].ctl else {
            panic!("a button")
        };
        s.event(&mut ui, Event::Clicked(scan.id()));
        assert_eq!(acted(|o| matches!(o, Op::BtScan { on: true, .. })).len(), 1);
    }

    #[test]
    fn pairing_questions_open_dialogs_and_cancel_takes_them_down() {
        use crate::backends::bluez::AgentEvent;
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "bluetooth");
        s.bt_agent(
            &mut ui,
            AgentEvent::Ask {
                id: 7,
                device: "/org/bluez/hci0/dev_1".into(),
                kind: AskKind::Confirm { passkey: 123456 },
            },
        );
        s.bt_agent(
            &mut ui,
            AgentEvent::Ask {
                id: 8,
                device: "/org/bluez/hci0/dev_1".into(),
                kind: AskKind::Pin,
            },
        );
        let asked = opened(&mut ui);
        assert_eq!(asked.len(), 2);
        assert_eq!(s.bt_open.len(), 2);
        // The user answers one (no worker in tests: nothing to deliver to).
        s.event(
            &mut ui,
            Event::DialogClosed(
                asked[1],
                answer(dialogs::CONNECT, &[(dialogs::CODE, "0000")]),
            ),
        );
        assert_eq!(s.bt_open.len(), 1);
        // BlueZ cancels the other.
        s.bt_agent(&mut ui, AgentEvent::Cancelled(vec![7]));
        assert!(s.bt_open.is_empty());
        assert!(ui.dialog_tag::<Ask>(asked[0]).is_none());
        assert!(
            ui.take_surface_requests()
                .iter()
                .any(|r| matches!(r, SurfaceRequest::CloseDialog(d) if *d == asked[0]))
        );
        assert!(status(&ui, &s).contains("cancelled"));
        s.bt_agent(
            &mut ui,
            AgentEvent::ShowPasskey {
                device: "/org/bluez/hci0/dev_1".into(),
                passkey: 42,
                entered: 1,
            },
        );
        assert!(status(&ui, &s).contains("000042"));
    }

    #[test]
    fn a_saved_wifi_network_connects_without_asking() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "network");
        let mut n = net_state();
        n.aps[0].ssid = "Home9002".into();
        n.aps[0].known = true;
        s.data.net = Feed::Up(n);
        s.rebuild(&mut ui);
        let Ctl::Do(connect, Some(forget)) = s.shown()[shown_idx(&s, "network.wifi.Home9002")].ctl
        else {
            panic!("connect and forget")
        };
        s.event(&mut ui, Event::Clicked(connect.id()));
        assert!(opened(&mut ui).is_empty(), "no question");
        s.event(&mut ui, Event::Clicked(forget.id()));
        assert_eq!(
            acted(|o| matches!(o, Op::WifiConnect { ssid, .. } if ssid == "Home9002")).len(),
            1
        );
        assert_eq!(
            acted(|o| matches!(o, Op::WifiForget { ssid } if ssid == "Home9002")).len(),
            1
        );
    }

    fn head(name: &str) -> Head {
        let m = |w, h, hz| Mode {
            w,
            h,
            mhz: hz * 1000,
            preferred: false,
        };
        Head {
            name: name.into(),
            make: "Dell".into(),
            model: "U2720Q".into(),
            description: "Dell U2720Q".into(),
            enabled: true,
            modes: vec![m(1920, 1080, 60), m(3840, 2160, 60)],
            current: Some(1),
            scale: 1.0,
            x: 0,
            y: 0,
            transform: Transform::Normal,
        }
    }

    fn displays_app(tmp: &Tmp) -> (Ui, Settings, calloop_channel::Channel<OutCmd>) {
        let (mut ui, mut s) = live_app(tmp, "displays");
        let (tx, rx) = calloop_channel::channel::<OutCmd>();
        s.started.outputs = Some(Box::new(move |c| tx.send(c).is_ok()));
        s.handle(
            &mut ui,
            Msg::Live(Update::Outputs(Ok(vec![head("DP-1"), head("HDMI-A-1")]))),
        );
        (ui, s, rx)
    }

    use smithay_client_toolkit::reexports::calloop::channel as calloop_channel;

    fn draft_scale(s: &Settings) -> f64 {
        let Feed::Up(st) = &s.data.displays else {
            panic!("displays are up")
        };
        st.draft[0].scale
    }

    #[test]
    fn apply_asks_to_keep_and_keeping_ends_it() {
        let tmp = Tmp::new();
        let (mut ui, mut s, _rx) = displays_app(&tmp);
        let Ctl::Combo(sc) = s.shown()[shown_idx(&s, "displays.DP-1.scale")].ctl else {
            panic!("a combo")
        };
        s.event(&mut ui, Event::SelectionChanged(sc.id(), 2));
        assert_eq!(draft_scale(&s), 1.5, "an edit changes the draft only");
        let apply = shown_idx(&s, "displays.apply");
        let Ctl::Do(btn, _) = s.shown()[apply].ctl else {
            panic!("a button")
        };
        s.event(&mut ui, Event::Clicked(btn.id()));
        assert!(s.reverter.busy());
        let token = 1;
        s.handle(
            &mut ui,
            Msg::Live(Update::OutputsApplied {
                token,
                result: Ok(()),
            }),
        );
        let (dialog, t) = s.keep.expect("the keep dialog is open");
        assert_eq!(t, token);
        s.event(
            &mut ui,
            Event::DialogClosed(dialog, answer(MESSAGE_CONFIRM, &[])),
        );
        assert!(!s.reverter.busy());
        assert!(status(&ui, &s).contains("kept"));
        // A timer that fires later does nothing.
        s.handle(&mut ui, Msg::KeepTimeout { token });
        assert!(!s.reverter.busy());
    }

    #[test]
    fn unconfirmed_settings_revert_and_the_draft_returns_to_the_running_state() {
        let tmp = Tmp::new();
        let (mut ui, mut s, _rx) = displays_app(&tmp);
        s.run_op(
            &mut ui,
            Op::OutScalePreset {
                head: "DP-1".into(),
                index: 4,
            },
        );
        s.run_op(&mut ui, Op::OutApply);
        s.handle(
            &mut ui,
            Msg::Live(Update::OutputsApplied {
                token: 1,
                result: Ok(()),
            }),
        );
        s.handle(&mut ui, Msg::KeepTimeout { token: 1 });
        assert!(s.reverter.busy(), "reverting");
        s.handle(
            &mut ui,
            Msg::Live(Update::OutputsApplied {
                token: 2,
                result: Ok(()),
            }),
        );
        assert!(!s.reverter.busy());
        assert_eq!(draft_scale(&s), 1.0);
        // The timeout closed the dialog itself; a stray result is ignored.
        assert!(s.keep.is_none(), "the dialog is closed with the revert");
        assert!(
            ui.take_surface_requests()
                .iter()
                .any(|r| matches!(r, SurfaceRequest::CloseDialog(_))),
            "the app asked rot-ui to close it"
        );
    }

    #[test]
    fn a_refused_apply_leaves_the_draft_and_says_why() {
        let tmp = Tmp::new();
        let (mut ui, mut s, _rx) = displays_app(&tmp);
        s.run_op(
            &mut ui,
            Op::OutX {
                head: "HDMI-A-1".into(),
                value: 1920.0,
            },
        );
        s.run_op(&mut ui, Op::OutApply);
        s.handle(
            &mut ui,
            Msg::Live(Update::OutputsApplied {
                token: 1,
                result: Err("rot-wm refused this configuration".into()),
            }),
        );
        assert!(!s.reverter.busy());
        assert!(s.keep.is_none());
        let Feed::Up(st) = &s.data.displays else {
            panic!()
        };
        assert!(st.dirty(), "the edit is still there to fix");
        assert!(status(&ui, &s).contains("refused"));
    }

    #[test]
    fn save_writes_the_running_layout_and_refuses_unapplied_edits() {
        let tmp = Tmp::new();
        let (mut ui, mut s, _rx) = displays_app(&tmp);
        s.run_op(
            &mut ui,
            Op::OutScalePreset {
                head: "DP-1".into(),
                index: 1,
            },
        );
        s.run_op(&mut ui, Op::OutSave);
        assert!(!Target::Wm.user_path(&tmp.env()).exists());
        assert!(status(&ui, &s).contains("Apply or discard"));
        s.run_op(&mut ui, Op::OutReset);
        s.run_op(&mut ui, Op::OutSave);
        let text =
            rot_sys::fsutil::read_capped(&Target::Wm.user_path(&tmp.env()), 1 << 20).unwrap();
        assert!(text.contains("name = \"DP-1\""), "{text}");
        assert!(text.contains("mode = \"3840x2160@60\""), "{text}");
    }

    #[test]
    fn mime_default_choice_runs_the_mime_op() {
        use crate::backends::mime::{MimeState, RoleView};
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "default-applications");
        s.data.mime = Feed::Up(MimeState {
            roles: vec![RoleView {
                role: 3,
                current: Some("a9003.desktop".into()),
                candidates: vec![
                    ("a9003.desktop".into(), "A".into()),
                    ("b9003.desktop".into(), "B".into()),
                ],
                error: None,
            }],
        });
        s.rebuild(&mut ui);
        let Ctl::Combo(c) = s.shown()[shown_idx(&s, "defaults.editor")].ctl else {
            panic!("a combo")
        };
        s.event(&mut ui, Event::SelectionChanged(c.id(), 1));
        assert_eq!(
            acted(|o| matches!(o, Op::MimeDefault { role: 3, id } if id == "b9003.desktop")).len(),
            1
        );
    }

    #[test]
    fn power_profile_radio_sends_the_profile() {
        use crate::backends::power::Profiles;
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "power");
        s.data.profiles = Feed::Up(Profiles {
            available: vec!["power-saver".into(), "balanced".into(), "perf9004".into()],
            active: "balanced".into(),
            degraded: None,
        });
        s.rebuild(&mut ui);
        let Ctl::Radio(r) = s.shown()[shown_idx(&s, "power.profile")].ctl else {
            panic!("a radio group")
        };
        s.event(&mut ui, Event::SelectionChanged(r.id(), 2));
        assert_eq!(
            acted(|o| matches!(o, Op::Profile(p) if p == "perf9004")).len(),
            1
        );
        // The screen timeout is the ordinary validated wm.toml setting.
        let dpms = &s.shown()[shown_idx(&s, "power.dpms")];
        assert!(matches!(dpms.ctl, Ctl::Spin(_)));
    }

    #[test]
    fn backend_updates_only_redraw_the_page_that_is_shown() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = live_app(&tmp, "appearance");
        let before = s.shown().len();
        s.handle(
            &mut ui,
            Msg::Live(Update::Audio(Err("pw-dump is not installed".into()))),
        );
        assert_eq!(s.shown().len(), before);
        assert!(matches!(s.data.audio, Feed::Down(_)));
    }

    fn first_control(s: &Settings) -> WidgetId {
        s.shown()
            .iter()
            .flat_map(Shown::focusable)
            .next()
            .expect("the page has a control")
    }

    #[test]
    fn after_a_page_switch_tab_enters_the_new_page_and_focus_is_never_lost() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = app(&tmp, "windows");
        ui.resize(960.0, 640.0, 1.0);
        // Alt+Down while a control of the old page has the focus.
        let old = first_control(&s);
        ui.set_focus(Some(old));
        s.event(&mut ui, Event::Command("next-category".into()));
        assert_eq!(
            ui.focused(),
            Some(s.stack.id()),
            "focus moves to the sidebar, not to nothing"
        );
        // Tab: the first control of the new page (not the menu bar, where a
        // lost focus would restart).
        assert!(ui.focus_next(true));
        assert_eq!(ui.focused(), Some(first_control(&s)));

        // The sidebar keeps the focus when it was used.
        ui.set_focus(Some(s.stack.id()));
        s.event(&mut ui, Event::Command("prev-category".into()));
        assert_eq!(ui.focused(), Some(s.stack.id()));
        s.event(&mut ui, Event::SelectionChanged(s.stack.id(), 0));
        assert_eq!(s.current, 0);
        assert_eq!(ui.focused(), Some(s.stack.id()));
        assert!(ui.focus_next(true));
        assert_eq!(ui.focused(), Some(first_control(&s)));

        // Focus in the search field stays there.
        ui.set_focus(Some(s.search.id()));
        s.event(&mut ui, Event::Command("next-category".into()));
        assert_eq!(ui.focused(), Some(s.search.id()));
    }

    fn users_state() -> Feed<crate::backends::users::UsersState> {
        use crate::backends::users::{Account, UsersState};
        Feed::Up(UsersState {
            accounts: vec![
                Account {
                    login: "alice".into(),
                    uid: 1000,
                    full_name: "Alice".into(),
                    admin: true,
                },
                Account {
                    login: "bob".into(),
                    uid: 1001,
                    full_name: String::new(),
                    admin: false,
                },
            ],
            current: "alice".into(),
        })
    }

    fn users_app(tmp: &Tmp) -> (Ui, Settings) {
        let (mut ui, mut s) = live_app(tmp, "users");
        s.data.users = users_state();
        s.data.accounts = Some(true);
        s.rebuild(&mut ui);
        (ui, s)
    }

    fn click(ui: &mut Ui, s: &mut Settings, id: &str) {
        let Ctl::Do(b, _) = s.shown()[shown_idx(s, id)].ctl else {
            panic!("{id}: a button")
        };
        s.event(ui, Event::Clicked(b.id()));
    }

    #[test]
    fn users_dialogs_validate_and_only_then_run_accountsservice_ops() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = users_app(&tmp);
        // Full name.
        click(&mut ui, &mut s, "users.alice.name");
        let d = opened(&mut ui).pop().expect("dialog");
        s.event(
            &mut ui,
            Event::DialogClosed(
                d,
                answer(dialogs::CONNECT, &[("full", "  Alice Q. Example ")]),
            ),
        );
        assert_eq!(
            acted(|o| matches!(o, Op::UserFullName { full, .. } if full == "Alice Q. Example"))
                .len(),
            1
        );
        // Invalid input is refused with a message and runs nothing.
        click(&mut ui, &mut s, "users.add");
        let d = opened(&mut ui).pop().expect("dialog");
        s.event(
            &mut ui,
            Event::DialogClosed(
                d,
                answer(dialogs::CONNECT, &[("user", "Bad Name"), ("full", "")]),
            ),
        );
        assert!(acted(|o| matches!(o, Op::UserAdd { .. })).is_empty());
        // A valid user is added; Cancel adds nothing.
        click(&mut ui, &mut s, "users.add");
        let d = opened(&mut ui).pop().expect("dialog");
        s.event(
            &mut ui,
            Event::DialogClosed(
                d,
                answer(dialogs::CONNECT, &[("user", "carol9"), ("full", "Carol")]),
            ),
        );
        assert_eq!(
            acted(
                |o| matches!(o, Op::UserAdd { user, full } if user == "carol9" && full == "Carol")
            )
            .len(),
            1
        );
        click(&mut ui, &mut s, "users.add");
        let d = opened(&mut ui).pop().expect("dialog");
        s.event(
            &mut ui,
            Event::DialogClosed(d, answer(dialogs::CANCEL, &[])),
        );
        assert_eq!(acted(|o| matches!(o, Op::UserAdd { .. })).len(), 1);
        assert!(ui.dialog_tag::<Ask>(d).is_none(), "the tag is taken back");
        // Remove asks first.
        click(&mut ui, &mut s, "users.bob.remove");
        assert!(acted(|o| matches!(o, Op::UserRemove { uid: 1001, .. })).is_empty());
        let d = opened(&mut ui).pop().expect("dialog");
        s.event(
            &mut ui,
            Event::DialogClosed(d, answer(MESSAGE_CONFIRM, &[])),
        );
        assert_eq!(
            acted(|o| matches!(o, Op::UserRemove { uid: 1001, .. })).len(),
            1
        );
    }

    #[test]
    fn administrator_switch_and_password_button_run_their_ops() {
        let tmp = Tmp::new();
        let (mut ui, mut s) = users_app(&tmp);
        let Ctl::Switch(sw) = s.shown()[shown_idx(&s, "users.bob.admin")].ctl else {
            panic!("a switch")
        };
        s.event(&mut ui, Event::Toggled(sw.id(), true));
        assert_eq!(
            acted(|o| matches!(o, Op::UserAdmin { user, on: true } if user == "bob")).len(),
            1
        );
        click(&mut ui, &mut s, "users.alice.password");
        assert_eq!(acted(|o| matches!(o, Op::UserPassword)).len(), 1);
        // Updates from the backends fill the page.
        s.handle(&mut ui, Msg::Live(Update::Accounts(false)));
        assert!(
            s.shown()
                .iter()
                .all(|x| matches!(x.ctl, Ctl::Static | Ctl::Value(_))),
            "no service: commands only"
        );
        s.handle(
            &mut ui,
            Msg::Live(Update::Users(Err("getent: failed".into()))),
        );
        assert!(matches!(s.data.users, Feed::Down(_)));
    }

    fn login_app(tmp: &Tmp) -> (Ui, Settings) {
        use crate::backends::login::{Greeter, LoginState, Session};
        let (mut ui, mut s) = live_app(tmp, "login");
        s.data.login = Feed::Up(LoginState {
            greeter: Greeter::parse("tuigreet --time --cmd sway").unwrap(),
            sessions: vec![
                Session {
                    name: "Sway".into(),
                    command: "sway".into(),
                    x11: false,
                },
                Session {
                    name: "River".into(),
                    command: "river".into(),
                    x11: false,
                },
            ],
            autologin: false,
        });
        s.rebuild(&mut ui);
        (ui, s)
    }

    #[test]
    fn login_controls_run_one_change_at_a_time_and_reload_when_done() {
        use crate::backends::login::Flag;
        let tmp = Tmp::new();
        let (mut ui, mut s) = login_app(&tmp);
        let Ctl::Combo(c) = s.shown()[shown_idx(&s, "login.session")].ctl else {
            panic!("a combo box")
        };
        s.event(&mut ui, Event::SelectionChanged(c.id(), 1));
        assert_eq!(
            acted(|o| matches!(o, Op::LoginSession { command } if command == "river")).len(),
            1
        );
        // Without a loop the change ran inline and is done.
        assert!(!s.login_busy);
        // A second change while one is in flight is refused.
        s.login_busy = true;
        s.rebuild(&mut ui);
        let Ctl::Switch(sw) = s.shown()[shown_idx(&s, "login.remember")].ctl else {
            panic!("a switch")
        };
        s.event(&mut ui, Event::Toggled(sw.id(), true));
        assert!(
            acted(|o| matches!(
                o,
                Op::LoginFlag {
                    flag: Flag::Remember,
                    ..
                }
            ))
            .is_empty()
        );
        let op = Op::LoginSession {
            command: "river".into(),
        };
        s.handle(&mut ui, Msg::Live(Update::Done { op, result: Ok(()) }));
        assert!(!s.login_busy);
        let Ctl::Switch(sw) = s.shown()[shown_idx(&s, "login.remember")].ctl else {
            panic!("a switch")
        };
        s.event(&mut ui, Event::Toggled(sw.id(), true));
        assert_eq!(
            acted(|o| matches!(
                o,
                Op::LoginFlag {
                    flag: Flag::Remember,
                    on: true
                }
            ))
            .len(),
            1
        );
    }
}
