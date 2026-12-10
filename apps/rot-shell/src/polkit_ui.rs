use std::collections::VecDeque;

use rot_sys::secret::Secret;
use rot_sys::user;
use rot_ui::{
    Align, Anchor, Button, ComboBox, Container, Event, Extent, Host, Id, KeyboardMode, Label,
    Layer, Layout, LookOverride, Metrics, Space, SurfaceId, TextInput, TextRole, Tokens, Tone, Ui,
    Waker, WindowSpec,
};

use crate::bar;
use crate::overlay::{frame_root, spec};
use crate::polkit::{Admin, Begin, Event as Polkit, Helper, Line, Outcome};

const NAMESPACE: &str = "rot-shell-polkit";
const CHECKING: &str = "Checking...";
const RETRY: &str = "Authentication failed. Try again.";
const UNAVAILABLE: &str = "Authentication is not possible right now.";

pub struct Context<'a> {
    pub tokens: &'a Tokens,
    pub waker: &'a Waker,
}

struct Ids {
    who: Id<ComboBox>,
    prompt: Id<Label>,
    field: Id<TextInput>,
    note: Id<Label>,
    cancel: Id<Button>,
    ok: Id<Button>,
}

struct Active {
    surface: SurfaceId,
    begin: Begin,
    ids: Ids,
    admin: usize,
    helper: Option<Helper>,
    generation: u64,
    live: bool,
    asking: bool,
    answered: bool,
}

#[derive(Default)]
pub struct Dialogs {
    queue: VecDeque<Begin>,
    active: Option<Active>,
    generation: u64,
}

fn role(ui: &mut Ui, id: impl Into<rot_ui::WidgetId>, text: TextRole) {
    ui.set_look(
        id,
        LookOverride {
            text: Some(text),
            ..LookOverride::default()
        },
    );
}

fn build(ui: &mut Ui, begin: &Begin, admin: usize) -> Ids {
    frame_root(
        ui,
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Lg)
            .gap(Space::Md),
    );
    let root = ui.root();
    let title = ui.add(
        root,
        Label::new("Authentication required"),
        Layout::default(),
    );
    role(ui, title, TextRole::Title);
    ui.add(
        root,
        Label::new(begin.message.clone()).wrap(true),
        Layout::default(),
    );
    ui.add(
        root,
        Label::new(begin.action.clone())
            .tone(Tone::Muted)
            .wrap(true),
        Layout::default(),
    );
    let who = ui.add(
        root,
        ComboBox::new(begin.admins.iter().map(|a| a.name.clone()), Some(admin)),
        Layout::default(),
    );
    ui.set_hidden(who, begin.admins.len() < 2);
    let prompt = ui.add(
        root,
        Label::new("Password").tone(Tone::Muted),
        Layout::default(),
    );
    let field = ui.add(root, TextInput::password(), Layout::default());
    let note = ui.add(
        root,
        Label::new("").wrap(true).tone(Tone::Urgent),
        Layout::default(),
    );
    ui.set_hidden(note, true);
    let foot = ui.add(root, Container::new(), Layout::row().gap(Space::Sm));
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let cancel = ui.add(foot, Button::new("Cancel"), Layout::default());
    let ok = ui.add(foot, Button::new("Authenticate"), Layout::default());
    role(ui, ok, TextRole::Strong);
    ui.set_disabled(field, true);
    ui.set_disabled(ok, true);
    Ids {
        who,
        prompt,
        field,
        note,
        cancel,
        ok,
    }
}

fn say(ui: &mut Ui, ids: &Ids, text: &str, tone: Tone) {
    ui.update(ids.note, |l| l.set_text(text));
    ui.update(ids.note, |l| l.set_tone(tone));
    ui.set_hidden(ids.note, text.is_empty());
}

fn ask(ui: &mut Ui, ids: &Ids, asking: bool) {
    ui.set_disabled(ids.field, !asking);
    ui.set_disabled(ids.ok, !asking);
    if asking {
        ui.set_focus(Some(ids.field.id()));
    }
}

fn clear(ui: &mut Ui, ids: &Ids) {
    ui.update(ids.field, |t| t.set_value(""));
}

fn current(admins: &[Admin]) -> usize {
    let me = user::uid();
    admins.iter().position(|a| a.uid == me).unwrap_or(0)
}

impl Dialogs {
    pub fn owns(&self, surface: SurfaceId) -> bool {
        self.active.as_ref().is_some_and(|a| a.surface == surface)
    }

    pub fn on_event(&mut self, host: &mut Host<'_>, cx: &Context<'_>, ev: Polkit) {
        match ev {
            Polkit::Begin(begin) => {
                self.queue.push_back(*begin);
                self.next(host, cx);
            }
            Polkit::Cancel(cookie) => {
                if let Some(pos) = self.queue.iter().position(|b| b.cookie == cookie) {
                    if let Some(b) = self.queue.remove(pos) {
                        let _ = b.done.try_send(Outcome::Cancelled);
                    }
                } else if self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.begin.cookie == cookie)
                {
                    self.finish(host, cx, Outcome::Cancelled);
                }
            }
            Polkit::Helper(generation, line) => self.helper_line(host, generation, line, cx),
        }
    }

    pub fn closed(&mut self, host: &mut Host<'_>, cx: &Context<'_>, surface: SurfaceId) {
        if self.owns(surface) {
            self.finish(host, cx, Outcome::Cancelled);
        }
    }

    pub fn ui_event(&mut self, host: &mut Host<'_>, cx: &Context<'_>, e: &Event) {
        let Some(a) = &self.active else { return };
        match e {
            Event::Clicked(w) if *w == a.ids.cancel.id() => {
                self.finish(host, cx, Outcome::Cancelled);
            }
            Event::Clicked(w) if *w == a.ids.ok.id() => self.submit(host),
            Event::Submitted(w) if *w == a.ids.field.id() => self.submit(host),
            Event::SelectionChanged(w, i) if *w == a.ids.who.id() => {
                self.choose(host, cx, *i);
            }
            Event::Cancel | Event::CloseRequested => self.finish(host, cx, Outcome::Cancelled),
            _ => {}
        }
    }

    fn next(&mut self, host: &mut Host<'_>, cx: &Context<'_>) {
        if self.active.is_some() {
            return;
        }
        let Some(begin) = self.queue.pop_front() else {
            return;
        };
        let admin = current(&begin.admins);
        let m = Metrics::from_tokens(cx.tokens);
        let mut ui = Ui::new(cx.tokens);
        let ids = build(&mut ui, &begin, admin);
        let layer = spec(
            NAMESPACE,
            Layer::Overlay,
            Anchor::default(),
            Extent::Px(bar::logical_u32(m.dialog_normal + 2.0 * m.lg)),
            Extent::Content { max: u32::MAX },
            KeyboardMode::Exclusive,
        );
        match host.open(WindowSpec::layer("Rot authentication", layer), None, ui) {
            Ok(surface) => {
                self.active = Some(Active {
                    surface,
                    begin,
                    ids,
                    admin,
                    helper: None,
                    generation: 0,
                    live: false,
                    asking: false,
                    answered: false,
                });
                self.start_helper(host, cx);
            }
            Err(e) => {
                eprintln!("rot-shell: cannot show the authentication dialog: {e:#}");
                let _ = begin.done.try_send(Outcome::Failed);
                self.next(host, cx);
            }
        }
    }

    fn start_helper(&mut self, host: &mut Host<'_>, cx: &Context<'_>) {
        self.generation += 1;
        let generation = self.generation;
        let Some(a) = &mut self.active else { return };
        a.helper = None;
        a.generation = generation;
        a.asking = false;
        a.answered = false;
        let Some(admin) = a.begin.admins.get(a.admin) else {
            return;
        };
        let started = Helper::start(&admin.name, &a.begin.cookie, generation, cx.waker.clone());
        let problem = match started {
            Ok(h) => {
                a.helper = Some(h);
                a.live = true;
                None
            }
            Err(e) => {
                eprintln!("rot-shell: polkit-agent-helper-1: {e:#}");
                a.live = false;
                Some(UNAVAILABLE)
            }
        };
        if let Some(ui) = host.ui(a.surface) {
            clear(ui, &a.ids);
            ask(ui, &a.ids, false);
            say(ui, &a.ids, problem.unwrap_or(""), Tone::Urgent);
        }
    }

    fn choose(&mut self, host: &mut Host<'_>, cx: &Context<'_>, index: usize) {
        let Some(a) = &mut self.active else { return };
        if index >= a.begin.admins.len() || index == a.admin {
            return;
        }
        a.admin = index;
        self.start_helper(host, cx);
    }

    fn submit(&mut self, host: &mut Host<'_>) {
        let Some(a) = &mut self.active else { return };
        if !a.asking {
            return;
        }
        let Some(ui) = host.ui(a.surface) else { return };
        let answer = Secret::new(
            ui.get(a.ids.field)
                .map(|t| t.value().to_string())
                .unwrap_or_default(),
        );
        clear(ui, &a.ids);
        a.asking = false;
        a.answered = true;
        ask(ui, &a.ids, false);
        let sent = a.helper.as_mut().is_some_and(|h| h.answer(&answer).is_ok());
        if sent {
            say(ui, &a.ids, CHECKING, Tone::Muted);
        } else {
            a.live = false;
            say(ui, &a.ids, UNAVAILABLE, Tone::Urgent);
        }
    }

    fn helper_line(&mut self, host: &mut Host<'_>, generation: u64, line: Line, cx: &Context<'_>) {
        let Some(a) = &mut self.active else { return };
        if a.generation != generation || !a.live {
            return;
        }
        match line {
            Line::Prompt { secret, text } => {
                a.asking = true;
                let label = text.trim_end_matches(':').trim().to_string();
                if let Some(ui) = host.ui(a.surface) {
                    ui.update(a.ids.prompt, |l| l.set_text(label));
                    ui.update(a.ids.field, |t| t.set_shown(!secret));
                    say(ui, &a.ids, "", Tone::Muted);
                    ask(ui, &a.ids, true);
                }
            }
            Line::Info(text) => {
                if let Some(ui) = host.ui(a.surface) {
                    say(ui, &a.ids, &text, Tone::Muted);
                }
            }
            Line::Problem(text) => {
                if let Some(ui) = host.ui(a.surface) {
                    say(ui, &a.ids, &text, Tone::Urgent);
                }
            }
            Line::Success => {
                a.live = false;
                self.finish(host, cx, Outcome::Authorized);
            }
            Line::Failure | Line::Ended => {
                a.live = false;
                if a.answered {
                    self.start_helper(host, cx);
                    if let Some(a) = &self.active
                        && let Some(ui) = host.ui(a.surface)
                    {
                        say(ui, &a.ids, RETRY, Tone::Urgent);
                    }
                } else if let Some(ui) = host.ui(a.surface) {
                    ask(ui, &a.ids, false);
                    say(ui, &a.ids, UNAVAILABLE, Tone::Urgent);
                }
            }
        }
    }

    fn finish(&mut self, host: &mut Host<'_>, cx: &Context<'_>, outcome: Outcome) {
        if let Some(a) = self.active.take() {
            host.close(a.surface);
            let _ = a.begin.done.try_send(outcome);
        }
        self.next(host, cx);
    }
}
