use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_sys::ipc::Caller;
use rot_ui::{
    Align, Anchor, Button, ButtonStyle, Container, Edge, Event, Extent, Host, Id, Key, KeyPress,
    KeyboardMode, Label, Layer, LayerSpec, Layout, LookOverride, Metrics, Space, SurfaceId,
    TextRole, Tokens, Tone, Ui, Waker, WindowSpec, detail_grid, detail_row,
};

const ASK_FOR: Duration = Duration::from_secs(30);
const GRACE: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(700);
const NAMESPACE: &str = "rot-secrets-approve";
const SERVICE: &str = "/rot-secrets.service";
const MAX_QUEUE: usize = 32;
const MAX_PER_PROGRAM: usize = 3;
const DENIALS: u32 = 3;
const DENIAL_WINDOW: Duration = Duration::from_secs(120);
const REFUSE_FOR: Duration = Duration::from_secs(300);

static CONNECTIONS: AtomicU64 = AtomicU64::new(1);

pub fn connection() -> u64 {
    CONNECTIONS.fetch_add(1, Ordering::Relaxed)
}

pub struct Ask {
    pub title: String,
    pub allow: String,
    pub details: Vec<(String, String)>,
    pub connection: u64,
    pub program: String,
    pub subject: String,
}

pub struct Request {
    ask: Ask,
    deadline: Instant,
    replies: Vec<SyncSender<bool>>,
}

pub enum Tick {
    Timeout(u64),
    Arm(u64, u64),
}

#[derive(Clone)]
pub struct Approver {
    waker: Arc<Mutex<Waker>>,
}

pub fn program_name(exe: Option<&Path>) -> String {
    exe.and_then(|p| p.file_name()).map_or_else(
        || "An unknown program".to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub fn program_key(caller: &Caller) -> String {
    let exe = caller
        .exe
        .as_ref()
        .map(|e| e.display().to_string())
        .unwrap_or_default();
    format!("{}\n{exe}", caller.scope)
}

pub fn describe(caller: &Caller) -> Vec<(String, String)> {
    let program = match &caller.exe {
        Some(exe) => format!("{} ({})", program_name(Some(exe)), exe.display()),
        None => program_name(None),
    };
    let mut out = vec![("Program".to_string(), program)];
    if !caller.ancestors.is_empty() {
        let chain: Vec<String> = caller
            .ancestors
            .iter()
            .map(|a| program_name(Some(a)))
            .collect();
        out.push(("Started by".to_string(), chain.join(" \u{2190} ")));
    }
    let scope = caller.scope.rsplit('/').next().unwrap_or_default();
    if !scope.is_empty() {
        out.push(("Session unit".to_string(), scope.to_string()));
    }
    out
}

impl Approver {
    pub fn new(waker: Waker) -> Approver {
        Approver {
            waker: Arc::new(Mutex::new(waker)),
        }
    }

    pub fn ask(&self, ask: Ask) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        let request = Request {
            ask,
            deadline: Instant::now() + ASK_FOR,
            replies: vec![reply],
        };
        let sent = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(request);
        sent && answer.recv_timeout(ASK_FOR + GRACE).unwrap_or(false)
    }
}

struct Active {
    surface: SurfaceId,
    request: Request,
    allow: Id<Button>,
    deny: Id<Button>,
    serial: u64,
    quiet: u64,
}

#[derive(Default)]
struct Denials {
    count: u32,
    first: Option<Instant>,
    until: Option<Instant>,
}

pub struct Dialogs {
    queue: VecDeque<Request>,
    active: Option<Active>,
    serial: u64,
    denials: HashMap<String, Denials>,
    protected: bool,
}

pub struct Context<'a> {
    pub tokens: &'a Tokens,
    pub waker: &'a Waker,
}

fn reply(request: Request, allowed: bool) {
    for r in request.replies {
        let _ = r.try_send(allowed);
    }
}

fn build(ui: &mut Ui, ask: &Ask) -> (Id<Button>, Id<Button>) {
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    ui.set_layout(
        root,
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Lg)
            .gap(Space::Md),
    );
    ui.set_look(
        root,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(colors.separator),
            ..LookOverride::default()
        },
    );
    let title = ui.add(root, Label::new(ask.title.clone()), Layout::default());
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Title),
            ..LookOverride::default()
        },
    );
    let grid = detail_grid(ui, root);
    for (name, value) in &ask.details {
        let row = detail_row(ui, grid);
        ui.add(
            row.label,
            Label::new(name.clone()).tone(Tone::Muted),
            Layout::default(),
        );
        ui.add(
            row.value,
            Label::new(value.clone()).wrap(true),
            Layout::default(),
        );
    }
    ui.add(
        root,
        Label::new(
            "Nothing is shared unless you click to allow it. Escape denies, and so does waiting 30 seconds.",
        )
        .tone(Tone::Muted)
        .wrap(true),
        Layout::default(),
    );
    let foot = ui.add(root, Container::new(), Layout::row().gap(Space::Sm));
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let deny = ui.add(foot, Button::new("Deny"), Layout::default());
    let allow = ui.add(
        foot,
        Button::new(ask.allow.clone()).style(ButtonStyle::Primary),
        Layout::default(),
    );
    ui.set_disabled(allow, true);
    ui.set_focus(Some(deny.id()));
    (allow, deny)
}

pub fn protected() -> bool {
    rot_sys::ipc::own_scope().ends_with(SERVICE)
}

pub fn layer(tokens: &Tokens, namespace: &str) -> LayerSpec {
    let m = Metrics::from_tokens(tokens);
    let width = u32::try_from(rot_ui::geom::px(m.dialog_normal + 2.0 * m.lg, 1.0)).unwrap_or(0);
    LayerSpec {
        namespace: namespace.into(),
        layer: Layer::Overlay,
        anchor: Anchor::default(),
        width: Extent::Px(width),
        height: Extent::Content { max: u32::MAX },
        margin_top: Extent::Px(0),
        margin_right: 0,
        margin_bottom: 0,
        margin_left: 0,
        keyboard: KeyboardMode::Exclusive,
        exclusive_zone: 0,
        opaque: false,
    }
}

impl Dialogs {
    pub fn new() -> Dialogs {
        let protected = protected();
        if !protected {
            eprintln!(
                "rot-secrets: approvals are refused because Secrets is not running as rot-secrets.service, so the compositor cannot protect them"
            );
        }
        Dialogs {
            queue: VecDeque::new(),
            active: None,
            serial: 0,
            denials: HashMap::new(),
            protected,
        }
    }

    pub fn owns(&self, surface: SurfaceId) -> bool {
        self.active.as_ref().is_some_and(|a| a.surface == surface)
    }

    fn refused(&mut self, program: &str) -> bool {
        let now = Instant::now();
        self.denials.retain(|_, d| {
            d.until.is_some_and(|u| u > now) || d.first.is_some_and(|f| now - f < DENIAL_WINDOW)
        });
        self.denials
            .get(program)
            .and_then(|d| d.until)
            .is_some_and(|u| u > now)
    }

    fn denied(&mut self, program: &str) {
        let now = Instant::now();
        let d = self.denials.entry(program.to_string()).or_default();
        if d.first.is_none_or(|f| now - f >= DENIAL_WINDOW) {
            d.first = Some(now);
            d.count = 0;
        }
        d.count += 1;
        if d.count >= DENIALS {
            d.until = Some(now + REFUSE_FOR);
            let (gone, kept): (Vec<Request>, Vec<Request>) =
                self.queue.drain(..).partition(|r| r.ask.program == program);
            self.queue = kept.into();
            for r in gone {
                reply(r, false);
            }
        }
    }

    fn pending(&self) -> impl Iterator<Item = &Request> {
        self.active
            .iter()
            .map(|a| &a.request)
            .chain(self.queue.iter())
    }

    pub fn push(&mut self, host: &mut Host<'_>, cx: &Context<'_>, request: Request) {
        if !self.protected || self.refused(&request.ask.program) {
            return reply(request, false);
        }
        let subject = request.ask.subject.clone();
        let merged = match &mut self.active {
            Some(a) if a.request.ask.subject == subject => Some(&mut a.request),
            _ => self.queue.iter_mut().find(|r| r.ask.subject == subject),
        };
        if let Some(existing) = merged {
            existing.replies.extend(request.replies);
            return;
        }
        let connection = request.ask.connection;
        let program = request.ask.program.clone();
        let busy = self.pending().any(|r| r.ask.connection == connection);
        let crowded = self
            .queue
            .iter()
            .filter(|r| r.ask.program == program)
            .count()
            >= MAX_PER_PROGRAM;
        if busy || crowded || self.queue.len() >= MAX_QUEUE {
            return reply(request, false);
        }
        self.queue.push_back(request);
        self.next(host, cx);
    }

    fn arm(&mut self, ui_host: &mut Host<'_>, cx: &Context<'_>) {
        let Some(a) = &mut self.active else { return };
        a.quiet += 1;
        if let Some(ui) = ui_host.ui(a.surface) {
            ui.set_disabled(a.allow, true);
        }
        cx.waker.send_after(QUIET, Tick::Arm(a.serial, a.quiet));
    }

    fn next(&mut self, host: &mut Host<'_>, cx: &Context<'_>) {
        while self.active.is_none() {
            let Some(request) = self.queue.pop_front() else {
                return;
            };
            let left = request.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                reply(request, false);
                continue;
            }
            let mut ui = Ui::new(cx.tokens);
            let (allow, deny) = build(&mut ui, &request.ask);
            match host.open(
                WindowSpec::layer("Secrets approval", layer(cx.tokens, NAMESPACE)),
                None,
                ui,
            ) {
                Ok(surface) => {
                    self.serial += 1;
                    cx.waker.send_after(left, Tick::Timeout(self.serial));
                    self.active = Some(Active {
                        surface,
                        request,
                        allow,
                        deny,
                        serial: self.serial,
                        quiet: 0,
                    });
                    self.arm(host, cx);
                }
                Err(e) => {
                    eprintln!("rot-secrets: cannot show the approval: {e:#}");
                    reply(request, false);
                }
            }
        }
    }

    fn finish(&mut self, host: &mut Host<'_>, cx: &Context<'_>, allowed: bool) {
        if let Some(active) = self.active.take() {
            host.close(active.surface);
            let program = active.request.ask.program.clone();
            reply(active.request, allowed);
            if allowed {
                self.denials.remove(&program);
            } else {
                self.denied(&program);
            }
        }
        self.next(host, cx);
    }

    pub fn key(&mut self, host: &mut Host<'_>, cx: &Context<'_>, k: &KeyPress) {
        if k.key == Key::Escape {
            self.finish(host, cx, false);
        } else {
            self.arm(host, cx);
        }
    }

    pub fn event(&mut self, host: &mut Host<'_>, cx: &Context<'_>, e: &Event) {
        let Some(active) = &self.active else { return };
        match e {
            Event::Clicked(w) if *w == active.allow.id() => self.finish(host, cx, true),
            Event::Clicked(w) if *w == active.deny.id() => self.finish(host, cx, false),
            Event::Cancel | Event::CloseRequested => self.finish(host, cx, false),
            _ => self.arm(host, cx),
        }
    }

    pub fn closed(&mut self, host: &mut Host<'_>, cx: &Context<'_>, surface: SurfaceId) {
        if self.owns(surface)
            && let Some(active) = self.active.take()
        {
            reply(active.request, false);
            self.next(host, cx);
        }
    }

    pub fn tick(&mut self, host: &mut Host<'_>, cx: &Context<'_>, t: &Tick) {
        let Some(active) = &self.active else { return };
        match *t {
            Tick::Timeout(serial) if serial == active.serial => self.finish(host, cx, false),
            Tick::Arm(serial, quiet) if serial == active.serial && quiet == active.quiet => {
                if let Some(ui) = host.ui(active.surface) {
                    ui.set_disabled(active.allow, false);
                }
            }
            _ => {}
        }
    }
}
