use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use rot_core::config::{Diagnostic, LayerTexts, Loaded};
use rot_desktop::abus;
use rot_desktop::session::{self, SessionEvent};
use rot_ui::standard::Component;
use rot_ui::{
    App, Event, Host, KeyPress, Message, MultiApp, SurfaceId, Tokens, Ui, Waker, WindowSize,
    WindowSpec,
};
use serde::{Deserialize, Serialize};

use rot_vault::fdo::Root;

use crate::app::Secrets;
use crate::config::Config;
use crate::service::approve::{self, Approver};
use crate::service::{self, Ask, Event as Change, Hub, ServiceError};
use crate::worker::{Msg, Req, Worker};

const CONTROL: &str = "control.sock";
const MAX_LINE: u64 = 16 << 10;
const IDLE_TICK: Duration = Duration::from_secs(15);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONTROL_CLIENTS: usize = 8;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Show {
    pub page: Option<String>,
    pub vault: Option<PathBuf>,
    pub preferences: Option<Option<String>>,
}

pub enum Call {
    Show(Show),
    CloseWindow,
    Tick,
    Session(SessionEvent),
}

fn control_path() -> Result<PathBuf, ServiceError> {
    Ok(service::runtime_dir()?.join(CONTROL))
}

pub fn running() -> bool {
    control_path().is_ok_and(|p| UnixStream::connect(p).is_ok())
}

pub fn forward(show: &Show) -> bool {
    let Ok(path) = control_path() else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(CONTROL_TIMEOUT));
    let Ok(line) = serde_json::to_string(show) else {
        return false;
    };
    if writeln!(stream, "{line}").is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(stream.take(MAX_LINE))
        .read_line(&mut reply)
        .is_ok_and(|_| reply.trim() == "ok")
}

fn answer(stream: &UnixStream, waker: &Waker) {
    let _ = stream.set_read_timeout(Some(CONTROL_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONTROL_TIMEOUT));
    let mut line = String::new();
    let read = BufReader::new(stream.take(MAX_LINE)).read_line(&mut line);
    let sent = read
        .ok()
        .and_then(|_| serde_json::from_str::<Show>(&line).ok())
        .is_some_and(|show| waker.send(Call::Show(show)));
    let reply = if sent { "ok" } else { "error" };
    let mut out = stream;
    let _ = writeln!(out, "{reply}");
}

fn serve_control(waker: Waker) -> Result<(), ServiceError> {
    let path = control_path()?;
    rot_sys::ipc::Listener::bind(&path)
        .map_err(|e| ServiceError::Socket(path, e))?
        .serve("secrets-control", MAX_CONTROL_CLIENTS, move |stream, _| {
            answer(&stream, &waker);
        })
        .map_err(ServiceError::Thread)
}

fn watch_session(waker: &Waker) {
    let waker = waker.clone();
    let spawned = std::thread::Builder::new()
        .name("secrets-session".into())
        .spawn(move || {
            async_io::block_on(abus::supervise_bus(
                "rot-secrets",
                "login session",
                true,
                Ok,
                |_| true,
                move |conn| {
                    let waker = waker.clone();
                    async move {
                        let mut events = session::events(&conn).await.map_err(|e| e.to_string())?;
                        while let Some(event) = events.next().await {
                            if !waker.send(Call::Session(event)) {
                                return Ok(());
                            }
                        }
                        Err("the login session signal stream ended".to_string())
                    }
                },
            ));
        });
    drop(spawned);
}

pub struct Resident {
    config: Config,
    component: Component,
    tokens: Tokens,
    problems: Vec<Diagnostic>,
    hub: Hub,
    events: Option<async_channel::Receiver<Change>>,
    worker: Option<Worker>,
    agent: Option<service::agent::Handle>,
    browser: Option<service::browser::Handle>,
    waker: Option<Waker>,
    approvals: approve::Dialogs,
    network: service::nm_prompt::Prompts,
    window: Option<(SurfaceId, Secrets)>,
    first: Option<Show>,
    open: bool,
    activity: Instant,
    prompting: bool,
}

impl Resident {
    pub fn new(
        loaded: Loaded<Config>,
        component: Component,
        tokens: Tokens,
        first: Option<Show>,
    ) -> Resident {
        let (hub, events) = Hub::new();
        Resident {
            config: loaded.value,
            component,
            tokens,
            problems: loaded.problems,
            hub,
            events: Some(events),
            worker: None,
            agent: None,
            browser: None,
            waker: None,
            approvals: approve::Dialogs::new(),
            network: service::nm_prompt::Prompts::default(),
            window: None,
            first,
            open: false,
            activity: Instant::now(),
            prompting: false,
        }
    }

    fn policy(&self) -> service::agent::Policy {
        service::agent::Policy {
            every_key: self.config.ssh.approve != "confirmed",
            remember: Duration::from_secs(u64::from(self.config.ssh.remember_minutes) * 60),
        }
    }

    fn root(&self) -> Root {
        Root::parse(&self.config.service.folder).unwrap_or_else(|| {
            eprintln!(
                "rot-secrets: service.folder is empty; apps are served the {} folder, never the whole vault",
                rot_vault::fdo::DEFAULT_FOLDER
            );
            Root::default()
        })
    }

    fn app(&mut self, host: &mut Host<'_>, act: impl FnOnce(&mut Secrets, &mut Ui)) {
        if let Some((id, app)) = &mut self.window
            && let Some(ui) = host.ui(*id)
        {
            act(app, ui);
        }
    }

    fn show(&mut self, host: &mut Host<'_>, show: Show) {
        if self.window.is_some() {
            self.app(host, |app, ui| app.show(ui, &show));
            return;
        }
        let (Some(worker), Some(waker)) = (self.worker.clone(), self.waker.clone()) else {
            return;
        };
        let mut value = self.config.clone();
        if let Some(page) = &show.page {
            value.view.start_page.clone_from(page);
        }
        let loaded = Loaded {
            value,
            problems: std::mem::take(&mut self.problems),
        };
        let mut ui = Ui::new(&self.tokens);
        let mut app = Secrets::build(
            &mut ui,
            loaded,
            self.component.clone(),
            show.preferences,
            show.vault,
            worker,
        );
        let spec = WindowSpec::sized(&ui, "Secrets", "org.rot.Secrets", WindowSize::Wide);
        match host.open(spec, None, ui) {
            Ok(id) => {
                if let Some(ui) = host.ui(id) {
                    app.start(ui, waker);
                }
                self.window = Some((id, app));
            }
            Err(e) => eprintln!("rot-secrets: cannot open the window: {e:#}"),
        }
    }

    fn closed(&mut self) {
        self.window = None;
        if self.prompting && !self.open {
            self.hub.send(Change::Dismissed);
        }
        self.prompting = false;
        self.activity = Instant::now();
    }

    fn lock(&mut self, host: &mut Host<'_>, why: &str, forget: bool) {
        if !self.open && !forget {
            return;
        }
        if self.window.is_some() && self.open {
            self.app(host, |app, ui| app.lock_now(ui, why, forget));
        } else if let Some(w) = &self.worker {
            w.send(Req::Lock { forget });
        }
    }

    fn tick(&mut self, host: &mut Host<'_>) {
        let minutes = u64::from(self.config.lock.idle_minutes);
        if minutes > 0 && self.activity.elapsed() >= Duration::from_secs(minutes * 60) {
            self.lock(host, "Locked after being idle.", false);
        }
        if let Some(w) = &self.waker {
            w.send_after(IDLE_TICK, Call::Tick);
        }
    }

    fn session_event(&mut self, host: &mut Host<'_>, event: SessionEvent) {
        let lock = &self.config.lock;
        match event {
            SessionEvent::Sleep(true) => {
                if let Some(w) = &self.worker {
                    w.send(Req::ForgetQuick);
                }
                if lock.on_suspend {
                    self.lock(host, "Locked before sleep.", true);
                }
            }
            SessionEvent::Lock | SessionEvent::LockedHint(true) => {
                if lock.on_screen_lock && self.open {
                    self.lock(host, "Locked with the screen.", false);
                }
            }
            SessionEvent::Sleep(false) | SessionEvent::Unlock | SessionEvent::LockedHint(false) => {
            }
        }
    }

    fn call(&mut self, host: &mut Host<'_>, call: Call) {
        match call {
            Call::Show(show) => self.show(host, show),
            Call::CloseWindow => {
                if let Some((id, _)) = self.window {
                    host.close(id);
                    self.closed();
                }
            }
            Call::Tick => self.tick(host),
            Call::Session(e) => self.session_event(host, e),
        }
    }

    fn worker_msg(&mut self, host: &mut Host<'_>, msg: Msg) {
        match &msg {
            Msg::Opened { .. } => {
                self.open = true;
                self.prompting = false;
                self.activity = Instant::now();
            }
            Msg::Locked => {
                self.open = false;
                if let Some(a) = &self.agent {
                    a.forget();
                }
                if let Some(b) = &self.browser {
                    b.forget();
                }
            }
            _ => {}
        }
        self.app(host, |app, ui| app.message(ui, Box::new(msg)));
    }
}

impl MultiApp for Resident {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        let keys = rot_vault::agent::Agent::default();
        let approver = Approver::new(waker.clone());
        match service::agent::start(keys.clone(), approver.clone(), self.policy()) {
            Ok(handle) => self.agent = Some(handle),
            Err(e) => eprintln!("rot-secrets: {e}"),
        }
        let worker = match Worker::start(waker.clone(), self.hub.clone(), keys) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("rot-secrets: {e}");
                host.quit();
                return;
            }
        };
        if let Err(e) = serve_control(waker.clone()) {
            eprintln!("rot-secrets: {e}");
        }
        if let Some(events) = self.events.take() {
            service::dbus::start(
                worker.clone(),
                waker.clone(),
                events,
                service::dbus::Options {
                    root: self.root(),
                    unlock_on_search: self.config.service.unlock_on_search,
                },
            );
        }
        match service::browser::start(worker.clone(), waker.clone(), approver) {
            Ok(handle) => self.browser = Some(handle),
            Err(e) => eprintln!("rot-secrets: {e}"),
        }
        service::nm_agent::start(worker.clone(), waker.clone());
        watch_session(&waker);
        waker.send_after(IDLE_TICK, Call::Tick);
        self.worker = Some(worker);
        self.waker = Some(waker);
        if let Some(show) = self.first.take() {
            self.show(host, show);
        }
    }

    fn key(&mut self, host: &mut Host<'_>, surface: SurfaceId, k: &KeyPress) -> bool {
        if self.network.owns(surface) {
            self.network.key(host, &self.tokens, k);
            return true;
        }
        if self.approvals.owns(surface) {
            if let Some(waker) = &self.waker {
                let cx = approve::Context {
                    tokens: &self.tokens,
                    waker,
                };
                self.approvals.key(host, &cx, k);
            }
            return true;
        }
        self.activity = Instant::now();
        match &mut self.window {
            Some((id, app)) if *id == surface => host.ui(surface).is_some_and(|ui| app.key(ui, k)),
            _ => false,
        }
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        if self.approvals.owns(surface) {
            if let Some(waker) = &self.waker {
                let cx = approve::Context {
                    tokens: &self.tokens,
                    waker,
                };
                self.approvals.event(host, &cx, &e);
            }
            return;
        }
        if self.network.owns(surface) {
            self.network.event(host, &self.tokens, &e);
            return;
        }
        self.activity = Instant::now();
        if let Some((id, app)) = &mut self.window
            && *id == surface
            && let Some(ui) = host.ui(surface)
        {
            app.event(ui, e);
        }
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        let msg = match msg.downcast::<Call>() {
            Ok(c) => return self.call(host, *c),
            Err(m) => m,
        };
        let msg = match msg.downcast::<approve::Request>() {
            Ok(request) => {
                if let Some(waker) = &self.waker {
                    let cx = approve::Context {
                        tokens: &self.tokens,
                        waker,
                    };
                    self.approvals.push(host, &cx, *request);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<service::nm_prompt::Request>() {
            Ok(request) => {
                self.network.push(host, &self.tokens, *request);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<service::nm_prompt::Close>() {
            Ok(close) => {
                self.network.close(host, &self.tokens, close.0);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<approve::Tick>() {
            Ok(t) => {
                if let Some(waker) = &self.waker {
                    let cx = approve::Context {
                        tokens: &self.tokens,
                        waker,
                    };
                    self.approvals.tick(host, &cx, &t);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Ask>() {
            Ok(a) => {
                match *a {
                    Ask::Unlock => {
                        self.prompting = true;
                        self.show(
                            host,
                            Show {
                                page: Some("vault".into()),
                                ..Show::default()
                            },
                        );
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Msg>() {
            Ok(m) => return self.worker_msg(host, *m),
            Err(m) => m,
        };
        self.app(host, |app, ui| app.message(ui, msg));
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        if self.network.owns(surface) {
            self.network.surface_closed(host, &self.tokens, surface);
            return;
        }
        if self.approvals.owns(surface) {
            if let Some(waker) = &self.waker {
                let cx = approve::Context {
                    tokens: &self.tokens,
                    waker,
                };
                self.approvals.closed(host, &cx, surface);
            }
            return;
        }
        if self.window.as_ref().is_some_and(|(id, _)| *id == surface) {
            self.closed();
        }
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        self.app(host, |app, ui| app.theme_changed(ui, tokens));
    }

    fn config_changed(&mut self, host: &mut Host<'_>, text: LayerTexts) {
        if self.component.owns(&text) {
            let before = self.root();
            self.config = self.component.reload::<Config>(&text).value;
            let after = self.root();
            if before != after {
                self.hub.send(Change::Root(after));
            }
            if let Some(agent) = &self.agent {
                agent.set_policy(self.policy());
            }
        }
        self.app(host, |app, ui| app.config_changed(ui, text));
    }
}
