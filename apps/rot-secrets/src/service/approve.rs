use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rot_ui::{
    Align, Anchor, Button, ButtonStyle, Container, Edge, Event, Extent, Host, Id, KeyboardMode,
    Label, Layer, LayerSpec, Layout, LookOverride, Metrics, Space, SurfaceId, TextRole, Tokens,
    Tone, Ui, Waker, WindowSpec, detail_grid, detail_row,
};

const ASK_FOR: Duration = Duration::from_secs(30);
const GRACE: Duration = Duration::from_secs(2);
const NAMESPACE: &str = "rot-secrets-approve";
const MAX_QUEUE: usize = 32;

pub struct Request {
    pub title: String,
    pub details: Vec<(String, String)>,
    pub allow: String,
    deadline: Instant,
    reply: SyncSender<bool>,
}

pub struct Timeout(u64);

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

impl Approver {
    pub fn new(waker: Waker) -> Approver {
        Approver {
            waker: Arc::new(Mutex::new(waker)),
        }
    }

    pub fn ask(&self, title: &str, allow: &str, details: Vec<(String, String)>) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        let request = Request {
            title: title.to_string(),
            details,
            allow: allow.to_string(),
            deadline: Instant::now() + ASK_FOR,
            reply,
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
    reply: SyncSender<bool>,
    allow: Id<Button>,
    deny: Id<Button>,
    serial: u64,
}

#[derive(Default)]
pub struct Dialogs {
    queue: VecDeque<Request>,
    active: Option<Active>,
    serial: u64,
}

fn build(ui: &mut Ui, request: &Request) -> (Id<Button>, Id<Button>) {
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
    let title = ui.add(root, Label::new(request.title.clone()), Layout::default());
    ui.set_look(
        title,
        LookOverride {
            text: Some(TextRole::Title),
            ..LookOverride::default()
        },
    );
    let grid = detail_grid(ui, root);
    for (name, value) in &request.details {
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
            "Nothing is shared unless you allow it. The request is denied after 30 seconds.",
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
        Button::new(request.allow.clone()).style(ButtonStyle::Primary),
        Layout::default(),
    );
    ui.set_focus(Some(deny.id()));
    (allow, deny)
}

fn layer(tokens: &Tokens) -> LayerSpec {
    let m = Metrics::from_tokens(tokens);
    let width = u32::try_from(rot_ui::geom::px(m.dialog_normal + 2.0 * m.lg, 1.0)).unwrap_or(0);
    LayerSpec {
        namespace: NAMESPACE.into(),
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
    pub fn owns(&self, surface: SurfaceId) -> bool {
        self.active.as_ref().is_some_and(|a| a.surface == surface)
    }

    pub fn push(&mut self, host: &mut Host<'_>, tokens: &Tokens, waker: &Waker, request: Request) {
        if self.queue.len() >= MAX_QUEUE {
            let _ = request.reply.try_send(false);
            return;
        }
        self.queue.push_back(request);
        self.next(host, tokens, waker);
    }

    fn next(&mut self, host: &mut Host<'_>, tokens: &Tokens, waker: &Waker) {
        while self.active.is_none() {
            let Some(request) = self.queue.pop_front() else {
                return;
            };
            let left = request.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let _ = request.reply.try_send(false);
                continue;
            }
            let mut ui = Ui::new(tokens);
            let (allow, deny) = build(&mut ui, &request);
            match host.open(
                WindowSpec::layer("Secrets approval", layer(tokens)),
                None,
                ui,
            ) {
                Ok(surface) => {
                    self.serial += 1;
                    waker.send_after(left, Timeout(self.serial));
                    self.active = Some(Active {
                        surface,
                        reply: request.reply,
                        allow,
                        deny,
                        serial: self.serial,
                    });
                }
                Err(e) => {
                    eprintln!("rot-secrets: cannot show the approval: {e:#}");
                    let _ = request.reply.try_send(false);
                }
            }
        }
    }

    fn finish(&mut self, host: &mut Host<'_>, tokens: &Tokens, waker: &Waker, allowed: bool) {
        if let Some(active) = self.active.take() {
            let _ = active.reply.try_send(allowed);
            host.close(active.surface);
        }
        self.next(host, tokens, waker);
    }

    pub fn event(&mut self, host: &mut Host<'_>, tokens: &Tokens, waker: &Waker, e: &Event) {
        let Some(active) = &self.active else { return };
        match e {
            Event::Clicked(w) if *w == active.allow.id() => self.finish(host, tokens, waker, true),
            Event::Clicked(w) if *w == active.deny.id() => self.finish(host, tokens, waker, false),
            Event::Cancel | Event::CloseRequested => self.finish(host, tokens, waker, false),
            _ => {}
        }
    }

    pub fn closed(
        &mut self,
        host: &mut Host<'_>,
        tokens: &Tokens,
        waker: &Waker,
        surface: SurfaceId,
    ) {
        if self.owns(surface) {
            if let Some(active) = self.active.take() {
                let _ = active.reply.try_send(false);
            }
            self.next(host, tokens, waker);
        }
    }

    pub fn timeout(&mut self, host: &mut Host<'_>, tokens: &Tokens, waker: &Waker, t: &Timeout) {
        if self.active.as_ref().is_some_and(|a| a.serial == t.0) {
            self.finish(host, tokens, waker, false);
        }
    }
}
