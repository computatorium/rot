use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::install::alongside;
use crate::install::catalog::Catalog;
use crate::install::console::{self, TextSize};
use crate::install::event::AppEvent;
use crate::install::exec::{
    Failure, InstallJob, Job, Step, StepStatus, Worker, WorkerMsg, steps_for,
};
use crate::install::hardware::{self, Nvidia, Recommendations, SCALES};
use crate::install::input::{SecretInput, TextInput};
use crate::install::lists::{Entry, Lists};
use crate::install::log::Log;
use crate::install::model::Choices;
use crate::install::network::NetStatus;
use crate::install::palettes::{self, PALETTE_ACCENT, Palettes};
use crate::install::preflight::{Preflight, PreflightInput};
use crate::install::probe::{Probe, RunMode};
use crate::install::selection;
use crate::install::settings::{self, ConfigSource, TIMEOUTS};
use crate::install::state::InstallState;
use crate::install::storage::{self, Ids, Mode};
use crate::install::ui::form::{Item, View, focusables};
use crate::install::ui::screens;
use crate::install::ui::theme::{Theme, Tone};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Screen {
    Welcome,
    Network,
    Hardware,
    Account,
    Storage,
    Locale,
    Desktop,
    Software,
    Appearance,
    Boot,
    Summary,
    Review,
    Install,
    Done,
}

impl Screen {
    pub const ALL: [Screen; 14] = [
        Screen::Welcome,
        Screen::Network,
        Screen::Hardware,
        Screen::Account,
        Screen::Storage,
        Screen::Locale,
        Screen::Desktop,
        Screen::Software,
        Screen::Appearance,
        Screen::Boot,
        Screen::Summary,
        Screen::Review,
        Screen::Install,
        Screen::Done,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Screen::Welcome => "Welcome",
            Screen::Network => "Network",
            Screen::Hardware => "Hardware",
            Screen::Storage => "Storage",
            Screen::Account => "Account",
            Screen::Locale => "Language",
            Screen::Desktop => "Desktop",
            Screen::Software => "Software",
            Screen::Appearance => "Appearance",
            Screen::Boot => "Boot and login",
            Screen::Summary => "Summary",
            Screen::Review => "Review",
            Screen::Install => "Install",
            Screen::Done => "Done",
        }
    }

    pub fn index(self) -> usize {
        Screen::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn next(self) -> Screen {
        match self {
            Screen::Welcome => Screen::Network,
            Screen::Network => Screen::Hardware,
            Screen::Hardware => Screen::Account,
            Screen::Account => Screen::Storage,
            Screen::Storage => Screen::Locale,
            Screen::Locale => Screen::Desktop,
            Screen::Desktop => Screen::Software,
            Screen::Software => Screen::Appearance,
            Screen::Appearance => Screen::Boot,
            Screen::Boot => Screen::Summary,
            other => other,
        }
    }

    fn prev(self) -> Screen {
        match self {
            Screen::Welcome => Screen::Welcome,
            Screen::Network => Screen::Welcome,
            Screen::Hardware => Screen::Network,
            Screen::Account => Screen::Hardware,
            Screen::Storage => Screen::Account,
            Screen::Locale => Screen::Storage,
            Screen::Desktop => Screen::Locale,
            Screen::Software => Screen::Desktop,
            Screen::Appearance => Screen::Software,
            Screen::Boot => Screen::Appearance,
            Screen::Summary => Screen::Boot,
            Screen::Review => Screen::Summary,
            other => other,
        }
    }

    fn refreshable(self) -> bool {
        matches!(
            self,
            Screen::Network | Screen::Hardware | Screen::Storage | Screen::Welcome
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    FullName,
    User,
    Password,
    Confirm,
    Hostname,
    Passphrase,
    PassConfirm,
    Flake,
    Attr,
    Filter,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Locale,
    Keymap,
    XkbLayout,
    XkbVariant,
    Timezone,
    Machine,
    Scale,
    Palette,
    Accent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Next,
    Back,
    Shell,
    TextSize(TextSize),
    NetConfigure,
    Refresh,
    Offline(bool),
    Laptop,
    Nvidia(Nvidia),
    Bluetooth,
    HwReset,
    StorageMode(Mode),
    Disk(String),
    Esp(String),
    Root(String),
    Region(u64),
    Space(String),
    FormatEsp,
    Encrypt,
    Edit(Field),
    Pick(PickKind),
    Desktop(String),
    Group(String),
    Theme(String),
    ThemeMode(selection::Mode),
    Timeout,
    Splash,
    Autologin,
    Source(bool),
    Jump(Screen),
    StartReview,
    Ack(usize),
    Install,
    FinishDryRun,
    RetryDeploy,
    ApplyLater,
    LeaveFailed,
    Reboot,
    Exit,
}

pub struct Picker {
    pub kind: PickKind,
    pub title: String,
    pub entries: Vec<Entry>,
    pub filter: TextInput,
    /// Index into the filtered matches.
    pub sel: usize,
    pub scroll: usize,
    /// A typed value that is not in the list may be used.
    pub free: bool,
    pub note: String,
}

impl Picker {
    pub fn matches(&self) -> Vec<usize> {
        let f = self.filter.trimmed().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                f.is_empty()
                    || e.value.to_lowercase().contains(&f)
                    || e.detail.to_lowercase().contains(&f)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    Quit,
    Install,
    CancelInstall,
    Reboot,
    LeaveFailed,
}

pub struct Confirm {
    pub title: String,
    pub body: Vec<(String, Tone)>,
    /// Text the user must type, and what they typed.
    pub typed: Option<(String, TextInput)>,
    pub yes: String,
    pub no: String,
    pub action: ConfirmAction,
}

pub struct Message {
    pub title: String,
    pub body: String,
    pub tone: Tone,
}

pub enum Overlay {
    Help,
    Picker(Picker),
    Confirm(Confirm),
    Message(Message),
}

pub struct Busy {
    pub title: String,
    pub lines: VecDeque<String>,
    pub cancellable: bool,
}

#[derive(Default)]
pub struct InstallView {
    pub steps: Vec<(Step, StepStatus)>,
    pub log: VecDeque<String>,
    /// Lines scrolled up from the bottom; 0 follows new output.
    pub back: usize,
    pub log_height: usize,
    pub wrapped: usize,
    pub running: bool,
    pub failure: Option<Failure>,
    pub finished: bool,
    pub cancel_requested: bool,
    pub button: usize,
}

const LOG_LINES: usize = 5000;

/// Work the main loop does because it needs the terminal.
pub enum Request {
    Shell,
    Nmtui,
}

pub struct App {
    pub th: Theme,
    pub dry_run: bool,
    pub run_mode: RunMode,
    pub palettes: Option<Palettes>,
    pub ready: bool,
    pub catalog: Arc<Catalog>,
    pub probe: Arc<Probe>,
    pub rec: Recommendations,
    pub lists: Lists,
    pub choices: Choices,
    pub net: Option<NetStatus>,
    pub screen: Screen,
    pub views: HashMap<Screen, View>,
    pub visited: BTreeSet<Screen>,
    pub overlay: Option<Overlay>,
    pub busy: Option<Busy>,
    pub return_to_summary: bool,
    pub hw_notes: Vec<String>,
    pub filter: TextInput,
    pub preflight: Option<Preflight>,
    pub acks: Vec<bool>,
    pub install: InstallView,
    pub text_size: Option<TextSize>,
    pub vt: Option<String>,
    pub prior: Option<InstallState>,
    pub worker: Worker,
    pub log: Log,
    pub quit: bool,
    pub quit_after_worker: bool,
    pub request: Option<Request>,
    pub status: Option<(String, Tone)>,
    pub probing: bool,
}

pub enum FieldRef<'a> {
    Text(&'a mut TextInput),
    Secret(&'a mut SecretInput),
}

impl App {
    pub fn new(
        th: Theme,
        dry_run: bool,
        run_mode: RunMode,
        catalog: Catalog,
        palettes: Option<Palettes>,
        worker: Worker,
        log: Log,
    ) -> App {
        let catalog = Arc::new(catalog);
        let probe = Probe::default();
        let rec = hardware::recommend(&catalog, &probe, None);
        let choices = Choices::new(&catalog, &probe, &rec);
        let mut app = App {
            th,
            dry_run,
            run_mode,
            palettes,
            ready: false,
            catalog,
            probe: Arc::new(probe),
            rec,
            lists: Lists::load(),
            choices,
            net: None,
            screen: Screen::Welcome,
            views: HashMap::new(),
            visited: BTreeSet::new(),
            overlay: None,
            busy: None,
            return_to_summary: false,
            hw_notes: Vec::new(),
            filter: TextInput::default(),
            preflight: None,
            acks: Vec::new(),
            install: InstallView::default(),
            text_size: None,
            vt: console::linux_vt(),
            prior: (run_mode != RunMode::FirstBoot)
                .then(InstallState::load)
                .flatten()
                .filter(|s| !s.finished && !s.completed.is_empty()),
            worker,
            log,
            quit: false,
            quit_after_worker: false,
            request: None,
            status: None,
            probing: true,
        };
        app.visited.insert(Screen::Welcome);
        app.worker.submit(Job::Probe(run_mode));
        app
    }

    pub fn system(&self) -> &'static str {
        self.probe.nix_system.unwrap_or("x86_64-linux")
    }

    pub fn view(&mut self, s: Screen) -> &mut View {
        self.views.entry(s).or_insert(View {
            follow: true,
            ..View::default()
        })
    }

    pub fn items(&self, s: Screen) -> Vec<Item> {
        screens::items(self, s)
    }

    fn message(&mut self, title: impl Into<String>, body: impl Into<String>, tone: Tone) {
        self.overlay = Some(Overlay::Message(Message {
            title: title.into(),
            body: body.into(),
            tone,
        }));
    }

    fn worker_busy(&self) -> bool {
        self.busy.is_some() || self.install.running
    }

    pub fn handle(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Key(k) => self.on_key(k),
            AppEvent::Paste(s) => self.on_paste(&s),
            AppEvent::Resize => {}
            AppEvent::Worker(m) => self.on_worker(m),
            AppEvent::InputClosed(why) => {
                self.log.line(&format!("input closed: {why}"));
                if self.install.running {
                    self.worker.cancel.cancel();
                    self.quit_after_worker = true;
                } else {
                    self.quit = true;
                }
            }
        }
    }

    fn on_worker(&mut self, m: WorkerMsg) {
        match m {
            WorkerMsg::Probed { probe, net } => self.on_probed(*probe, net),
            WorkerMsg::Net(n) => {
                self.net = Some(n);
                self.status = Some(("Network status updated.".into(), Tone::Dim));
            }
            WorkerMsg::Progress(s) => {
                if let Some(b) = &mut self.busy {
                    b.lines.push_back(s);
                    while b.lines.len() > 200 {
                        b.lines.pop_front();
                    }
                }
            }
            WorkerMsg::Preflight(r) => {
                self.busy = None;
                match r {
                    Ok(p) => {
                        self.acks = vec![false; p.acks.len()];
                        self.preflight = Some(*p);
                        self.views.remove(&Screen::Review);
                        self.go(Screen::Review);
                    }
                    Err(e) => {
                        if self.worker.cancel.is_cancelled() {
                            self.status = Some(("The review was cancelled.".into(), Tone::Warn));
                        } else {
                            self.message(
                                "The installation plan could not be prepared",
                                e,
                                Tone::Bad,
                            );
                        }
                    }
                }
            }
            WorkerMsg::Steps(steps) => {
                self.install.steps = steps
                    .into_iter()
                    .map(|s| (s, StepStatus::Pending))
                    .collect();
            }
            WorkerMsg::Step(step, st) => {
                if let Some(e) = self.install.steps.iter_mut().find(|(s, _)| *s == step) {
                    e.1 = st;
                }
            }
            WorkerMsg::Line(l) => {
                self.install.log.push_back(l);
                while self.install.log.len() > LOG_LINES {
                    self.install.log.pop_front();
                }
                if self.install.back > 0 {
                    self.install.back += 1;
                }
            }
            WorkerMsg::Installed(r) => {
                self.install.running = false;
                self.install.cancel_requested = false;
                match r {
                    Ok(()) => {
                        self.install.finished = true;
                        self.prior = None;
                        self.go(Screen::Done);
                    }
                    Err(f) => {
                        self.install.failure = Some(f);
                        self.install.button = 0;
                    }
                }
                if self.quit_after_worker {
                    self.quit = true;
                }
            }
            WorkerMsg::Released(r) => {
                self.busy = None;
                match r {
                    Ok(()) => {
                        self.install = InstallView::default();
                        self.preflight = None;
                        self.probing = true;
                        self.worker.submit(Job::Probe(self.run_mode));
                        self.go(Screen::Summary);
                        self.status = Some((
                            "The target was unmounted. Disks are being read again.".into(),
                            Tone::Dim,
                        ));
                    }
                    Err(e) => self.message("The target could not be unmounted", e, Tone::Bad),
                }
                if self.quit_after_worker {
                    self.quit = true;
                }
            }
            WorkerMsg::Reboot(r) => {
                self.busy = None;
                if let Err(e) = r {
                    self.message("Reboot failed", e, Tone::Bad);
                }
            }
        }
    }

    fn on_probed(&mut self, probe: Probe, net: NetStatus) {
        self.probing = false;
        self.net = Some(net);
        let rec = hardware::recommend(&self.catalog, &probe, self.prior.as_ref());
        if !self.ready {
            self.choices = Choices::new(&self.catalog, &probe, &rec);
            self.ready = true;
        } else {
            self.hw_notes = self.choices.hardware.reconcile(&rec);
            self.choices.follow(&self.rec, &rec);
            let st = &mut self.choices.storage;
            if st
                .disk
                .as_deref()
                .is_some_and(|d| probe.storage.disk(d).is_none())
            {
                st.disk = None;
            }
            for part in [&mut st.root, &mut st.esp] {
                if part
                    .as_deref()
                    .is_some_and(|d| probe.storage.partition(d).is_none())
                {
                    *part = None;
                }
            }
            self.status = Some(("Hardware and disks were read again.".into(), Tone::Dim));
        }
        self.rec = rec;
        self.probe = Arc::new(probe);
        self.preflight = None;
    }

    fn on_paste(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        match &mut self.overlay {
            Some(Overlay::Picker(p)) => {
                p.filter.insert_str(&s);
                p.sel = 0;
                p.scroll = 0;
                return;
            }
            Some(Overlay::Confirm(c)) => {
                if let Some((_, t)) = &mut c.typed {
                    t.insert_str(&s);
                }
                return;
            }
            Some(_) => return,
            None => {}
        }
        if let Some(Act::Edit(f)) = self.focused_act() {
            match self.field(f) {
                FieldRef::Text(t) => t.insert_str(&s),
                FieldRef::Secret(t) => t.insert_str(&s),
            }
            self.after_edit(f);
        }
    }

    fn focused_act(&self) -> Option<Act> {
        if matches!(self.screen, Screen::Install) {
            return None;
        }
        let items = self.items(self.screen);
        let foc = focusables(&items);
        let v = self.views.get(&self.screen).map(|v| v.focus).unwrap_or(0);
        foc.get(v.min(foc.len().saturating_sub(1)))
            .and_then(|&i| items[i].act.clone())
    }

    pub fn field(&mut self, f: Field) -> FieldRef<'_> {
        match f {
            Field::FullName => FieldRef::Text(&mut self.choices.account.full_name),
            Field::User => FieldRef::Text(&mut self.choices.account.user),
            Field::Password => FieldRef::Secret(&mut self.choices.account.password),
            Field::Confirm => FieldRef::Secret(&mut self.choices.account.confirm),
            Field::Hostname => FieldRef::Text(&mut self.choices.account.hostname),
            Field::Passphrase => FieldRef::Secret(&mut self.choices.storage.passphrase),
            Field::PassConfirm => FieldRef::Secret(&mut self.choices.storage.confirm),
            Field::Flake | Field::Attr => {
                if !self.choices.source.is_existing() {
                    self.choices.source = ConfigSource::Existing {
                        flake: TextInput::default(),
                        attr: TextInput::default(),
                    };
                }
                match &mut self.choices.source {
                    ConfigSource::Existing { flake, attr } => {
                        FieldRef::Text(if f == Field::Flake { flake } else { attr })
                    }
                    ConfigSource::Generated => FieldRef::Text(&mut self.filter),
                }
            }
            Field::Filter => FieldRef::Text(&mut self.filter),
            Field::Size => FieldRef::Text(&mut self.choices.storage.size),
        }
    }

    fn after_edit(&mut self, f: Field) {
        if f == Field::FullName {
            self.choices.account.derive_user();
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.overlay.is_some() {
            self.overlay_key(key);
            return;
        }
        if self.busy.is_some() {
            match key.code {
                KeyCode::Esc => {
                    if self.busy.as_ref().is_some_and(|b| b.cancellable) {
                        self.worker.cancel.cancel();
                    }
                }
                KeyCode::F(2) => self.request = Some(Request::Shell),
                KeyCode::Char('z') if ctrl => self.request = Some(Request::Shell),
                _ => {}
            }
            return;
        }
        if !self.ready {
            if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q')) {
                self.quit = true;
            }
            return;
        }
        let in_field = matches!(self.focused_act(), Some(Act::Edit(_)));
        self.status = None;
        match key.code {
            KeyCode::F(1) => {
                self.overlay = Some(Overlay::Help);
                return;
            }
            KeyCode::Char('?') if !in_field => {
                self.overlay = Some(Overlay::Help);
                return;
            }
            KeyCode::F(2) => {
                self.request = Some(Request::Shell);
                return;
            }
            KeyCode::Char('z') if ctrl => {
                self.request = Some(Request::Shell);
                return;
            }
            KeyCode::Char('c') | KeyCode::Char('q') if ctrl => {
                self.ask_quit();
                return;
            }
            KeyCode::Char('q') if !in_field && self.screen != Screen::Install => {
                self.ask_quit();
                return;
            }
            _ => {}
        }
        match self.screen {
            Screen::Install => self.install_key(key),
            _ => self.form_key(key, in_field),
        }
    }

    fn ask_quit(&mut self) {
        let (body, tone) = if self.install.running {
            (
                "An installation is running. Quitting stops it at the next safe point and leaves the target disk partly installed; you can recover it later with the Recovery storage mode.",
                Tone::Bad,
            )
        } else if self.install.finished {
            ("Rot is installed. Leave the installer?", Tone::Normal)
        } else if self.install.failure.is_some() {
            (
                "The target may still be mounted at /mnt. Quit anyway?",
                Tone::Warn,
            )
        } else {
            (
                "Nothing has been written to any disk. Quit the installer?",
                Tone::Normal,
            )
        };
        self.overlay = Some(Overlay::Confirm(Confirm {
            title: "Quit rot-install?".into(),
            body: vec![(body.into(), tone)],
            typed: None,
            yes: "Quit".into(),
            no: "Stay".into(),
            action: ConfirmAction::Quit,
        }));
    }

    pub fn go(&mut self, s: Screen) {
        if s == Screen::Summary {
            self.return_to_summary = false;
        }
        self.screen = s;
        self.visited.insert(s);
        let v = self.view(s);
        v.follow = true;
    }

    fn move_focus(&mut self, delta: isize, count: usize) {
        let s = self.screen;
        let v = self.view(s);
        if count == 0 {
            v.follow = false;
            v.scroll = (v.scroll as isize + delta).max(0) as usize;
            return;
        }
        let cur = v.focus.min(count - 1) as isize;
        let next = cur + delta;
        if next < 0 {
            if v.scroll > 0 {
                v.follow = false;
                v.scroll -= 1;
            }
            v.focus = 0;
            return;
        }
        if next as usize >= count {
            if v.scroll + v.height < v.total {
                v.follow = false;
                v.scroll += 1;
            }
            v.focus = count - 1;
            return;
        }
        v.focus = next as usize;
        v.follow = true;
    }

    fn page(&mut self, down: bool) {
        let s = self.screen;
        let v = self.view(s);
        let step = v.height.saturating_sub(2).max(1);
        v.follow = false;
        if down {
            v.scroll = (v.scroll + step).min(v.total.saturating_sub(v.height));
        } else {
            v.scroll = v.scroll.saturating_sub(step);
        }
    }

    fn form_key(&mut self, key: KeyEvent, in_field: bool) {
        let items = self.items(self.screen);
        let foc = focusables(&items);
        let count = foc.len();
        let focus_idx = {
            let v = self.view(self.screen);
            if count > 0 { v.focus.min(count - 1) } else { 0 }
        };
        let focused: Option<&Item> = foc.get(focus_idx).map(|&i| &items[i]);
        let act = focused.and_then(|i| i.act.clone());
        let enabled = focused.is_none_or(|i| i.enabled);

        if in_field && let Some(Act::Edit(f)) = &act {
            let passthrough = matches!(
                key.code,
                KeyCode::Tab
                    | KeyCode::BackTab
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Enter
                    | KeyCode::Esc
                    | KeyCode::PageUp
                    | KeyCode::PageDown
                    | KeyCode::F(_)
            );
            if !passthrough {
                let consumed = match self.field(*f) {
                    FieldRef::Text(t) => t.handle(&key),
                    FieldRef::Secret(t) => t.handle(&key),
                };
                if consumed {
                    self.after_edit(*f);
                    if *f == Field::Filter {
                        let v = self.view(self.screen);
                        v.scroll = 0;
                    }
                    return;
                }
            }
        }

        match key.code {
            KeyCode::Tab | KeyCode::Down => self.move_focus(1, count),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(-1, count),
            KeyCode::PageDown => self.page(true),
            KeyCode::PageUp => self.page(false),
            KeyCode::Home => {
                let v = self.view(self.screen);
                v.focus = 0;
                v.scroll = 0;
                v.follow = true;
            }
            KeyCode::End => {
                let v = self.view(self.screen);
                v.focus = count.saturating_sub(1);
                v.follow = true;
            }
            KeyCode::Esc => {
                if in_field
                    && matches!(act, Some(Act::Edit(Field::Filter)))
                    && !self.filter.is_empty()
                {
                    self.filter.set("");
                } else {
                    self.back();
                }
            }
            KeyCode::Enter => {
                if let Some(a) = act {
                    if enabled {
                        self.activate(a, false);
                    } else if !focused.map(|i| i.help.is_empty()).unwrap_or(true) {
                        self.status = Some((
                            "This option is not available; see the explanation.".into(),
                            Tone::Warn,
                        ));
                    }
                }
            }
            KeyCode::Char(' ') => {
                if let Some(a) = act
                    && enabled
                    && !matches!(a, Act::Edit(_))
                {
                    self.activate(a, false);
                }
            }
            KeyCode::Left | KeyCode::Right => {
                if let Some(a @ Act::Timeout) = act {
                    self.activate(a, key.code == KeyCode::Left);
                }
            }
            KeyCode::Char('r') if self.screen.refreshable() => self.refresh(),
            KeyCode::Char('/') if self.screen == Screen::Software => {
                if let Some(pos) = foc
                    .iter()
                    .position(|&i| items[i].act == Some(Act::Edit(Field::Filter)))
                {
                    let v = self.view(Screen::Software);
                    v.focus = pos;
                    v.follow = true;
                }
            }
            KeyCode::Char('d') if self.screen == Screen::Software => {
                if let Some(Act::Group(id)) = act {
                    self.choices.selection.reset(&id);
                }
            }
            KeyCode::Char('n') if !in_field && self.screen < Screen::Summary => {
                self.activate(Act::Next, false)
            }
            _ => {}
        }
    }

    fn refresh(&mut self) {
        if self.worker_busy() || self.probing {
            return;
        }
        self.probing = true;
        self.status = Some(("Reading hardware and disks again...".into(), Tone::Dim));
        self.worker.submit(Job::Probe(self.run_mode));
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Install | Screen::Done => {}
            Screen::Review => self.go(Screen::Summary),
            s if self.return_to_summary && s != Screen::Summary => self.go(Screen::Summary),
            s => {
                let mut p = s.prev();
                while p != Screen::Welcome && self.skipped(p) {
                    p = p.prev();
                }
                self.go(p);
            }
        }
    }

    /// Screens the guided sequence passes over because detection settled them. Each stays
    /// reachable from the summary.
    pub fn skipped(&self, s: Screen) -> bool {
        match s {
            Screen::Storage if self.run_mode == RunMode::FirstBoot => true,
            Screen::Storage
            | Screen::Locale
            | Screen::Desktop
            | Screen::Software
            | Screen::Appearance
            | Screen::Boot => self.problems(s).is_empty(),
            Screen::Network => {
                !self.choices.offline && self.net.as_ref().is_some_and(|n| n.online())
            }
            Screen::Hardware => {
                self.rec.nvidia.choices.len() == 1
                    && self.rec.limitations.is_empty()
                    && self.probe.problems.is_empty()
                    && self.hw_notes.is_empty()
            }
            _ => false,
        }
    }

    pub fn problems(&self, s: Screen) -> Vec<String> {
        let mut v = Vec::new();
        match s {
            Screen::Welcome => {
                if let Some(p) = self.probe.blocking_problem() {
                    v.push(p);
                }
            }
            Screen::Storage if self.run_mode == RunMode::FirstBoot => {}
            Screen::Storage => {
                if let Err(e) = storage::plan(&self.choices.storage, &self.probe, &Ids::preview()) {
                    v.push(format!("{e:#}"));
                }
                if let Some(e) = self.choices.storage.passphrase_error(self.root_is_luks()) {
                    v.push(e);
                }
            }
            Screen::Account => {
                let a = &self.choices.account;
                let existing = self.choices.source.is_existing();
                if let Some(e) = a.full_name_error() {
                    v.push(e);
                }
                if !(existing && a.user.is_empty() && a.password.is_empty()) {
                    if let Some(e) = a.user_error() {
                        v.push(e);
                    }
                    if let Some(e) = a.password_error() {
                        v.push(e);
                    }
                }
                if !existing && let Some(e) = a.hostname_error() {
                    v.push(e);
                }
            }
            Screen::Locale => {
                let l = &self.choices.locale;
                if !settings::valid_locale_name(&l.locale) {
                    v.push(format!("\"{}\" is not a valid locale name.", l.locale));
                }
                if !settings::valid_keymap_name(&l.console_keymap) {
                    v.push(format!(
                        "\"{}\" is not a valid console keymap.",
                        l.console_keymap
                    ));
                }
                if !settings::valid_xkb_name(&l.xkb_layout) || l.xkb_layout.is_empty() {
                    v.push(format!(
                        "\"{}\" is not a valid keyboard layout.",
                        l.xkb_layout
                    ));
                }
                if !self.lists.timezone_known(&l.timezone) {
                    v.push(format!("\"{}\" is not a known time zone.", l.timezone));
                }
            }
            Screen::Desktop => {
                let d = self.choices.selection.desktop(&self.catalog);
                if !d.supports(self.system()) {
                    v.push(format!("{} is not available on {}.", d.name, self.system()));
                }
            }
            Screen::Boot => {
                if let Some(e) = self.choices.source.error() {
                    v.push(e);
                }
                if self.choices.boot.autologin && self.choices.source.is_existing() {
                    v.push("Automatic login is part of the generated configuration; with your own flake, configure it there.".into());
                }
            }
            Screen::Summary => {
                for s in Screen::ALL.iter().copied().filter(|s| *s < Screen::Summary) {
                    for p in self.problems(s) {
                        v.push(format!("{}: {p}", s.title()));
                    }
                }
            }
            _ => {}
        }
        v
    }

    pub fn root_is_luks(&self) -> bool {
        self.choices.storage.mode == Mode::Recovery
            && self
                .choices
                .storage
                .root
                .as_deref()
                .and_then(|r| self.probe.storage.partition(r))
                .is_some_and(|(_, p)| p.fstype.as_deref() == Some("crypto_LUKS"))
    }

    fn next(&mut self) {
        let s = self.screen;
        let problems = self.problems(s);
        if !problems.is_empty() {
            self.message("Please check this page", problems.join("\n\n"), Tone::Warn);
            return;
        }
        if s == Screen::Summary {
            self.start_review();
            return;
        }
        if self.return_to_summary {
            self.go(Screen::Summary);
            return;
        }
        let mut n = s.next();
        while n < Screen::Summary && self.skipped(n) {
            self.visited.insert(n);
            n = n.next();
        }
        self.go(n);
    }

    fn start_review(&mut self) {
        let problems = self.problems(Screen::Summary);
        if !problems.is_empty() {
            self.message(
                "Some choices need attention",
                problems.join("\n\n"),
                Tone::Warn,
            );
            return;
        }
        if self.probing || self.worker_busy() {
            self.status = Some((
                "Please wait for the current task to finish.".into(),
                Tone::Warn,
            ));
            return;
        }
        self.busy = Some(Busy {
            title: "Preparing the installation plan".into(),
            lines: VecDeque::new(),
            cancellable: true,
        });
        self.worker.submit(Job::Preflight(Box::new(PreflightInput {
            catalog: Arc::clone(&self.catalog),
            probe: Arc::clone(&self.probe),
            rec: self.rec.clone(),
            choices: self.choices.clone(),
            dry_run: self.dry_run,
        })));
    }

    fn open_picker(&mut self, kind: PickKind) {
        let l = &self.choices.locale;
        let (title, entries, current, free, note): (&str, Vec<Entry>, String, bool, String) =
            match kind {
                PickKind::Locale => (
                    "Language and formats",
                    self.lists.locales.clone(),
                    l.locale.clone(),
                    true,
                    if self.lists.locales_complete {
                        String::new()
                    } else {
                        "The full list is not available here; you can type any locale name such as nl_NL.UTF-8.".into()
                    },
                ),
                PickKind::Keymap => (
                    "Console keyboard",
                    self.lists.keymaps.clone(),
                    l.console_keymap.clone(),
                    true,
                    String::new(),
                ),
                PickKind::XkbLayout => (
                    "Keyboard layout",
                    self.lists.xkb_layouts.clone(),
                    l.xkb_layout.clone(),
                    true,
                    String::new(),
                ),
                PickKind::XkbVariant => (
                    "Layout variant",
                    self.lists.variants_for(&l.xkb_layout),
                    l.xkb_variant.clone(),
                    true,
                    String::new(),
                ),
                PickKind::Timezone => (
                    "Time zone",
                    self.lists.timezones.clone(),
                    l.timezone.clone(),
                    false,
                    String::new(),
                ),
                PickKind::Machine => {
                    let platform = self.probe.platform.map(|p| p.id()).unwrap_or("");
                    let mut v = vec![Entry::new(
                        String::new(),
                        "No machine profile: standard drivers only",
                    )];
                    v.extend(
                        self.catalog
                            .machines
                            .iter()
                            .filter(|m| m.platform == platform)
                            .map(|m| Entry::new(m.id.clone(), m.name.clone())),
                    );
                    let cur = self
                        .choices
                        .hardware
                        .machine
                        .clone()
                        .unwrap_or_else(|| self.rec.machine.value.clone())
                        .unwrap_or_default();
                    ("Machine profile", v, cur, false, String::new())
                }
                PickKind::Scale => {
                    let mut v = vec![
                        Entry::new(
                            "auto",
                            match &self.rec.display.value {
                                Some((_, s)) => format!("Recommended ({s})"),
                                None => "Recommended (not set)".into(),
                            },
                        ),
                        Entry::new("none", "Do not set a scale"),
                    ];
                    v.extend(
                        SCALES.iter().map(|s| {
                            Entry::new(format!("{s}"), format!("{}%", (s * 100.0).round()))
                        }),
                    );
                    let cur = match self.choices.hardware.display_scale {
                        None => "auto".to_string(),
                        Some(None) => "none".to_string(),
                        Some(Some(s)) => format!("{s}"),
                    };
                    ("Built-in display scale", v, cur, false, String::new())
                }
                PickKind::Palette => {
                    let Some(pals) = &self.palettes else {
                        return;
                    };
                    let mode = self.choices.selection.effective_mode();
                    let v = pals
                        .palettes
                        .iter()
                        .map(|p| {
                            let mut e =
                                Entry::new(p.id.clone(), format!("{}  ({})", p.name, p.kind()));
                            e.swatch = p.variant(mode).colors.to_vec();
                            e
                        })
                        .collect();
                    let cur = self
                        .choices
                        .selection
                        .palette
                        .clone()
                        .unwrap_or_else(|| pals.default_palette.clone());
                    (
                        "Palette",
                        v,
                        cur,
                        false,
                        format!(
                            "{} palettes. Type to filter by name, family or dark/light.",
                            pals.palettes.len()
                        ),
                    )
                }
                PickKind::Accent => {
                    let Some(pals) = &self.palettes else {
                        return;
                    };
                    let variant = self.current_variant();
                    let mut v = Vec::new();
                    if let Some(var) = variant {
                        let mut e = Entry::new(PALETTE_ACCENT, "The palette's own accent");
                        e.swatch = vec![var.accent];
                        v.push(e);
                    }
                    v.extend(pals.accents.iter().map(|a| {
                        let mut e = Entry::new(a.id.clone(), a.name.clone());
                        e.swatch = vec![a.color];
                        e
                    }));
                    let cur = self
                        .choices
                        .selection
                        .accent
                        .clone()
                        .unwrap_or_else(|| pals.default_accent.clone());
                    (
                        "Accent colour",
                        v,
                        cur,
                        true,
                        "Or type any colour as #rrggbb.".into(),
                    )
                }
            };
        let sel = entries.iter().position(|e| e.value == current).unwrap_or(0);
        self.overlay = Some(Overlay::Picker(Picker {
            kind,
            title: title.into(),
            entries,
            filter: TextInput::default(),
            sel,
            scroll: sel.saturating_sub(3),
            free,
            note,
        }));
    }

    fn apply_pick(&mut self, kind: PickKind, value: String) -> Result<(), String> {
        let l = &mut self.choices.locale;
        match kind {
            PickKind::Locale => {
                if !settings::valid_locale_name(&value) || !self.lists.locale_known(&value) {
                    return Err(format!("\"{value}\" is not a locale this system knows."));
                }
                l.locale = value;
            }
            PickKind::Keymap => {
                if !settings::valid_keymap_name(&value) {
                    return Err(format!("\"{value}\" is not a valid keymap name."));
                }
                l.console_keymap = value;
                l.console_keymap_explicit = true;
            }
            PickKind::XkbLayout => {
                if value.is_empty()
                    || !settings::valid_xkb_name(&value)
                    || !self.lists.xkb_known(&value)
                {
                    return Err(format!("\"{value}\" is not a known keyboard layout."));
                }
                if l.xkb_layout != value {
                    l.xkb_variant.clear();
                }
                if !l.console_keymap_explicit && self.lists.keymap_known(&value) {
                    l.console_keymap = value.clone();
                }
                l.xkb_layout = value;
            }
            PickKind::XkbVariant => {
                if !settings::valid_xkb_name(&value) {
                    return Err(format!("\"{value}\" is not a valid variant name."));
                }
                l.xkb_variant = value;
            }
            PickKind::Timezone => {
                if !self.lists.timezone_known(&value) {
                    return Err(format!("\"{value}\" is not a known time zone."));
                }
                l.timezone = value;
            }
            PickKind::Machine => {
                let m = if value.is_empty() { None } else { Some(value) };
                self.choices.hardware.machine = (m != self.rec.machine.value).then_some(m);
            }
            PickKind::Palette => {
                let pals = self.palettes.as_ref().ok_or("No palettes are available.")?;
                let p = pals
                    .palette(&value)
                    .ok_or_else(|| format!("\"{value}\" is not a known palette."))?;
                let sel = &mut self.choices.selection;
                if let Some(m) = p.only_mode()
                    && sel.effective_mode() != m
                {
                    sel.mode = Some(m);
                    self.status = Some((
                        format!(
                            "{} is a {} palette; the mode is now {}.",
                            p.name,
                            m.id(),
                            m.id()
                        ),
                        Tone::Dim,
                    ));
                }
                sel.palette = (value != pals.default_palette).then_some(value);
            }
            PickKind::Accent => {
                let pals = self.palettes.as_ref().ok_or("No palettes are available.")?;
                let value = value.trim().to_lowercase();
                if value != PALETTE_ACCENT
                    && pals.accent(&value).is_none()
                    && palettes::parse_hex(&value).is_none()
                {
                    return Err(format!(
                        "\"{value}\" is not an accent name or a #rrggbb colour."
                    ));
                }
                self.choices.selection.accent = (value != pals.default_accent).then_some(value);
            }
            PickKind::Scale => {
                self.choices.hardware.display_scale = match value.as_str() {
                    "auto" => None,
                    "none" => Some(None),
                    v => Some(Some(
                        v.parse::<f64>()
                            .map_err(|_| format!("\"{v}\" is not a scale"))?,
                    )),
                };
            }
        }
        Ok(())
    }

    fn activate(&mut self, act: Act, reverse: bool) {
        match act {
            Act::Next => self.next(),
            Act::Back => self.back(),
            Act::Shell => self.request = Some(Request::Shell),
            Act::TextSize(size) => match self.vt.clone() {
                Some(tty) => match console::set_size(&tty, size) {
                    Ok(()) => {
                        self.text_size = Some(size);
                        self.log.line(&format!("console font set to {}", size.font()));
                    }
                    Err(e) => self.message("Text size", format!("{e:#}"), Tone::Warn),
                },
                None => self.message(
                    "Text size",
                    "The text size can only be changed on the computer's own console. In a terminal window or over SSH, use the terminal's zoom instead.",
                    Tone::Normal,
                ),
            },
            Act::NetConfigure => self.request = Some(Request::Nmtui),
            Act::Refresh => self.refresh(),
            Act::Offline(o) => {
                if o && !self.catalog.release.lock_seed_complete() {
                    self.message(
                        "Offline installation is not available",
                        "This installer image does not carry the pinned inputs of a published Rot release, so it cannot install without a network.",
                        Tone::Warn,
                    );
                } else {
                    self.choices.offline = o;
                }
            }
            Act::Laptop => {
                let r = self.rec.laptop.value;
                let hw = &mut self.choices.hardware;
                hw.laptop = (!hw.laptop.unwrap_or(r) != r).then_some(!r);
            }
            Act::Bluetooth => {
                let r = self.rec.bluetooth.value;
                let hw = &mut self.choices.hardware;
                hw.bluetooth = (!hw.bluetooth.unwrap_or(r) != r).then_some(!r);
            }
            Act::Nvidia(n) => {
                self.choices.hardware.nvidia = (n != self.rec.nvidia.pick.value).then_some(n);
            }
            Act::HwReset => {
                self.choices.hardware = hardware::HardwareChoices::default();
                self.hw_notes.clear();
                self.status = Some(("Hardware choices follow the recommendations again.".into(), Tone::Dim));
            }
            Act::StorageMode(m) => {
                let st = &mut self.choices.storage;
                let sug = &self.rec.storage;
                if st.mode != m {
                    st.mode = m;
                    if m == Mode::Alongside && st.space.is_none() {
                        st.space = sug.space.value.clone();
                        st.size.set(sug.size.value.clone());
                    }
                    st.root = (m == sug.mode.value).then(|| sug.root.value.clone()).flatten();
                    st.esp = matches!(m, Mode::Prepared | Mode::Recovery)
                        .then(|| sug.esp.value.clone())
                        .flatten();
                }
            }
            Act::Disk(d) => self.choices.storage.disk = Some(d),
            Act::Esp(e) => self.choices.storage.esp = Some(e),
            Act::Root(r) => self.choices.storage.root = Some(r),
            Act::Region(start) => self.choices.storage.region = Some(start),
            Act::Space(id) => {
                let spaces = alongside::spaces(&self.probe);
                if let Some(sp) = spaces.spaces.iter().find(|x| x.id == id) {
                    let st = &mut self.choices.storage;
                    if st.space.as_deref() != Some(id.as_str()) {
                        st.size.set(alongside::gib_text(sp.default));
                    }
                    st.space = Some(id);
                }
            }
            Act::FormatEsp => self.choices.storage.format_esp = !self.choices.storage.format_esp,
            Act::Encrypt => self.choices.storage.encrypt = !self.choices.storage.encrypt,
            Act::Edit(_) => self.move_focus(1, focusables(&self.items(self.screen)).len()),
            Act::Pick(k) => self.open_picker(k),
            Act::Desktop(id) => {
                let before: Vec<String> =
                    self.choices.selection.conflicts(&self.catalog, self.system(), &self.probe.hardware_keys());
                self.choices.selection.desktop = id;
                let after =
                    self.choices.selection.conflicts(&self.catalog, self.system(), &self.probe.hardware_keys());
                let new: Vec<String> = after.into_iter().filter(|c| !before.contains(c)).collect();
                if !new.is_empty() {
                    self.message("Some of your choices do not apply to this desktop", new.join("\n\n"), Tone::Warn);
                }
            }
            Act::Group(id) => {
                let detected = self.probe.hardware_keys();
                let desktop = self.choices.selection.desktop(&self.catalog);
                if let Some(g) = self.catalog.group(&id) {
                    let view = self.choices.selection.group_view(g, desktop, self.system(), &detected);
                    if view.toggleable() {
                        let mut sel = self.choices.selection.clone();
                        sel.toggle(&view);
                        self.choices.selection = sel;
                    } else if let Some(o) = view.origin(desktop) {
                        self.status = Some((o.line(), Tone::Warn));
                    } else if let Some(r) = view.unavailable() {
                        self.status = Some((r.to_string(), Tone::Warn));
                    }
                }
            }
            Act::Theme(id) => {
                let d = self.choices.selection.desktop(&self.catalog);
                self.choices.selection.theme = if id == d.default_theme { None } else { Some(id) };
            }
            Act::ThemeMode(m) => {
                let sel = &mut self.choices.selection;
                sel.mode = Some(m);
                if let (Some(pals), Some(id)) = (&self.palettes, &sel.palette)
                    && pals.palette(id).is_some_and(|p| !p.has(m))
                {
                    sel.palette = None;
                    self.status = Some((
                        "That palette has no such variant; the default palette is used.".into(),
                        Tone::Warn,
                    ));
                }
            }
            Act::Timeout => {
                let shared = self.choices.storage.mode == Mode::Alongside;
                let b = &mut self.choices.boot;
                let i = TIMEOUTS
                    .iter()
                    .position(|t| *t == b.timeout(shared))
                    .unwrap_or(2);
                let n = TIMEOUTS.len();
                b.timeout = TIMEOUTS[if reverse { (i + n - 1) % n } else { (i + 1) % n }];
                b.timeout_explicit = true;
            }
            Act::Splash => {
                let b = &mut self.choices.boot;
                b.splash = Some(!b.splash());
            }
            Act::Autologin => self.choices.boot.autologin = !self.choices.boot.autologin,
            Act::Source(existing) => {
                if existing && !self.choices.source.is_existing() {
                    self.choices.source = ConfigSource::Existing {
                        flake: TextInput::new(if self.choices.storage.mode == Mode::Recovery {
                            "/mnt/etc/nixos"
                        } else {
                            ""
                        }),
                        attr: TextInput::new(self.choices.account.hostname.trimmed()),
                    };
                    self.choices.boot.autologin = false;
                } else if !existing {
                    self.choices.source = ConfigSource::Generated;
                }
            }
            Act::Jump(s) => {
                self.return_to_summary = true;
                self.screen = s;
                self.visited.insert(s);
                let v = self.view(s);
                v.follow = true;
            }
            Act::StartReview => self.start_review(),
            Act::Ack(i) => {
                if let Some(a) = self.acks.get_mut(i) {
                    *a = !*a;
                }
            }
            Act::Install => self.confirm_install(),
            Act::FinishDryRun => self.quit = true,
            Act::RetryDeploy => self.start_install(true),
            Act::ApplyLater => self.start_later(),
            Act::LeaveFailed => {
                let formatted = self.install.failure.as_ref().is_some_and(|f| f.formatted);
                let mut body = vec![(
                    "The target is unmounted and the encrypted volume closed; you return to the summary and disks are read again.".to_string(),
                    Tone::Normal,
                )];
                if formatted {
                    body.push((
                        "This attempt already wrote partitions or file systems. To keep them and only install again, choose Retry deploy instead, or later choose Recovery on the storage page.".into(),
                        Tone::Warn,
                    ));
                }
                self.overlay = Some(Overlay::Confirm(Confirm {
                    title: "Leave this installation attempt?".into(),
                    body,
                    typed: None,
                    yes: "Unmount and go back".into(),
                    no: "Stay".into(),
                    action: ConfirmAction::LeaveFailed,
                }));
            }
            Act::Reboot => {
                self.overlay = Some(Overlay::Confirm(Confirm {
                    title: "Restart now?".into(),
                    body: vec![(
                        "Remove the installation medium when the computer restarts, so it starts the installed system.".into(),
                        Tone::Normal,
                    )],
                    typed: None,
                    yes: "Restart".into(),
                    no: "Cancel".into(),
                    action: ConfirmAction::Reboot,
                }));
            }
            Act::Exit => self.quit = true,
        }
    }

    fn confirm_install(&mut self) {
        if self.preflight.is_none() {
            return;
        }
        if self.dry_run {
            self.message(
                "Dry run",
                "This is a dry run: nothing is written. Quit with q.",
                Tone::Normal,
            );
            return;
        }
        if self.acks.iter().any(|a| !a) {
            self.message(
                "Please confirm the notes",
                "Tick each statement under \"Please confirm\" (Space or Enter) before installing.",
                Tone::Warn,
            );
            return;
        }
        let Some(pre) = &self.preflight else {
            return;
        };
        let Some(plan) = &pre.plan else {
            let body = vec![(
                if pre.apply {
                    "The settings are written to /etc/nixos and this system switches to them now."
                } else {
                    "The settings are written to /etc/nixos and your account is created; this system keeps its current configuration until `rot apply`."
                }
                .to_string(),
                Tone::Normal,
            )];
            self.overlay = Some(Overlay::Confirm(Confirm {
                title: "Set up Rot?".into(),
                body,
                typed: None,
                yes: "Set up".into(),
                no: "Back".into(),
                action: ConfirmAction::Install,
            }));
            return;
        };
        let mut body: Vec<(String, Tone)> = Vec::new();
        if plan.destructive() {
            body.push(("These steps cannot be undone:".into(), Tone::Bad));
            for op in storage::operations(plan) {
                body.push((format!("{} {op}", self.th.bullet()), Tone::Normal));
            }
            body.push(("Disks:".into(), Tone::Normal));
            for d in &plan.disks {
                for l in d.lines() {
                    body.push((format!("  {l}"), Tone::Normal));
                }
            }
        } else {
            body.push((
                "Nothing will be formatted. The existing installation is mounted and the system is installed into it again."
                    .into(),
                Tone::Normal,
            ));
        }
        let typed = plan.confirm.clone().map(|t| (t, TextInput::default()));
        self.overlay = Some(Overlay::Confirm(Confirm {
            title: if plan.destructive() {
                "Write to disk and install?".into()
            } else {
                "Install?".into()
            },
            body,
            typed,
            yes: "Install".into(),
            no: "Back".into(),
            action: ConfirmAction::Install,
        }));
    }

    fn start_later(&mut self) {
        if let Some(pre) = &mut self.preflight {
            pre.apply = false;
        }
        self.start_job(false, true);
    }

    fn start_install(&mut self, retry: bool) {
        self.start_job(retry, false);
    }

    fn start_job(&mut self, retry: bool, later: bool) {
        let Some(pre) = self.preflight.clone() else {
            return;
        };
        let a = &self.choices.account;
        let user = a.user.trimmed().to_string();
        let job = InstallJob {
            pre,
            full_name: a.full_name.trimmed().to_string(),
            later,
            user: if a.password.is_empty() {
                String::new()
            } else {
                user
            },
            password: a.password.secret.clone(),
            passphrase: self.choices.storage.passphrase.secret.clone(),
            offline: self.choices.offline,
            retry,
        };
        let steps = steps_for(&job);
        let log = std::mem::take(&mut self.install.log);
        self.install = InstallView {
            steps: steps
                .into_iter()
                .map(|s| (s, StepStatus::Pending))
                .collect(),
            log: if retry || later { log } else { VecDeque::new() },
            running: true,
            ..InstallView::default()
        };
        self.go(Screen::Install);
        self.worker.submit(Job::Install(Box::new(job)));
    }

    fn overlay_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(ov) = self.overlay.take() else {
            return;
        };
        match ov {
            Overlay::Help | Overlay::Message(_) => {
                if !matches!(
                    key.code,
                    KeyCode::Esc
                        | KeyCode::Enter
                        | KeyCode::Char('q')
                        | KeyCode::Char(' ')
                        | KeyCode::F(1)
                        | KeyCode::Char('?')
                ) {
                    self.overlay = Some(ov);
                }
            }
            Overlay::Picker(mut p) => {
                let matches = p.matches();
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        let value = match matches.get(p.sel) {
                            Some(&i) => p.entries[i].value.clone(),
                            None if p.free && !p.filter.is_empty() => {
                                p.filter.trimmed().to_string()
                            }
                            None => {
                                self.overlay = Some(Overlay::Picker(p));
                                return;
                            }
                        };
                        let kind = p.kind;
                        if let Err(e) = self.apply_pick(kind, value) {
                            p.note = e;
                            self.overlay = Some(Overlay::Picker(p));
                        }
                        return;
                    }
                    KeyCode::Up => p.sel = p.sel.saturating_sub(1),
                    KeyCode::Down => {
                        if p.sel + 1 < matches.len() {
                            p.sel += 1;
                        }
                    }
                    KeyCode::PageUp => p.sel = p.sel.saturating_sub(10),
                    KeyCode::PageDown => p.sel = (p.sel + 10).min(matches.len().saturating_sub(1)),
                    KeyCode::Tab if p.free && !p.filter.is_empty() => {
                        let v = p.filter.trimmed().to_string();
                        let kind = p.kind;
                        if let Err(e) = self.apply_pick(kind, v) {
                            p.note = e;
                            self.overlay = Some(Overlay::Picker(p));
                        }
                        return;
                    }
                    _ => {
                        if p.filter.handle(&key) {
                            p.sel = 0;
                            p.scroll = 0;
                        }
                    }
                }
                self.overlay = Some(Overlay::Picker(p));
            }
            Overlay::Confirm(mut c) => {
                let typed_ok = c
                    .typed
                    .as_ref()
                    .is_none_or(|(want, got)| got.as_str() == want.as_str());
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Char('n') if c.typed.is_none() && !ctrl => return,
                    KeyCode::Enter if typed_ok => {
                        self.confirmed(c.action);
                        return;
                    }
                    KeyCode::Char('y') if c.typed.is_none() && !ctrl => {
                        self.confirmed(c.action);
                        return;
                    }
                    _ => {
                        if let Some((_, t)) = &mut c.typed {
                            t.handle(&key);
                        }
                    }
                }
                self.overlay = Some(Overlay::Confirm(c));
            }
        }
    }

    fn confirmed(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::Quit => {
                if self.install.running || self.busy.is_some() {
                    self.worker.cancel.cancel();
                    self.install.cancel_requested = true;
                    self.quit_after_worker = true;
                    self.status = Some((
                        "Stopping at the next safe point, then quitting...".into(),
                        Tone::Warn,
                    ));
                } else {
                    self.quit = true;
                }
            }
            ConfirmAction::Install => self.start_install(false),
            ConfirmAction::CancelInstall => {
                self.install.cancel_requested = true;
                self.worker.cancel.cancel();
            }
            ConfirmAction::Reboot => {
                self.busy = Some(Busy {
                    title: "Restarting".into(),
                    lines: VecDeque::new(),
                    cancellable: false,
                });
                self.worker.submit(Job::Reboot);
            }
            ConfirmAction::LeaveFailed => {
                self.busy = Some(Busy {
                    title: "Unmounting the target".into(),
                    lines: VecDeque::new(),
                    cancellable: false,
                });
                self.worker.submit(Job::Release);
            }
        }
    }

    pub fn failure_buttons(&self) -> Vec<(String, Act)> {
        let Some(f) = &self.install.failure else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if self.run_mode == RunMode::FirstBoot {
            if f.step == Step::Deploy {
                v.push((
                    "Keep the current system for now".to_string(),
                    Act::ApplyLater,
                ));
            }
            v.push(("Try again".to_string(), Act::RetryDeploy));
            v.push(("Open a shell".to_string(), Act::Shell));
            return v;
        }
        if f.step.deploy_phase() || (matches!(f.step, Step::Mount | Step::Encrypt) && f.formatted) {
            v.push(("Retry deploy (no formatting)".to_string(), Act::RetryDeploy));
        }
        v.push(("Open a shell".to_string(), Act::Shell));
        v.push(("Back".to_string(), Act::LeaveFailed));
        v
    }

    fn install_key(&mut self, key: KeyEvent) {
        let page = self.install.log_height.saturating_sub(2).max(1);
        let max_back = self.install.wrapped.saturating_sub(self.install.log_height);
        match key.code {
            KeyCode::Up => self.install.back = (self.install.back + 1).min(max_back),
            KeyCode::Down => self.install.back = self.install.back.saturating_sub(1),
            KeyCode::PageUp => self.install.back = (self.install.back + page).min(max_back),
            KeyCode::PageDown => self.install.back = self.install.back.saturating_sub(page),
            KeyCode::Home => self.install.back = max_back,
            KeyCode::End => self.install.back = 0,
            _ => {}
        }
        if self.install.running {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('c'))
                && !self.install.cancel_requested
            {
                self.overlay = Some(Overlay::Confirm(Confirm {
                    title: "Stop the installation?".into(),
                    body: vec![
                        ("The installation stops at the next safe point. Partitioning and formatting commands that already started are allowed to finish; a running system build is stopped.".into(), Tone::Normal),
                        ("The target disk is left partly installed. You can retry the deployment without formatting afterwards.".into(), Tone::Warn),
                    ],
                    typed: None,
                    yes: "Stop".into(),
                    no: "Continue".into(),
                    action: ConfirmAction::CancelInstall,
                }));
            }
            return;
        }
        let buttons = self.failure_buttons();
        if buttons.is_empty() {
            return;
        }
        let n = buttons.len();
        match key.code {
            KeyCode::Tab | KeyCode::Right => self.install.button = (self.install.button + 1) % n,
            KeyCode::BackTab | KeyCode::Left => {
                self.install.button = (self.install.button + n - 1) % n
            }
            KeyCode::Enter => {
                let a = buttons[self.install.button.min(n - 1)].1.clone();
                self.activate(a, false);
            }
            KeyCode::Char('q') => self.ask_quit(),
            _ => {}
        }
    }

    pub fn intro(&self, s: Screen) -> &'static str {
        match s {
            Screen::Welcome => {
                "Nothing is written to any disk until you confirm on the review page. ? shows the keys; F2 opens a shell."
            }
            Screen::Network => {
                "Needed to download what is not on this installer. Wired connections work automatically; use Configure for Wi-Fi."
            }
            Screen::Hardware => {
                "Settings derived from the detected hardware. Each one says why; you can change any of them."
            }
            Screen::Storage => {
                "Where Rot is installed. The plan at the bottom lists every change; nothing is written before the review."
            }
            Screen::Account => "Your user account. It can administer the system with sudo.",
            Screen::Locale => "Press Enter on a setting to search its list.",
            Screen::Desktop => {
                "The desktop decides the session, the login screen and the included applications."
            }
            Screen::Software => {
                "Defaults follow the desktop and the detected hardware. Space toggles, / filters, d restores a group's default."
            }
            Screen::Appearance => "Theme and colour mode for the desktop and its applications.",
            Screen::Boot => "Boot menu, splash, login, and where the configuration comes from.",
            Screen::Summary => {
                "Every choice and where it came from. Enter on a line changes it and returns here."
            }
            Screen::Review => "The exact plan. Nothing has been written yet.",
            Screen::Install => "Every command is shown here and kept in the log file.",
            Screen::Done if self.run_mode == RunMode::FirstBoot => "Rot is set up.",
            Screen::Done => "Rot is installed.",
        }
    }

    /// The palette variant the appearance page shows.
    pub fn current_variant(&self) -> Option<&palettes::Variant> {
        let pals = self.palettes.as_ref()?;
        let sel = &self.choices.selection;
        let id = sel.palette.as_deref().unwrap_or(&pals.default_palette);
        pals.palette(id).map(|p| p.variant(sel.effective_mode()))
    }
}
