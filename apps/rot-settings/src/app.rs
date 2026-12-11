use crate::cmd::Command;
use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use rot_sys::secret::Secret;
use rot_ui::StatusReport;
use rot_ui::prefs::controls::{ListCtl, ListEdit, Mark, NumberCtl, SubsetCtl, applies_note};
use rot_ui::{
    Align, App, Button, ButtonStyle, Checkbox, ComboBox, Container, DialogId, DialogResult,
    DialogWidth, Event, FormFill, Icon, Id, JobFailed, KeyCapture, Label, Layout, List, ListRow,
    LookOverride, MESSAGE_CONFIRM, MenuBar, MenuItem, MenuSpec, Message, MessageDialog, RadioGroup,
    SearchField, Separator, SidebarStack, Space, StatusBar, Switch, TextInput, Tone, Ui, Waker,
    WidgetId, Wire, detail_grid, detail_row, form_row,
};

use crate::arrange::Arrange;
use crate::backends::bluez::{AgentEvent, Answer, AskKind};
use crate::backends::bus::{self, Svc};
use crate::backends::outputs::Cmd as OutCmd;
use crate::backends::{alerts, audio, fingerprint, outputs, users};
use crate::bindings;
use crate::config::Config;
use crate::debounce::{self, Debounce};
use crate::dialogs;
use crate::host::Host;
use crate::live::{Feed, Op, Update};
use crate::model::{self, Action, Control, Finder, Found, Item, Kind, Page, State, Toggle};
use crate::netforms;
use crate::pages::about::About;
use crate::pages::displays::{self, Applied, DisplayState, KEEP_SECONDS, Reverter};
use crate::pages::{
    self, Data, about, bluetooth, datetime, defaults, network, notifications, power as power_page,
    printers, privacy, region, sound, updates, users as users_page, wallpaper,
};
use crate::programs::{self, ProgramsCtl};
use crate::sys;
use rot_core::config::{LayerTexts, Loaded};
use rot_core::firewall;
use rot_core::login;
use rot_core::pacman::Recorded;
use rot_core::schema::{Applies, PathKind, Source, Ty};
use rot_core::service::UnitState;
use rot_desktop::datetime as clock;
use rot_desktop::defaults as roles;
use rot_desktop::store::{self, Env, Layers, Target};
use rot_ui::fields::Field;
use rot_ui::standard::{Component, problem_line};

const ABOUT: rot_ui::About = rot_ui::about!("Settings", "org.rot.Settings");

const FLASH: Duration = Duration::from_millis(1600);
const LIST_INLINE_MAX: usize = 8;
const RESULTS_MAX: usize = 60;
const RESET_LISTED: usize = 8;
const CRUMB: &str = " \u{203a} ";
type Notice = (&'static str, String, Option<String>, Applies);

const PREVIEW_SCALE: f64 = 2.0;
const OPEN_PAGE: &str = "Open this page to change it.";

enum Ctl {
    Combo(Id<ComboBox>),
    Radio(Id<RadioGroup>),
    Number(NumberCtl),
    Subset(SubsetCtl),
    List(ListCtl),
    Programs(ProgramsCtl),
    Arrange(Id<Arrange>),
    Switch(Id<Switch>),
    Text(Id<TextInput>),
    Chord(Id<KeyCapture>),
    Field(Field),
    Button(Id<Button>),

    Do(Id<Button>, Option<Id<Button>>),
    Rows {
        filter: Option<Id<TextInput>>,
        list: Option<Id<List>>,
    },

    Value(Id<Label>),

    Static,
}

impl Ctl {
    fn is(&self, w: WidgetId) -> bool {
        match self {
            Ctl::Combo(i) => i.id() == w,
            Ctl::Radio(i) => i.id() == w,
            Ctl::Number(n) => n.owns(w),
            Ctl::Subset(c) => c.owns(w),
            Ctl::List(c) => c.owns(w),
            Ctl::Programs(c) => c.owns(w),
            Ctl::Arrange(i) => i.id() == w,
            Ctl::Switch(i) => i.id() == w,
            Ctl::Text(i) => i.id() == w,
            Ctl::Chord(i) => i.id() == w,
            Ctl::Field(f) => f.owns(w),
            Ctl::Button(i) => i.id() == w,
            Ctl::Do(a, b) => a.id() == w || b.is_some_and(|b| b.id() == w),
            Ctl::Rows { filter, .. } => filter.is_some_and(|f| f.id() == w),
            Ctl::Value(_) | Ctl::Static => false,
        }
    }

    fn focusable(&self) -> Vec<WidgetId> {
        match self {
            Ctl::Combo(i) => vec![i.id()],
            Ctl::Radio(i) => vec![i.id()],
            Ctl::Number(n) => n.focusable(),
            Ctl::Subset(c) => c.focusable(),
            Ctl::List(c) => c.focusable(),
            Ctl::Programs(c) => c.focusable(),
            Ctl::Arrange(i) => vec![i.id()],
            Ctl::Switch(i) => vec![i.id()],
            Ctl::Text(i) => vec![i.id()],
            Ctl::Chord(i) => vec![i.id()],
            Ctl::Field(f) => vec![f.main()],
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

struct Shown {
    item: Item,
    page: usize,
    row: WidgetId,
    ctl: Ctl,
    mark: Option<Mark>,
    open: Option<Id<Button>>,
    crumb: Option<Id<Button>>,
}

impl Shown {
    fn plain(item: Item, page: usize, row: WidgetId, ctl: Ctl) -> Shown {
        Shown {
            item,
            page,
            row,
            ctl,
            mark: None,
            open: None,
            crumb: None,
        }
    }

    fn reset_id(&self) -> Option<WidgetId> {
        self.mark.as_ref().and_then(Mark::reset_id)
    }

    fn focusable(&self) -> Vec<WidgetId> {
        let mut w = self.ctl.focusable();
        w.extend(self.reset_id());
        w.extend(self.open.map(|r| r.id()));
        w.extend(self.crumb.map(|r| r.id()));
        w
    }
}

struct Header {
    reset: Id<Button>,
    advanced: Option<Id<Checkbox>>,
    strip: Id<Container>,
    banner: Id<Label>,
    restart: Id<Button>,
    logout: Id<Button>,
}

struct Banner {
    page: &'static str,
    text: String,
    unit: Option<String>,
    applies: Applies,
}

struct View {
    content: Id<Container>,
    shown: Vec<Shown>,
    shape: Vec<String>,
    header: Option<Header>,
}

struct Section {
    title: Option<String>,
    crumb: Option<(usize, String)>,
    items: Vec<(Item, usize, Vec<std::ops::Range<usize>>)>,
}

type Act = fn(&Op) -> Result<(), String>;

fn act(op: &Op) -> Result<(), String> {
    match op {
        Op::AudioDefault { .. } | Op::AudioVolume { .. } | Op::AudioMute { .. } => audio::act(op),
        Op::MimeDefault { role, id } => crate::env()
            .map_err(|e| format!("{e:#}"))
            .and_then(|env| roles::set(&env, *role, id)),
        Op::UserPassword => users::change_password(),
        Op::LoginSession { command } => login::set(&login::Change::Session(command.clone())),
        Op::LoginFlag { flag, on } => login::set(&login::Change::Flag(*flag, *on)),
        Op::LoginKind { kind } => login::set(&login::Change::Kind(*kind)),
        Op::VpnImport { path } => rot_desktop::nm::vpn_import(path),
        Op::RegionLanguage { value } => rot_desktop::region::set_language(value),
        Op::RegionLayout { value } => rot_desktop::region::set_layout(value),
        Op::RegionFormat { key, value } => rot_desktop::region::set_format(key, value),
        Op::PrinterAdd { label, uri } => rot_desktop::printers::add(label, uri),
        Op::PrinterDefault { name } => rot_desktop::printers::set_default(name),
        Op::PrinterTest { name } => rot_desktop::printers::test_page(name),
        Op::PrinterRemove { name } => rot_desktop::printers::remove(name),
        Op::JobCancel { id } => rot_desktop::printers::cancel(id),
        Op::ClearRecent => rot_desktop::privacy::clear_recent().map_err(|e| format!("{e:#}")),
        Op::CleanNow => rot_core::appearance::load_config()
            .and_then(|c| rot_desktop::privacy::clean(&c.privacy))
            .map(|_| ())
            .map_err(|e| format!("{e:#}")),
        Op::ChargeLimit { percent } => rot_core::charge::request(*percent),
        Op::FingerprintEnroll | Op::FingerprintRemove | Op::FingerprintLock { .. } => {
            fingerprint::act(op)
        }
        Op::NotifyDnd { on } => alerts::set_dnd(*on),
        Op::Airplane { .. }
        | Op::WifiScan
        | Op::WifiConnect { .. }
        | Op::WifiEnterprise { .. }
        | Op::WiredEnterprise { .. }
        | Op::AskWiredEap { .. }
        | Op::AskHiddenWifi { .. }
        | Op::AskConnection { .. }
        | Op::ConnectionApply { .. }
        | Op::AskHotspot { .. }
        | Op::Hotspot { .. }
        | Op::WifiDisconnect { .. }
        | Op::WifiForget { .. }
        | Op::Profile(_)
        | Op::BtPower { .. }
        | Op::BtDiscoverable { .. }
        | Op::BtScan { .. }
        | Op::BtPair { .. }
        | Op::BtConnect { .. }
        | Op::BtDisconnect { .. }
        | Op::BtTrust { .. }
        | Op::BtRemove { .. }
        | Op::AskFullName { .. }
        | Op::AskAddUser
        | Op::AskRemoveUser { .. }
        | Op::UserFullName { .. }
        | Op::UserAdd { .. }
        | Op::UserRemove { .. }
        | Op::UserAdmin { .. }
        | Op::OutEnabled { .. }
        | Op::OutMode { .. }
        | Op::OutScalePreset { .. }
        | Op::OutScale { .. }
        | Op::OutX { .. }
        | Op::OutY { .. }
        | Op::OutPlace { .. }
        | Op::OutTransform { .. }
        | Op::OutApply
        | Op::OutReset
        | Op::OutSave
        | Op::VpnConnect { .. }
        | Op::VpnDisconnect { .. }
        | Op::VpnRemove { .. }
        | Op::AskVpnImport
        | Op::AskVpnAdd
        | Op::VpnAdd { .. }
        | Op::PrinterScan
        | Op::NotifyMute { .. } => Err("The D-Bus worker is not running.".into()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FormKind {
    FullName { user: String },
    AddUser,
    RemoveUser { user: String, uid: u32 },
    Timezone,
    VpnImport,
    HiddenWifi { device: String },
}

enum Ask {
    Wifi(Op),
    Eap(Box<netforms::Flow>),
    Vpn(Box<netforms::VpnFlow>),
    Conn(Box<netforms::ConnFlow>),
    Hotspot(String),
    Confirm(Box<Op>),
    ResetPage(Vec<(Target, String)>),

    Bluetooth { id: u64, kind: AskKind },
    Form(FormKind),

    Keep(u64),
}

#[derive(Default)]
struct Started {
    audio: Option<rot_desktop::audio::Reader>,

    bus: Option<bus::Handle>,
    mime: bool,
    users: bool,
    login: bool,
    region: bool,
    printers: bool,
    alerts: bool,

    outputs: Option<Box<dyn Fn(OutCmd) -> bool>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Updates,
    News,
    About,
    Timer,
    Time,
    Firewall,
}

enum Msg {
    Debounce {
        key: String,
        seq: u64,
    },
    Written {
        target: Target,
        label: String,
        result: Result<store::Saved, String>,
        layers: Option<store::Loaded>,
        notice: Option<Notice>,

        refresh_on_err: bool,
        refresh_on_same: bool,

        same_note: Option<&'static str>,
    },
    Updates {
        pending: Result<Recorded, String>,
        timer: Result<UnitState, String>,
    },
    News(Result<Vec<rot_core::news::Item>, String>),
    About(Result<About, String>),
    Timer {
        on: bool,
        set: Result<(), String>,
        state: Result<UnitState, String>,
    },
    Time {
        what: &'static str,
        set: Result<(), String>,
        state: Result<clock::TimeState, String>,
    },
    Firewall {
        set: Result<(), String>,
        state: firewall::State,
    },
    Restarted {
        unit: String,
        result: Result<(), String>,
    },
    LoggedOut(Result<(), String>),

    Live(Update),

    KeepTimeout {
        token: u64,
    },

    Unflash {
        token: u64,
    },
}

fn job_of(kind: &Kind) -> Option<Job> {
    match kind {
        Kind::Action { action, .. } => match action {
            Action::EditBindings => None,
            Action::AppShortcuts => None,
            Action::ReloadUpdates => Some(Job::Updates),
            Action::ShowNews => Some(Job::News),
            Action::CopyAbout => None,
            Action::SetTimezone => Some(Job::Time),
            Action::OpenPage(_) => None,
        },
        Kind::Switch {
            toggle: Toggle::UpdateTimer,
            ..
        } => Some(Job::Timer),
        Kind::Switch {
            toggle: Toggle::Ntp,
            ..
        } => Some(Job::Time),
        Kind::Switch {
            toggle: Toggle::Firewall,
            ..
        } => Some(Job::Firewall),
        _ => None,
    }
}

pub struct Start {
    pub page: Option<String>,
    pub join: Option<String>,
}

pub struct Settings {
    env: Env,
    host: Host,
    join: Option<String>,
    data: Data,
    pages: Vec<Page>,
    current: usize,
    layers: HashMap<Target, Layers>,
    none: Layers,
    stack: Id<SidebarStack>,
    search: Id<SearchField>,
    status: Id<StatusBar>,

    views: Vec<View>,
    query: String,
    finder: Option<Finder>,
    advanced_on: Vec<bool>,
    banners: Vec<Banner>,
    preview_px: u32,
    flash: Option<(WidgetId, u64)>,
    flash_seq: u64,

    status_owner: Option<(&'static str, String)>,

    waker: Option<Waker>,
    debounce: Debounce<State>,
    jobs: Vec<Job>,

    quitting: bool,
    act: Act,
    started: Started,
    reverter: Reverter,

    keep: Option<(DialogId, u64)>,

    bt_open: Vec<(u64, DialogId)>,

    login_busy: bool,
    config: Config,
    menu: Id<MenuBar>,
    component: Component,
    preferences: Option<Option<String>>,
}

impl Settings {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        env: Env,
        host: Host,
        open: Start,
        preferences: Option<Option<String>>,
    ) -> Settings {
        let Start { page: open, join } = open;
        let open = open.or_else(|| join.as_ref().map(|_| network::ID.to_string()));
        let config_problem = problem_line(&loaded.problems);
        let config = loaded.value;
        let data = Data::default();
        let pages = pages::build_all(&data);
        let wanted = open.or(Some(config.settings.page.clone()).filter(|p| !p.is_empty()));
        let (current, page_problem) = match wanted {
            None => (0, None),
            Some(p) => match pages.iter().position(|x| x.id == p) {
                Some(i) => (i, None),
                None => (
                    0,
                    Some(format!(
                        "no page named {p:?} (pages: {})",
                        pages.iter().map(|x| x.id).collect::<Vec<_>>().join(", ")
                    )),
                ),
            },
        };

        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(
            root,
            rot_ui::standard_menu_bar(MenuSpec {
                view: vec![
                    MenuItem::new("&Search settings", Command::Find),
                    MenuItem::separator(),
                    MenuItem::new("&Previous category", Command::PrevCategory),
                    MenuItem::new("&Next category", Command::NextCategory),
                ],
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
        let side = pages::sidebar(&pages);
        let stack = ui.add(
            root,
            SidebarStack::new(side.titles.iter().copied().chain(["Search results"]))
                .fixed_width()
                .sections(side.heads.iter().copied())
                .icons(side.icons.iter().copied()),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let pages_len = pages.len();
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
                header: None,
            })
            .collect();
        ui.update(stack, |s| s.set_filter(Some(side.visible.clone())));
        let preview_px =
            rot_base::round_step(f64::from(ui.theme().metrics.icon_xl3) * PREVIEW_SCALE, 1.0)
                as u32;
        let status = ui.add(root, StatusBar::new(), Layout::default());

        let mut s = Settings {
            menu,
            component,
            preferences,
            env,
            host,
            join,
            data,
            pages,
            current,
            layers: HashMap::new(),
            none: Layers::default(),
            stack,
            search,
            status,
            views,
            query: String::new(),
            finder: None,
            advanced_on: vec![false; pages_len + 1],
            banners: Vec::new(),
            preview_px,
            flash: None,
            flash_seq: 0,
            status_owner: None,
            waker: None,
            debounce: Debounce::default(),
            jobs: Vec::new(),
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
        s.refresh_view(ui, current);
        ui.update(stack, |w| w.set_value(current));
        s.bind_keys(ui);

        if let Some(p) = config_problem.or(page_problem).or(layers_problem) {
            s.problem(ui, &p);
        }
        ui.set_focus(Some(stack.id()));
        s
    }

    fn bind_keys(&mut self, ui: &mut Ui) {
        let mut problems = self
            .component
            .unhandled(&rot_ui::standard::Commands::of::<Command>());
        problems.extend(self.component.bind(ui, &self.config.keys));
        if let Some(msg) = problem_line(&problems) {
            self.problem(ui, &msg);
        }
    }

    fn preferences(&mut self, ui: &mut Ui, focus: Option<&str>) {
        if let Some(e) = self.component.open_preferences(ui, focus) {
            self.problem(ui, &e);
        }
    }

    fn rebuild_pages(&mut self) {
        self.pages = pages::build_all(&self.data);
        self.finder = None;
    }

    fn reload_layers(&mut self) -> Option<String> {
        self.take_layers(store::load_all(&self.env))
    }

    fn take_layers(&mut self, loaded: store::Loaded) -> Option<String> {
        let mut problem = None;
        for (t, r) in loaded {
            match r {
                Ok(l) => {
                    self.layers.insert(t, l);
                }
                Err(e) => problem = problem.or(Some(e)),
            }
        }
        problem
    }

    fn layers(&self, t: Target) -> &Layers {
        self.layers.get(&t).unwrap_or(&self.none)
    }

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

    fn problem_as(&mut self, ui: &mut Ui, owner: &'static str, msg: &str) {
        self.status_owner = Some((owner, msg.to_string()));
        self.problem(ui, msg);
    }

    fn clear_as(&mut self, ui: &mut Ui, owner: &'static str) {
        if let Some((_, msg)) = self.status_owner.take_if(|(o, _)| *o == owner) {
            self.withdraw(ui, &msg);
        }
    }

    fn open_page(&mut self, ui: &mut Ui, i: usize) {
        self.flush_pending(ui);

        let inside = ui
            .focused()
            .is_some_and(|f| self.shown().iter().any(|s| s.focusable().contains(&f)));
        self.current = i;
        self.query.clear();
        ui.update(self.search, |s| s.set_value(""));
        self.rebuild_pages();
        self.refresh_view(ui, i);
        ui.update(self.stack, |s| s.set_value(i));
        self.clear_status(ui);
        if inside || ui.focused().is_none() {
            ui.set_focus(Some(self.stack.id()));
        }
        self.ensure_data(ui);
    }

    fn ensure_data(&mut self, ui: &mut Ui) {
        let Some(id) = self.pages.get(self.current).map(|p| p.id) else {
            return;
        };
        match id {
            updates::ID if self.data.updates.is_none() => self.start_updates(ui),
            about::ID if self.data.about.is_none() => self.start_about(ui),
            datetime::ID if self.data.time.is_none() => self.start_time(ui),
            privacy::ID if self.data.firewall.is_none() => self.start_firewall(ui),
            wallpaper::ID => self.sync_preview(),
            id => self.start_backend(id),
        }
    }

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
                if !self.started.login {
                    self.started.login = true;
                    self.reload_login();
                }
            }
            region::ID if !self.started.region => {
                self.started.region = true;
                self.work(
                    "region-read",
                    || Update::Region(rot_desktop::region::read()),
                );
            }
            printers::ID if !self.started.printers => {
                self.started.printers = true;
                self.reload_printers();
            }
            notifications::ID if !self.started.alerts => {
                self.started.alerts = true;
                self.reload_alerts();
            }
            defaults::ID if !self.started.mime => {
                self.started.mime = true;
                self.reload_mime();
            }
            _ => {}
        }
    }

    fn work<T: Send + 'static>(&self, name: &str, f: impl FnOnce() -> T + Send + 'static) {
        if let Some(w) = &self.waker
            && let Err(e) = w.spawn_job(name, f)
        {
            eprintln!("rot-settings: cannot start a worker thread: {e}");
        }
    }

    fn reload_users(&self) {
        self.work("users-read", || {
            Update::Users(rot_desktop::users::read_state())
        });
    }

    fn reload_printers(&self) {
        self.work("printers-read", || {
            Update::Printers(rot_desktop::printers::overview())
        });
    }

    fn reload_alerts(&self) {
        let env = self.env.clone();
        self.work("alerts-read", move || {
            Update::Alerts(alerts::read_state(&env))
        });
    }

    fn reload_mime(&self) {
        let env = self.env.clone();
        self.work("mime-read", move || Update::Mime(roles::read_state(&env)));
    }

    fn reload_login(&self) {
        let (path, dirs) = (
            self.host.greetd_config.clone(),
            self.host.session_dirs.clone(),
        );
        self.work("login-read", move || {
            Update::Login(login::read_state(&path, &dirs))
        });
    }

    fn start_feed(&mut self, w: Waker, svc: Svc) {
        if self.started.bus.is_none() {
            self.started.bus = bus::Handle::spawn(w);
        }
        if let Some(h) = &self.started.bus {
            h.start(svc);
        }
    }

    fn busy(&self, job: Job) -> bool {
        self.jobs.contains(&job)
    }

    fn idle(&self) -> bool {
        self.jobs.is_empty() && !self.reverter.busy()
    }

    fn spawn(&mut self, ui: &mut Ui, work: impl FnOnce() -> Msg + Send + 'static) {
        match &self.waker {
            Some(_) => self.work("settings-job", work),
            None => self.handle(ui, work()),
        }
    }

    fn start(&mut self, ui: &mut Ui, job: Job, work: impl FnOnce() -> Msg + Send + 'static) {
        if self.busy(job) {
            return;
        }
        self.jobs.push(job);
        self.rebuild(ui);
        self.spawn(ui, work);
    }

    fn start_updates(&mut self, ui: &mut Ui) {
        let path = self.host.updates_json.clone();
        self.start(ui, Job::Updates, move || Msg::Updates {
            pending: updates::load_pending(&path),
            timer: sys::timer_state(),
        });
    }

    fn start_time(&mut self, ui: &mut Ui) {
        self.start(ui, Job::Time, || Msg::Time {
            what: "",
            set: Ok(()),
            state: clock::state(),
        });
    }

    fn start_firewall(&mut self, ui: &mut Ui) {
        self.start(ui, Job::Firewall, || Msg::Firewall {
            set: Ok(()),
            state: firewall::state(),
        });
    }

    fn sync_preview(&mut self) {
        let path = self
            .layers(Target::WM)
            .effective(wallpaper::IMAGE_KEY)
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        if path == self.data.wallpaper.path {
            return;
        }
        self.data.wallpaper = wallpaper::Preview {
            path: path.clone(),
            image: Feed::Loading,
        };
        let px = self.preview_px;
        self.work("wallpaper-preview", move || Update::Preview {
            image: rot_ui::Image::load(std::path::Path::new(&path), px)
                .map_err(|e| format!("{e:#}")),
            path,
        });
    }

    fn start_about(&mut self, ui: &mut Ui) {
        self.start(ui, Job::About, || Msg::About(about::load()));
    }

    fn handle(&mut self, ui: &mut Ui, msg: Msg) {
        match msg {
            Msg::Debounce { key, seq } => {
                if let Some(state) = self.debounce.due(&key, seq) {
                    self.commit_key(ui, &key, state, true);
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
                notice,
            } => match result {
                Err(e) => {
                    if refresh_on_err {
                        self.refresh_values(ui);
                    }
                    self.problem(ui, format!("{label}: {e}"));
                }
                Ok(saved) if !saved.changed => {
                    if refresh_on_same {
                        self.refresh_values(ui);
                    }
                    if let Some(note) = same_note {
                        self.say(ui, note);
                    }
                }
                Ok(saved) => {
                    if let Some((page, text, unit, applies)) = notice
                        && !self
                            .banners
                            .iter()
                            .any(|b| b.page == page && b.text == text)
                    {
                        self.banners.push(Banner {
                            page,
                            text,
                            unit,
                            applies,
                        });
                    }
                    self.written(ui, target, &label, layers, saved.applied);
                    self.sync_banners(ui);
                }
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
                    Some(e) => self.problem_as(ui, "news", &e),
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
                    ),
                    Err(e) => self.problem(ui, &e),
                }
            }
            Msg::Time { what, set, state } => {
                self.jobs.retain(|j| *j != Job::Time);
                self.data.time = Some(state);
                self.rebuild(ui);
                match set {
                    Ok(()) if what.is_empty() => {}
                    Ok(()) => self.say(ui, format!("{what} changed.")),
                    Err(e) => self.problem(ui, &e),
                }
            }
            Msg::Firewall { set, state } => {
                self.jobs.retain(|j| *j != Job::Firewall);
                self.data.firewall = Some(state);
                self.rebuild(ui);
                if let Err(e) = set {
                    self.problem(ui, &e);
                }
            }
            Msg::Restarted { unit, result } => match result {
                Ok(()) => {
                    self.banners
                        .retain(|b| b.unit.as_deref() != Some(unit.as_str()));
                    self.sync_banners(ui);
                    self.say(ui, format!("{unit} restarted."));
                }
                Err(e) => self.problem(ui, &e),
            },
            Msg::LoggedOut(result) => {
                if let Err(e) = result {
                    self.problem(ui, &e);
                }
            }
            Msg::Live(u) => self.live(ui, u),
            Msg::KeepTimeout { token } => self.revert_displays(ui, token),
            Msg::Unflash { token } => self.unflash(ui, token),
        }
        if self.quitting && self.idle() {
            ui.quit();
        }
    }

    fn flush_pending(&mut self, ui: &mut Ui) {
        for (key, state) in self.debounce.take_all() {
            self.commit_key(ui, &key, state, true);
        }
    }

    fn request_quit(&mut self, ui: &mut Ui) {
        self.flush_pending(ui);
        if let Some((_, token)) = self.keep {
            self.revert_displays(ui, token);
        }
        if self.quitting || self.idle() {
            ui.quit();
        } else {
            self.quitting = true;
            self.say(ui, "Finishing before quit. Press Ctrl+Q again to quit now.");
        }
    }

    fn rebuild(&mut self, ui: &mut Ui) {
        self.rebuild_pages();
        let v = self.active();
        self.refresh_view(ui, v);
    }

    fn finder(&mut self) -> &Finder {
        let pages = &self.pages;
        self.finder
            .get_or_insert_with(|| Finder::new(pages, pages::catalog))
    }

    fn has_advanced(&self, v: usize) -> bool {
        self.pages.get(v).is_some_and(|p| {
            p.groups
                .iter()
                .flat_map(|g| g.items.iter())
                .any(|i| i.advanced)
        })
    }

    fn banner_text(&self, v: usize) -> String {
        let Some(page) = self.pages.get(v) else {
            return String::new();
        };
        self.banners
            .iter()
            .filter(|b| b.page == page.id)
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join(". ")
    }

    fn restart_unit(&self, v: usize) -> Option<String> {
        let page = self.pages.get(v)?.id;
        self.banners
            .iter()
            .filter(|b| b.page == page)
            .find_map(|b| b.unit.clone())
    }

    fn logout_wanted(&self, v: usize) -> bool {
        let Some(page) = self.pages.get(v) else {
            return false;
        };
        self.banners
            .iter()
            .any(|b| b.page == page.id && b.applies == Applies::Login)
    }

    fn sync_banners(&self, ui: &mut Ui) {
        for (v, view) in self.views.iter().enumerate() {
            let Some(h) = &view.header else { continue };
            let text = self.banner_text(v);
            ui.set_hidden(h.strip, text.is_empty());
            ui.set_hidden(h.restart, self.restart_unit(v).is_none());
            ui.set_hidden(h.logout, !self.logout_wanted(v));
            ui.update(h.banner, |l| l.set_text(text));
        }
    }

    fn sections(&mut self, v: usize) -> Vec<Section> {
        if let Some(page) = self.pages.get(v) {
            let advanced = self.advanced_on.get(v).copied().unwrap_or(false);
            return page
                .groups
                .iter()
                .map(|g| Section {
                    title: Some(g.title.clone()),
                    crumb: None,
                    items: g
                        .items
                        .iter()
                        .filter(|i| advanced || !i.advanced)
                        .map(|i| (i.clone(), v, Vec::new()))
                        .collect(),
                })
                .filter(|s| !s.items.is_empty())
                .collect();
        }
        let query = self.query.clone();
        let found: Vec<Found> = self.finder().find(&query);
        found
            .into_iter()
            .take(RESULTS_MAX)
            .filter_map(|f| {
                let page = self.pages.get(f.spot.page)?;
                let (item, group) = match f.spot.item {
                    Some(ii) => {
                        let g = page.groups.get(f.spot.group)?;
                        (g.items.get(ii)?.clone(), g.title.clone())
                    }
                    None => {
                        let e = pages::catalog(page.id).get(f.spot.entry)?;
                        let item = Item::new(
                            format!("{}.catalog.{}", page.id, e.label),
                            e.label,
                            Kind::Action {
                                action: Action::OpenPage(page.id),
                                button: "Open page".into(),
                            },
                        )
                        .describe(OPEN_PAGE);
                        (item, e.group.to_string())
                    }
                };
                let crumb = if group == page.title {
                    group
                } else {
                    format!("{}{CRUMB}{group}", page.title)
                };
                Some(Section {
                    title: None,
                    crumb: Some((f.spot.page, crumb)),
                    items: vec![(item, f.spot.page, f.title)],
                })
            })
            .collect()
    }

    fn shape_of(item: &Item, page: usize, marks: &[std::ops::Range<usize>]) -> String {
        let kind = match &item.kind {
            Kind::Setting(s) => format!("setting {:?} {:?}", s.target, s.control),
            Kind::Edit { target, key } => format!("edit {target:?} {key}"),
            Kind::Action { button, .. } => format!("action {button}"),
            Kind::Switch { .. } => "switch".into(),
            Kind::Value(_) => "value".into(),
            Kind::Preview(img) => format!("preview {}", img.id()),
            Kind::Arrange(tiles) => format!("arrange {}", tiles.len()),
            Kind::Pick { options, radio, .. } => format!("pick {radio} {options:?}"),
            Kind::Level { spec, .. } => format!("level {spec:?}"),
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
        format!(
            "{}|{page}|{}|{}|{:?}|{marks:?}|{kind}",
            item.id, item.label, item.description, item.applies
        )
    }

    fn add_header(&self, ui: &mut Ui, parent: WidgetId, v: usize) -> Header {
        let text = self.banner_text(v);
        let strip = ui.add(
            parent,
            Container::new(),
            Layout::row().gap(Space::Md).align(Align::Center),
        );
        let banner = ui.add(
            strip,
            Label::new(text.clone()).wrap(true).tone(Tone::Warning),
            Layout::default().grow(1.0),
        );
        let restart = ui.add(
            strip,
            Button::new("Restart now").style(ButtonStyle::Compact),
            Layout::default(),
        );
        let logout = ui.add(
            strip,
            Button::new("Log out").style(ButtonStyle::Compact),
            Layout::default(),
        );
        ui.set_hidden(strip, text.is_empty());
        ui.set_hidden(restart, self.restart_unit(v).is_none());
        ui.set_hidden(logout, !self.logout_wanted(v));
        let bar = ui.add(
            parent,
            Container::new(),
            Layout::row().gap(Space::Md).align(Align::Center),
        );
        let reset = ui.add(
            bar,
            Button::new("Reset page\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        );
        ui.set_hidden(reset, !self.stored_on(v));
        let advanced = self.has_advanced(v).then(|| {
            let on = self.advanced_on.get(v).copied().unwrap_or(false);
            ui.add(
                bar,
                Checkbox::new("Show advanced settings", on),
                Layout::default(),
            )
        });
        Header {
            reset,
            advanced,
            strip,
            banner,
            restart,
            logout,
        }
    }

    fn refresh_view(&mut self, ui: &mut Ui, v: usize) {
        let sections = self.sections(v);
        let page_view = v < self.pages.len();
        let mut shape = Vec::new();
        if page_view {
            shape.push(format!(
                "header {} {}",
                self.has_advanced(v),
                self.advanced_on.get(v).copied().unwrap_or(false)
            ));
        }
        for s in &sections {
            shape.push(format!(
                "# {:?} {:?}",
                s.title,
                s.crumb.as_ref().map(|c| &c.1)
            ));
            shape.extend(s.items.iter().map(|(i, p, m)| Self::shape_of(i, *p, m)));
        }
        let searching = !page_view && !self.query.trim().is_empty();
        if sections.is_empty() && searching {
            shape.push(format!("none {}", self.query.trim()));
        }
        let Some(view) = self.views.get_mut(v) else {
            return;
        };
        if view.shape == shape {
            let mut shown = std::mem::take(&mut view.shown);
            let items = sections
                .into_iter()
                .flat_map(|s| s.items)
                .map(|(i, _, _)| i);
            for (sh, item) in shown.iter_mut().zip(items) {
                self.update_item(ui, sh, item);
            }
            if let Some(view) = self.views.get_mut(v) {
                view.shown = shown;
            }
            self.sync_banners(ui);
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
        let header = page_view.then(|| self.add_header(ui, parent, v));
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
        for section in sections {
            let grp = ui.add(parent, Container::new(), Layout::column().gap(Space::Sm));
            let mut crumb = None;
            if let Some((_, text)) = &section.crumb {
                crumb = Some(ui.add(
                    grp,
                    Button::new(text.clone()).style(ButtonStyle::Compact),
                    Layout::default().align_self(Align::Start),
                ));
            }
            if let Some(title) = section.title {
                let h = ui.add(grp, Label::new(title), Layout::default());
                ui.set_look(
                    h.id(),
                    LookOverride {
                        text: Some(rot_ui::TextRole::Strong),
                        ..LookOverride::default()
                    },
                );
                ui.add(grp, Separator::horizontal(), Layout::default());
            }
            let mut details = None;
            for (item, page, marks) in section.items {
                let target = if matches!(item.kind, Kind::Value(_) | Kind::Preview(_)) {
                    *details.get_or_insert_with(|| detail_grid(ui, grp))
                } else {
                    details = None;
                    grp
                };
                let mut sh = self.add_item(ui, target.id(), item, page, &marks);
                sh.crumb = crumb.take();
                shown.push(sh);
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
            view.header = header;
        }
        if let Some(w) = target {
            ui.set_focus(Some(w));
        }
    }

    fn names_of(&self, target: Target, from: &str) -> Vec<String> {
        let merged = self.layers(target).merged();
        rot_core::config::lookup(&merged, from)
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn add_item(
        &self,
        ui: &mut Ui,
        grp: WidgetId,
        item: Item,
        page: usize,
        marks: &[std::ops::Range<usize>],
    ) -> Shown {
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
                return Shown::plain(item, page, col.id(), Ctl::Static);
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
            return Shown::plain(
                item,
                page,
                col.id(),
                Ctl::Rows {
                    filter: filter_id,
                    list: Some(list),
                },
            );
        }

        if let Kind::Preview(img) = &item.kind {
            let form = detail_row(ui, grp);
            ui.add(
                form.label,
                Label::new(item.label.clone()),
                Layout::default(),
            );
            let size = ui.theme().metrics.icon_xl3;
            ui.add(
                form.value,
                Icon::image(img.clone(), size),
                Layout::default(),
            );
            return Shown::plain(item, page, form.label.id(), Ctl::Static);
        }
        if let Kind::Value(v) = &item.kind {
            let form = detail_row(ui, grp);
            ui.add(
                form.label,
                Label::new(item.label.clone()),
                Layout::default(),
            );
            let value = ui.add(
                form.value,
                Label::new(v.clone()).wrap(true),
                Layout::default(),
            );
            return Shown::plain(item, page, form.label.id(), Ctl::Value(value));
        }
        let form = form_row(ui, grp, FormFill::Label);
        let left = form.label;
        let mark = Mark::title(ui, left, &item.label, marks);
        if !item.description.is_empty() {
            ui.add(
                left,
                Label::new(item.description.clone())
                    .wrap(true)
                    .tone(Tone::Muted),
                Layout::default(),
            );
        }
        if let Some(note) = applies_note(item.applies) {
            ui.add(
                left,
                Label::new(note).wrap(true).tone(Tone::Muted),
                Layout::default(),
            );
        }
        let open = item.link.as_ref().map(|l| {
            ui.add(
                left,
                Button::new(format!("Open in {}", l.title)).style(ButtonStyle::Compact),
                Layout::default().align_self(Align::Start),
            )
        });
        let cell = ui.add(form.control, Container::new(), Layout::row().gap(Space::Sm));
        let grow = Layout::default().grow(1.0);
        let busy = job_of(&item.kind).is_some_and(|j| self.busy(j));
        let ctl = match &item.kind {
            Kind::Setting(s) => {
                let layers = self.layers(s.target);
                let st = s.control.state(layers.effective(&s.key).as_ref());
                match (&s.control, st) {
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
                    (Control::Number { spec, .. }, State::Number(n)) => {
                        Ctl::Number(NumberCtl::add(ui, cell, spec, n))
                    }
                    (Control::Switch, State::On(b)) => {
                        Ctl::Switch(ui.add(cell, Switch::new("", b), grow))
                    }
                    (Control::Text, State::Text(t)) => {
                        Ctl::Text(ui.add(cell, TextInput::new().with_value(t), grow))
                    }
                    (Control::Field(ty), State::Text(t)) => {
                        Field::add(ui, cell, ty, &t).map_or(Ctl::Static, Ctl::Field)
                    }
                    (Control::Chord, State::Text(t)) => {
                        Ctl::Chord(ui.add(cell, KeyCapture::new(t), grow))
                    }
                    (Control::Subset { from }, State::Strings(l)) => {
                        Ctl::Subset(SubsetCtl::add(ui, cell, &l, &self.names_of(s.target, from)))
                    }
                    (Control::List, State::Strings(l)) if l.len() <= LIST_INLINE_MAX => {
                        Ctl::List(ListCtl::add(ui, cell, &l))
                    }
                    (Control::List, _) => {
                        Ctl::Button(ui.add(cell, Button::new("Edit\u{2026}"), grow))
                    }
                    (Control::Programs, State::Strings(l)) => {
                        Ctl::Programs(ProgramsCtl::add(ui, cell, &l))
                    }
                    _ => Ctl::Static,
                }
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
            Kind::Level { spec, value, .. } => Ctl::Number(NumberCtl::add(ui, cell, spec, *value)),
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
            Kind::Edit { .. } => Ctl::Button(ui.add(cell, Button::new("Edit\u{2026}"), grow)),
            Kind::Arrange(tiles) => Ctl::Arrange(ui.add(cell, Arrange::new(tiles.clone()), grow)),
            Kind::Value(_) | Kind::Preview(_) | Kind::Rows { .. } => Ctl::Static,
        };
        let mark = mark.with_reset(ui, cell);
        let sh = Shown {
            item,
            page,
            row: form.row.id(),
            ctl,
            mark: Some(mark),
            open,
            crumb: None,
        };
        self.sync_mark(ui, &sh);
        sh
    }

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
            (Ctl::Number(n), Kind::Level { value, .. }) if !n.is_focused(ui) => {
                n.set(ui, *value);
            }
            (Ctl::Switch(s), Kind::Flip { on, .. }) => {
                ui.update(*s, |w| w.set_value(*on));
            }
            (Ctl::Arrange(a), Kind::Arrange(tiles)) => {
                ui.update(*a, |w| w.set_tiles(tiles.clone()));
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
        self.sync_item(ui, sh);
    }

    fn default_text(&self, target: Target, key: &str) -> String {
        let base = self.layers(target).base(key);
        match crate::schemas::find(target.component()).and_then(|s| s.key(key)) {
            Some(k) => base.map_or_else(|| k.default_text(), |v| k.value_text(&v)),
            None => base
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                .unwrap_or_default(),
        }
    }

    fn sync_mark(&self, ui: &mut Ui, sh: &Shown) {
        let Some(mark) = &sh.mark else { return };
        let (modified, default) = match &sh.item.kind {
            Kind::Setting(crate::model::Setting { target, key, .. })
            | Kind::Edit { target, key } => (
                self.layers(*target).differs(key),
                self.default_text(*target, key),
            ),
            _ => match &sh.item.fallback {
                Some(f) => (f.modified, f.label.clone()),
                None => (false, String::new()),
            },
        };
        mark.set(ui, modified, &default);
    }

    fn sync_item(&self, ui: &mut Ui, sh: &Shown) {
        if let Kind::Setting(s) = &sh.item.kind {
            let st = s
                .control
                .state(self.layers(s.target).effective(&s.key).as_ref());
            match (&sh.ctl, st) {
                (Ctl::Combo(id), State::Choice(i)) => {
                    ui.update(*id, |w| w.set_value(i));
                }
                (Ctl::Radio(id), State::Choice(i)) => {
                    ui.update(*id, |w| w.set_value(i.unwrap_or(0)));
                }
                (Ctl::Number(n), State::Number(v)) if !n.is_focused(ui) => n.set(ui, v),
                (Ctl::Switch(id), State::On(b)) => {
                    ui.update(*id, |w| w.set_value(b));
                }
                (Ctl::Text(id), State::Text(t)) => {
                    ui.update(*id, |w| w.set_value(t));
                }
                (Ctl::Chord(id), State::Text(t)) => {
                    ui.update(*id, |w| w.set_value(t));
                }
                (Ctl::Field(f), State::Text(t)) => f.set(ui, &t),
                (Ctl::Subset(c), State::Strings(l)) => c.set(ui, &l),
                (Ctl::List(c), State::Strings(l)) => c.set(ui, &l),
                (Ctl::Programs(c), State::Strings(l)) => c.set(ui, &l),
                _ => {}
            }
        }
        self.sync_mark(ui, sh);
    }

    fn refresh_values(&mut self, ui: &mut Ui) {
        for sh in self.shown() {
            self.sync_item(ui, sh);
        }
    }

    fn notice_for(&self, sh: &Shown, target: Target) -> Option<Notice> {
        let page = self.pages.get(sh.page)?.id;
        let schema = crate::schemas::find(target.component())?;
        let (text, unit) = match sh.item.applies {
            Applies::Live => return None,
            Applies::Login => ("Log out to apply".to_string(), None),
            Applies::Boot => ("Restart the computer to apply".to_string(), None),
            Applies::Restart => (
                format!("Restart {} to apply", schema.title()),
                sys::user_unit(schema),
            ),
        };
        Some((page, text, unit, sh.item.applies))
    }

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
        let notice = self.notice_for(sh, s.target);
        let text_ctl = matches!(sh.ctl, Ctl::Text(_));
        let value = match s.control.to_value(&state) {
            Ok(v) => v,
            Err(e) => {
                if !keep_input || !text_ctl {
                    self.refresh_values(ui);
                }
                self.problem(ui, format!("{label}: {e}"));
                return;
            }
        };
        let env = self.env.clone();
        self.spawn(ui, move || {
            let result = store::write(&env, s.target, &s.key, &value);
            Msg::Written {
                target: s.target,
                label,
                layers: matches!(&result, Ok(s) if s.changed).then(|| store::load_all(&env)),
                result,
                notice,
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
        let (target, key) = match &sh.item.kind {
            Kind::Setting(s) => (s.target, s.key.clone()),
            Kind::Edit { target, key } => (*target, key.clone()),
            _ => {
                if let Some(f) = sh.item.fallback.clone() {
                    self.run_op(ui, f.op);
                }
                return;
            }
        };
        let label = sh.item.label.clone();
        let notice = self.notice_for(sh, target);
        self.debounce.cancel(&sh.item.id.clone());
        self.reset_keys(ui, vec![(target, key)], label, notice);
    }

    fn reset_keys(
        &mut self,
        ui: &mut Ui,
        keys: Vec<(Target, String)>,
        label: String,
        notice: Option<Notice>,
    ) {
        let Some(first) = keys.first().map(|k| k.0) else {
            return;
        };
        for (t, k) in &keys {
            self.debounce.cancel(&format!("{}.{k}", t.component()));
        }
        let env = self.env.clone();
        self.spawn(ui, move || {
            let result = store::reset(&env, &keys);
            Msg::Written {
                target: first,
                label,
                layers: matches!(&result, Ok(s) if s.changed).then(|| store::load_all(&env)),
                result,
                notice,
                refresh_on_err: true,
                refresh_on_same: true,
                same_note: None,
            }
        });
    }

    fn stored_on(&self, v: usize) -> bool {
        self.pages.get(v).is_some_and(|p| {
            p.groups
                .iter()
                .flat_map(|g| g.items.iter())
                .any(|i| matches!(i.kind, Kind::Setting(_) | Kind::Edit { .. }))
        })
    }

    fn device_state_on(&self, v: usize) -> bool {
        self.pages.get(v).is_some_and(|p| {
            p.groups.iter().flat_map(|g| g.items.iter()).any(|i| {
                matches!(
                    i.kind,
                    Kind::Level { .. }
                        | Kind::Flip { .. }
                        | Kind::Switch { .. }
                        | Kind::Pick { .. }
                        | Kind::Arrange(_)
                        | Kind::Do { .. }
                )
            })
        })
    }

    fn modified_on(&self, v: usize) -> Vec<(Target, String, String)> {
        let Some(page) = self.pages.get(v) else {
            return Vec::new();
        };
        page.groups
            .iter()
            .flat_map(|g| g.items.iter())
            .filter_map(|i| match &i.kind {
                Kind::Setting(crate::model::Setting { target, key, .. })
                | Kind::Edit { target, key }
                    if self.layers(*target).differs(key) =>
                {
                    Some((*target, key.clone(), i.label.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn ask_reset_page(&mut self, ui: &mut Ui, v: usize) {
        let modified = self.modified_on(v);
        let Some(page) = self.pages.get(v) else {
            return;
        };
        if modified.is_empty() {
            self.say(ui, format!("Nothing on {} has been changed.", page.title));
            return;
        }
        let n = modified.len();
        let body = if self.device_state_on(v) {
            "Every changed preference on this page goes back to its default. Device levels such as volume, and anything applied to hardware, are not changed."
        } else {
            "Every changed preference on this page goes back to its default."
        };
        let mut dialog =
            MessageDialog::confirm(format!("Reset {}?", page.title), body, "Reset page")
                .destructive()
                .change(format!(
                    "{n} {} will be reset",
                    if n == 1 { "preference" } else { "preferences" }
                ));
        for (_, _, label) in modified.iter().take(RESET_LISTED) {
            dialog = dialog.change(label.clone());
        }
        if n > RESET_LISTED {
            dialog = dialog.change(format!("and {} more", n - RESET_LISTED));
        }
        let keys = modified.into_iter().map(|(t, k, _)| (t, k)).collect();
        ui.open_dialog_tagged(dialog.spec().width(DialogWidth::Wide), Ask::ResetPage(keys));
    }

    fn written(
        &mut self,
        ui: &mut Ui,
        target: Target,
        label: &str,
        layers: Option<store::Loaded>,
        result: Result<(), String>,
    ) {
        let problem = layers.and_then(|l| self.take_layers(l));
        self.sync_preview();
        self.refresh_values(ui);
        match problem {
            Some(p) => self.problem(ui, &p),
            None => self.applied(ui, target, label, result),
        }
    }

    fn applied(&mut self, ui: &mut Ui, target: Target, label: &str, result: Result<(), String>) {
        match result {
            Err(e) => self.problem(ui, format!("{label} saved, but applying it failed: {e}")),
            Ok(()) if target == Target::WM && self.host.wm_sock.is_none() => self.say(
                ui,
                format!("{label} saved. rot-wm is not running here; it reads the file at start."),
            ),
            Ok(()) => self.say(ui, format!("{label} saved.")),
        }
    }

    fn action(&mut self, ui: &mut Ui, a: Action) {
        match a {
            Action::OpenPage(id) => {
                if let Some(i) = self.pages.iter().position(|p| p.id == id) {
                    self.open_page(ui, i);
                }
            }
            Action::EditBindings => {
                ui.open_dialog(bindings::dialog(self.env.clone(), self.waker.clone()));
            }
            Action::AppShortcuts => {
                ui.open_dialog(crate::grants::dialog(self.waker.clone()));
            }
            Action::ReloadUpdates => {
                self.start_updates(ui);
                self.clear_status(ui);
            }
            Action::ShowNews => {
                self.start(ui, Job::News, || {
                    Msg::News(rot_core::news::unread().map_err(|e| format!("Arch news: {e:#}")))
                });
                self.clear_status(ui);
            }
            Action::SetTimezone => self.ask(ui, FormKind::Timezone),
            Action::CopyAbout => match &self.data.about {
                Some(Ok(a)) => {
                    ui.set_clipboard(a.text());
                    self.say(ui, "Copied to the clipboard.");
                }
                _ => self.problem(ui, "System information is not available."),
            },
        }
    }

    fn toggle(&mut self, ui: &mut Ui, t: Toggle, on: bool) {
        match t {
            Toggle::Ntp => self.start(ui, Job::Time, move || Msg::Time {
                what: "Automatic time",
                set: clock::set_ntp(on),
                state: clock::state(),
            }),
            Toggle::Firewall => self.start(ui, Job::Firewall, move || Msg::Firewall {
                set: rot_core::firewall::set_enabled(on),
                state: firewall::state(),
            }),
            Toggle::UpdateTimer => self.start(ui, Job::Timer, move || Msg::Timer {
                on,
                set: sys::set_timer(on),
                state: sys::timer_state(),
            }),
        }
    }

    fn live(&mut self, ui: &mut Ui, u: Update) {
        let page = match u {
            Update::Audio(r) => {
                self.data.audio = Feed::from_result(r);
                sound::ID
            }
            Update::Net(r) => {
                self.data.net = Feed::from_result(r);
                self.pending_join(ui);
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
                users_page::ID
            }
            Update::Preview { path, image } => {
                if path != self.data.wallpaper.path {
                    return;
                }
                self.data.wallpaper.image = Feed::from_result(image);
                wallpaper::ID
            }
            Update::Region(r) => {
                self.data.region = Feed::from_result(r);
                region::ID
            }
            Update::Printers(r) => {
                self.data.printers = Feed::from_result(r);
                printers::ID
            }
            Update::Found(r) => {
                match r {
                    Ok(found) => self.data.found = found,
                    Err(e) => self.problem(ui, &e),
                }
                printers::ID
            }
            Update::Alerts(r) => {
                self.data.alerts = Feed::from_result(r);
                notifications::ID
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
        self.rebuild_pages();
        if self.pages.get(self.current).is_some_and(|p| p.id == page)
            || !self.query.trim().is_empty()
        {
            let v = self.active();
            self.refresh_view(ui, v);
        }
    }

    fn bt_name(&self, path: &str) -> String {
        match &self.data.bt {
            Feed::Up(st) => st.devices.iter().find(|d| d.path == path).map_or_else(
                || path.rsplit('/').next().unwrap_or(path).to_string(),
                |d| d.name.clone(),
            ),
            _ => path.rsplit('/').next().unwrap_or(path).to_string(),
        }
    }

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
                self.problem(ui, "Pairing was cancelled.");
            }
            e @ (AgentEvent::ShowPin { .. } | AgentEvent::ShowPasskey { .. }) => {
                let (AgentEvent::ShowPin { device, .. } | AgentEvent::ShowPasskey { device, .. }) =
                    &e
                else {
                    return;
                };
                let name = self.bt_name(device);
                if let Some(t) = bluetooth::event_text(&name, &e) {
                    self.say(ui, &t);
                }
            }
        }
    }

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
                    self.problem(ui, "A passkey is up to six digits.");
                    Answer::No
                }
            },
            _ => Answer::No,
        };
        if let Some(h) = &self.started.bus {
            h.answer(id, answer);
        }
    }

    fn done(&mut self, ui: &mut Ui, op: &Op, result: Result<(), String>) {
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
        if op.is_printer() {
            self.reload_printers();
        }
        if matches!(op, Op::NotifyDnd { .. }) {
            self.reload_alerts();
        }
        if op.is_region() {
            self.work(
                "region-read",
                || Update::Region(rot_desktop::region::read()),
            );
        }
        if op.is_login() {
            self.login_busy = false;
            self.reload_login();
        }
        match (result, op) {
            (Err(e), _) => self.problem_as(ui, "op", &e),
            (Ok(()), Op::UserAdd { user, .. }) => self.instruct(
                ui,
                format!(
                    "User {user} added without a password. An administrator sets one with: \
                     sudo passwd {user}"
                ),
            ),
            (Ok(()), Op::LoginSession { .. } | Op::LoginFlag { .. } | Op::LoginKind { .. }) => {
                self.say(ui, "Saved. The change shows at the next login screen.");
            }
            (Ok(()), Op::WifiConnect { ssid, .. } | Op::WifiEnterprise { ssid, .. }) => {
                self.say(ui, format!("Connecting to {ssid}\u{2026}"));
            }
            (Ok(()), Op::Hotspot { ssid, password, .. }) => self.instruct(
                ui,
                format!(
                    "Hotspot {ssid} is on. Password: {}. Write it down; it is not shown again.",
                    password.expose()
                ),
            ),
            (Ok(()), _) => self.clear_as(ui, "op"),
        }
    }

    fn act_async(&mut self, ui: &mut Ui, op: Op, secret: Option<Secret>) {
        if op.is_bus()
            && let Some(h) = &self.started.bus
        {
            h.act(op, secret);
            return;
        }
        let act = self.act;
        self.spawn(ui, move || {
            let result = act(&op);
            Msg::Live(Update::Done { op, result })
        });
    }

    fn run_op(&mut self, ui: &mut Ui, op: Op) {
        match op {
            Op::OutEnabled { .. }
            | Op::OutMode { .. }
            | Op::OutScalePreset { .. }
            | Op::OutScale { .. }
            | Op::OutX { .. }
            | Op::OutY { .. }
            | Op::OutPlace { .. }
            | Op::OutTransform { .. } => self.edit_display(ui, &op),
            Op::OutReset => {
                if let Feed::Up(st) = &mut self.data.displays {
                    st.discard();
                }
                self.clear_status(ui);
                self.rebuild(ui);
            }
            Op::OutApply => self.apply_displays(ui),
            Op::OutSave => self.save_displays(ui),
            Op::WifiConnect { .. } => self.connect(ui, op),
            Op::AskWiredEap { device, name } => {
                let flow = netforms::Flow::start(netforms::Target::Wired { device, name });
                ui.open_dialog_tagged(flow.spec(), Ask::Eap(flow));
            }
            Op::AskConnection { uuid } => {
                let saved = match &self.data.net {
                    Feed::Up(n) => n.saved.iter().find(|s| s.uuid == uuid).cloned(),
                    _ => None,
                };
                if let Some(saved) = saved {
                    let flow = netforms::ConnFlow::start(saved);
                    ui.open_dialog_tagged(flow.spec(), Ask::Conn(flow));
                }
            }
            Op::AskHotspot { device } => {
                ui.open_dialog_tagged(netforms::hotspot_spec(), Ask::Hotspot(device));
            }
            Op::AskHiddenWifi { device } => self.ask(ui, FormKind::HiddenWifi { device }),
            Op::AskVpnImport => self.ask(ui, FormKind::VpnImport),
            Op::AskVpnAdd => {
                let flow = netforms::VpnFlow::start();
                ui.open_dialog_tagged(flow.spec(), Ask::Vpn(flow));
            }
            Op::PrinterScan => {
                let known = match &self.data.printers {
                    Feed::Up(o) => o.printers.clone(),
                    _ => Vec::new(),
                };
                self.say(ui, "Searching for printers\u{2026}");
                self.work("printers-scan", move || {
                    Update::Found(rot_desktop::printers::discover(&known))
                });
            }
            Op::NotifyMute { app, on } => self.mute_app(ui, app, on),
            Op::AskFullName { user } => self.ask(ui, FormKind::FullName { user }),
            Op::AskAddUser => self.ask(ui, FormKind::AddUser),
            Op::AskRemoveUser { user, uid } => self.ask(ui, FormKind::RemoveUser { user, uid }),
            Op::LoginSession { .. } | Op::LoginFlag { .. } | Op::LoginKind { .. } => {
                if self.login_busy {
                    self.problem(ui, "Waiting for the previous login change to finish.");
                    self.rebuild(ui);
                } else {
                    self.login_busy = true;
                    self.say(ui, "Saving the login configuration\u{2026}");
                    self.act_async(ui, op, None);
                }
            }
            _ => self.act_async(ui, op, None),
        }
    }

    fn mute_app(&mut self, ui: &mut Ui, app: String, on: bool) {
        let Some(target) = alerts::shell_target() else {
            return;
        };
        let mut muted = match &self.data.alerts {
            Feed::Up(s) => s.muted.clone(),
            _ => Vec::new(),
        };
        muted.retain(|m| *m != app);
        if on {
            muted.push(app);
        }
        if let Feed::Up(s) = &mut self.data.alerts {
            s.muted.clone_from(&muted);
        }
        let value = toml::Value::Array(muted.into_iter().map(toml::Value::String).collect());
        let env = self.env.clone();
        self.spawn(ui, move || {
            let result = store::write(&env, target, alerts::MUTED_KEY, &value);
            Msg::Written {
                target,
                label: "Muted applications".into(),
                layers: matches!(&result, Ok(s) if s.changed).then(|| store::load_all(&env)),
                result,
                notice: None,
                refresh_on_err: true,
                refresh_on_same: false,
                same_note: None,
            }
        });
    }

    fn pending_join(&mut self, ui: &mut Ui) {
        let Feed::Up(n) = &self.data.net else { return };
        let Some(ssid) = self.join.take() else { return };
        let Some(a) = n.aps.iter().find(|a| a.ssid == ssid) else {
            self.problem(ui, format!("{ssid} is not in range."));
            return;
        };
        let op = Op::WifiConnect {
            device: a.device.clone(),
            ap: a.path.clone(),
            ssid: a.ssid.clone(),
            security: a.security,
            hidden: false,
            all_users: false,
        };
        self.connect(ui, op);
    }

    fn connect(&mut self, ui: &mut Ui, op: Op) {
        let Op::WifiConnect {
            device,
            ap,
            ssid,
            security,
            hidden,
            ..
        } = &op
        else {
            return;
        };
        let known = matches!(&self.data.net, Feed::Up(n)
            if n.aps.iter().any(|a| &a.ssid == ssid && a.known));
        if security.needs_eap() && !known {
            let flow = netforms::Flow::start(netforms::Target::Wifi {
                device: device.clone(),
                ap: ap.clone(),
                ssid: ssid.clone(),
                hidden: *hidden,
            });
            ui.open_dialog_tagged(flow.spec(), Ask::Eap(flow));
        } else if security.needs_password() && !known {
            ui.open_dialog_tagged(dialogs::wifi(ssid), Ask::Wifi(op));
        } else {
            self.act_async(ui, op, None);
        }
    }

    fn hotspot_drops_uplink(&self) -> bool {
        matches!(&self.data.net, Feed::Up(n) if rot_desktop::nm_conn::drops_uplink(n))
    }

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
            FormKind::HiddenWifi { .. } => netforms::hidden_spec(),
            FormKind::VpnImport => dialogs::picker(
                "Import a VPN connection",
                "An OpenVPN .ovpn file or a WireGuard .conf file.".into(),
                ("path", "File"),
                Ty::Path {
                    kind: PathKind::File,
                    extensions: vec!["ovpn".into(), "conf".into()],
                    unset: None,
                },
                "",
                "Import",
            ),
            FormKind::Timezone => dialogs::picker(
                "Change time zone",
                "Choose the time zone this computer uses.".into(),
                ("zone", "Time zone"),
                Ty::Pick {
                    source: Source::Timezone,
                    named: None,
                },
                self.data
                    .time
                    .as_ref()
                    .and_then(|t| t.as_ref().ok())
                    .map_or("", |t| t.timezone.as_str()),
                "Change",
            ),
            FormKind::RemoveUser { user, .. } => MessageDialog::confirm(
                format!("Remove {user}?"),
                "The account can no longer log in.",
                "Remove user",
            )
            .destructive()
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
                match rot_desktop::users::valid_full_name(&full) {
                    Ok(()) => Op::UserFullName { user, full },
                    Err(e) => return self.problem(ui, &e),
                }
            }
            FormKind::AddUser => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                let (user, full) = (text("user"), text("full"));
                if let Err(e) = rot_desktop::users::valid_login(&user)
                    .and(rot_desktop::users::valid_full_name(&full))
                {
                    return self.problem(ui, &e);
                }
                Op::UserAdd { user, full }
            }
            FormKind::VpnImport => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                Op::VpnImport { path: text("path") }
            }
            FormKind::HiddenWifi { device } => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match netforms::hidden_op(device, &text("ssid"), &text("security")) {
                    Ok(op) => return self.run_op(ui, op),
                    Err(e) => return self.problem(ui, &e),
                }
            }
            FormKind::Timezone => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                let zone = text("zone");
                self.start(ui, Job::Time, move || Msg::Time {
                    what: "Time zone",
                    set: clock::set_timezone(&zone),
                    state: clock::state(),
                });
                return;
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
            self.reload_layers();
            self.refresh_values(ui);
            return;
        };
        match ask {
            Ask::Form(kind) => self.form_closed(ui, kind, &r),
            Ask::Bluetooth { id, kind } => self.bt_answered(ui, id, kind, r),
            Ask::ResetPage(keys) => {
                if r.is(MESSAGE_CONFIRM) {
                    let label = format!("Defaults for {} preferences", keys.len());
                    self.reset_keys(ui, keys, label, None);
                }
            }
            Ask::Eap(flow) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match flow.answer(r) {
                    netforms::Next::Ask(flow) => {
                        ui.open_dialog_tagged(flow.spec(), Ask::Eap(flow));
                    }
                    netforms::Next::Run(op) => self.act_async(ui, *op, None),
                }
            }
            Ask::Vpn(flow) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match flow.answer(r) {
                    netforms::VpnNext::Ask(flow) => {
                        ui.open_dialog_tagged(flow.spec(), Ask::Vpn(flow));
                    }
                    netforms::VpnNext::Run(op) => self.act_async(ui, *op, None),
                }
            }
            Ask::Conn(flow) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match flow.answer(r) {
                    netforms::ConnNext::Ask(flow) => {
                        ui.open_dialog_tagged(flow.spec(), Ask::Conn(flow));
                    }
                    netforms::ConnNext::Run(op) => self.act_async(ui, *op, None),
                }
            }
            Ask::Confirm(op) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.act_async(ui, *op, None);
                }
            }
            Ask::Hotspot(device) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                match netforms::hotspot_op(device, &mut r) {
                    Ok(op) if self.hotspot_drops_uplink() => {
                        let spec = MessageDialog::confirm(
                            "Start the hotspot?",
                            "Wi-Fi is your only connection to the internet. The hotspot uses the same adapter, so this computer will go offline and have nothing to share.",
                            "Start anyway",
                        )
                        .spec();
                        ui.open_dialog_tagged(spec, Ask::Confirm(Box::new(op)));
                    }
                    Ok(op) => self.act_async(ui, op, None),
                    Err(e) => self.problem(ui, &e),
                }
            }
            Ask::Wifi(op) => {
                if !r.is(dialogs::CONNECT) {
                    return;
                }
                let all = r.bool(dialogs::ALL_USERS_KEY).unwrap_or(false);
                let op = match op {
                    Op::WifiConnect {
                        device,
                        ap,
                        ssid,
                        security,
                        hidden,
                        ..
                    } => Op::WifiConnect {
                        device,
                        ap,
                        ssid,
                        security,
                        hidden,
                        all_users: all,
                    },
                    other => other,
                };
                match r.take_text(dialogs::PASSWORD).filter(|t| !t.is_empty()) {
                    Some(typed) => self.act_async(ui, op, Some(Secret::new(typed))),
                    None => self.problem(ui, "A password is needed to connect."),
                }
            }
            Ask::Keep(token) => {
                self.keep = None;
                if r.is(MESSAGE_CONFIRM) {
                    if self.reverter.keep(token) {
                        self.say(
                            ui,
                            "Display settings kept. Save them to make them permanent.",
                        );
                        self.displays_changed(ui);
                    } else {
                        self.problem(ui, "These display settings were already reverted.");
                    }
                } else {
                    self.revert_displays(ui, token);
                }
            }
        }
    }

    fn displays_changed(&mut self, ui: &mut Ui) {
        self.data.displays_busy = self.reverter.busy();
        self.rebuild(ui);
    }

    fn edit_display(&mut self, ui: &mut Ui, op: &Op) {
        if self.reverter.busy() {
            self.problem(ui, "Wait for the current display change to finish.");
            self.rebuild(ui);
            return;
        }
        let Feed::Up(st) = &mut self.data.displays else {
            return;
        };
        match st.edit(op) {
            Err(e) => {
                self.problem(ui, &e);
                self.rebuild(ui);
            }
            Ok(()) if op.is_draft_edit() => self.sync_apply_buttons(ui),
            Ok(()) => self.rebuild(ui),
        }
    }

    fn sync_apply_buttons(&mut self, ui: &mut Ui) {
        self.rebuild_pages();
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
            self.problem(ui, &e);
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
            self.say(ui, "Testing the new display settings\u{2026}");
        } else {
            let _ = self
                .reverter
                .applied(token, Err("Output management is not available.".into()));
            self.problem(ui, "Output management is not available.");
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
                self.say(ui, "Display settings applied. Keep them?");
            }
            Applied::Failed(e) => {
                self.problem(ui, format!("Display settings not applied: {e}"));
                self.displays_changed(ui);
            }
            Applied::Reverted => {
                if let Feed::Up(st) = &mut self.data.displays {
                    st.discard();
                }
                self.say(ui, "The previous display settings are back.");
                self.displays_changed(ui);
            }
            Applied::Stale => {}
        }
    }

    fn revert_displays(&mut self, ui: &mut Ui, token: u64) {
        let Some((rt, cfg)) = self.reverter.expired(token) else {
            return;
        };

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
            self.say(ui, "Restoring the previous display settings\u{2026}");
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
            self.problem(ui, "Apply or discard the changes first.");
            return;
        }
        let (env, current) = (self.env.clone(), st.current());
        self.spawn(ui, move || {
            let result = displays::save(&env, &current);
            Msg::Written {
                target: Target::WM,
                label: "Display layout".into(),
                layers: matches!(&result, Ok(s) if s.changed).then(|| store::load_all(&env)),
                result,
                refresh_on_err: false,
                refresh_on_same: false,
                same_note: Some("The display layout is already saved."),
                notice: None,
            }
        });
    }

    fn position(&self, w: WidgetId) -> Option<usize> {
        self.shown().iter().position(|s| s.ctl.is(w))
    }

    fn open_position(&self, w: WidgetId) -> Option<usize> {
        self.shown()
            .iter()
            .position(|s| s.open.is_some_and(|b| b.id() == w))
    }

    fn open_in_app(&mut self, ui: &mut Ui, idx: usize) {
        let Some(link) = self.shown_at(idx).and_then(|s| s.item.link.clone()) else {
            return;
        };
        let argv = [
            link.app.to_string(),
            "--preferences".to_string(),
            link.key.clone(),
        ];
        match rot_desktop::launch::launch(&argv, None) {
            Ok(()) => self.say(ui, format!("Opening {} preferences.", link.title)),
            Err(e) => self.problem(ui, format!("{}: {e:#}", link.app)),
        }
    }

    fn edit_key(&mut self, ui: &mut Ui, target: Target, key: &str) {
        let Some(schema) = crate::schemas::find(target.component()) else {
            return;
        };
        let spec =
            rot_ui::prefs::preferences_dialog(schema, &target.user_path(&self.env), &[], Some(key));
        ui.open_dialog(spec);
    }

    fn reset_position(&self, w: WidgetId) -> Option<usize> {
        self.shown().iter().position(|s| s.reset_id() == Some(w))
    }

    fn crumb_position(&self, w: WidgetId) -> Option<usize> {
        self.shown()
            .iter()
            .position(|s| s.crumb.is_some_and(|b| b.id() == w))
    }

    fn reveal(&mut self, ui: &mut Ui, page: usize, id: &str) {
        let advanced = self.pages.get(page).is_some_and(|p| {
            p.groups
                .iter()
                .flat_map(|g| g.items.iter())
                .any(|i| i.id == id && i.advanced)
        });
        if advanced && let Some(on) = self.advanced_on.get_mut(page) {
            *on = true;
        }
        self.open_page(ui, page);
        let row = self
            .views
            .get(page)
            .and_then(|v| v.shown.iter().find(|s| s.item.id == id))
            .map(|s| s.row);
        if let Some(row) = row {
            ui.scroll_into_view(row);
            self.flash_row(ui, row);
        }
    }

    fn flash_row(&mut self, ui: &mut Ui, row: WidgetId) {
        if let Some((old, _)) = self.flash.take() {
            ui.set_look(old, LookOverride::default());
        }
        let bg = ui.theme().list.selection;
        ui.set_look(
            row,
            LookOverride {
                bg: Some(Some(bg)),
                ..LookOverride::default()
            },
        );
        self.flash_seq += 1;
        let token = self.flash_seq;
        self.flash = Some((row, token));
        if let Some(w) = &self.waker {
            w.send_after(FLASH, Msg::Unflash { token });
        }
    }

    fn unflash(&mut self, ui: &mut Ui, token: u64) {
        if let Some((row, t)) = self.flash
            && t == token
        {
            ui.set_look(row, LookOverride::default());
            self.flash = None;
        }
    }

    fn open_first(&mut self, ui: &mut Ui) {
        let v = self.pages.len();
        let first = self.sections(v).into_iter().find_map(|s| {
            let (page, _) = s.crumb?;
            let (item, _, _) = s.items.into_iter().next()?;
            Some((page, item.id))
        });
        if let Some((page, id)) = first {
            self.reveal(ui, page, &id);
        }
    }

    fn advanced_toggled(&mut self, ui: &mut Ui, w: WidgetId, on: bool) -> bool {
        let Some(v) = self.views.iter().position(|v| {
            v.header
                .as_ref()
                .and_then(|h| h.advanced)
                .is_some_and(|a| a.id() == w)
        }) else {
            return false;
        };
        if let Some(flag) = self.advanced_on.get_mut(v) {
            *flag = on;
        }
        self.refresh_view(ui, v);
        true
    }

    fn restart_clicked(&mut self, w: WidgetId) -> bool {
        let Some(v) = self
            .views
            .iter()
            .position(|v| v.header.as_ref().is_some_and(|h| h.restart.id() == w))
        else {
            return false;
        };
        if let Some(unit) = self.restart_unit(v) {
            self.work("restart-unit", move || Msg::Restarted {
                result: sys::restart_unit(&unit),
                unit,
            });
        }
        true
    }

    fn logout_clicked(&mut self, w: WidgetId) -> bool {
        if !self
            .views
            .iter()
            .any(|v| v.header.as_ref().is_some_and(|h| h.logout.id() == w))
        {
            return false;
        }
        self.work("log-out", || Msg::LoggedOut(sys::log_out()));
        true
    }

    fn reset_page_clicked(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        let Some(v) = self
            .views
            .iter()
            .position(|v| v.header.as_ref().is_some_and(|h| h.reset.id() == w))
        else {
            return false;
        };
        self.ask_reset_page(ui, v);
        true
    }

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
        self.rebuild_pages();
        self.refresh_view(ui, v);
        ui.update(self.stack, |s| s.set_value(v));
        self.clear_status(ui);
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
        if self.component.handle_help(ui, self.menu, &ABOUT, c) {
            return;
        }
        let Some(cmd) = Command::parse(c) else {
            return;
        };
        match cmd {
            Command::Quit | Command::Close => self.request_quit(ui),
            Command::Find => ui.set_focus(Some(self.search.id())),
            Command::PrevCategory => self.step_category(ui, -1),
            Command::NextCategory => self.step_category(ui, 1),
            Command::Preferences => self.preferences(ui, None),
        }
    }

    fn config_reloaded(&mut self, ui: &mut Ui, texts: &LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        self.config = loaded.value;
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, &p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
    }
}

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

    fn control_event(&mut self, ui: &mut Ui, e: &Event) -> bool {
        enum Out {
            Commit(State),
            Schedule(State),
            Number(f64),
            Reject(String),
            Skip,
        }
        let mut hit: Option<(usize, Out)> = None;
        for (idx, sh) in self.shown().iter().enumerate() {
            let out = match &sh.ctl {
                Ctl::Field(f) => f.handle(ui, e).map(|changed| match (changed, f.value(ui)) {
                    (true, Some(v)) => Out::Commit(State::Text(v)),
                    _ => Out::Skip,
                }),
                Ctl::Number(n) => n.handle(ui, e).map(|v| v.map_or(Out::Skip, Out::Number)),
                Ctl::Subset(c) => c
                    .handle(e)
                    .then(|| Out::Commit(State::Strings(c.value(ui)))),
                Ctl::Programs(c) => c.handle(ui, e).map(|edit| match edit {
                    programs::Edit::Changed => Out::Commit(State::Strings(c.value())),
                    programs::Edit::Rejected(why) => Out::Reject(why),
                }),
                Ctl::List(c) => c.handle(ui, e).map(|edit| match edit {
                    ListEdit::Typed => Out::Schedule(State::Strings(c.value(ui))),
                    ListEdit::Removed => Out::Commit(State::Strings(c.value(ui))),
                    ListEdit::Added => Out::Skip,
                }),
                _ => None,
            };
            if let Some(o) = out {
                hit = Some((idx, o));
                break;
            }
        }
        let Some((idx, out)) = hit else {
            return false;
        };
        match out {
            Out::Commit(state) => self.commit(ui, idx, state, false),
            Out::Schedule(state) => self.schedule(idx, state),
            Out::Reject(why) => self.problem(ui, &why),
            Out::Number(v) => {
                let draft = match self.shown_at(idx).map(|s| &s.item.kind) {
                    Some(Kind::Level { op, .. }) if op.is_draft_edit() => Some(op.with_level(v)),
                    _ => None,
                };
                match draft {
                    Some(op) => self.run_op(ui, op),
                    None => self.schedule(idx, State::Number(v)),
                }
            }
            Out::Skip => {}
        }
        true
    }

    fn on_event(&mut self, ui: &mut Ui, e: Event) {
        if self.control_event(ui, &e) {
            return;
        }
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
                        Ctl::Text(id) => {
                            let t = ui
                                .get(id)
                                .map(|t| t.value().to_string())
                                .unwrap_or_default();
                            let key = sh.item.id.clone();
                            self.debounce.touch(&key, State::Text(t));
                        }
                        Ctl::Chord(id) => {
                            let t = ui
                                .get(id)
                                .map(|k| k.value().to_string())
                                .unwrap_or_default();
                            self.commit(ui, idx, State::Text(t), false);
                        }
                        Ctl::Arrange(id) => {
                            if let Some((head, x, y)) = ui.get(id).and_then(Arrange::take_placed) {
                                self.run_op(ui, Op::OutPlace { head, x, y });
                            }
                        }
                        Ctl::Rows { .. } => self.filter_rows(ui, idx),
                        _ => {}
                    }
                }
            }
            Event::Submitted(w) if w == self.search.id() => self.open_first(ui),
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
            Event::Toggled(w, on) if self.advanced_toggled(ui, w, on) => {}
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
                if self.reset_page_clicked(ui, w)
                    || self.restart_clicked(w)
                    || self.logout_clicked(w)
                {
                } else if let Some(idx) = self.crumb_position(w) {
                    let hit = self.shown_at(idx).map(|s| (s.page, s.item.id.clone()));
                    if let Some((page, id)) = hit {
                        self.reveal(ui, page, &id);
                    }
                } else if let Some(idx) = self.reset_position(w) {
                    self.reset(ui, idx);
                } else if let Some(idx) = self.open_position(w) {
                    self.open_in_app(ui, idx);
                } else if let Some(idx) = self.position(w)
                    && let Some(sh) = self.shown_at(idx)
                {
                    match (&sh.ctl, sh.item.kind.clone()) {
                        (_, Kind::Action { action, .. }) => self.action(ui, action),
                        (_, Kind::Edit { target, key }) => self.edit_key(ui, target, &key),
                        (Ctl::Button(_), Kind::Setting(s)) => self.edit_key(ui, s.target, &s.key),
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

impl StatusReport for Settings {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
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
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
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
            self.jobs.clear();
            self.login_busy = false;
            self.rebuild(ui);
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if self.component.owns(&texts) {
            self.config_reloaded(ui, &texts);
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.on_event(ui, e);
        self.commit_unfocused_text(ui);
    }
}
