use std::time::Duration;

use jiff::Zoned;
use rot_core::config::{LayerTexts, Loaded};
use rot_core::greeter::{DEFAULT_SESSION, Session, read_sessions, session_dirs, split_words};
use rot_core::locale::{self, CivilDate, DateStyle};
use rot_sys::secret::Secret;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, Ansi, App, Button, Canvas, ComboBox, Container, Edge, Event, FormFill, Id, Justify,
    Label, Layout, LookOverride, Message, Space, TextInput, TextRole, Tone, Ui, Waker, form_row,
};

use crate::Config;
use crate::greetd::{Client, Failure, Prompt, Reply};
use crate::state::{self, Remembered};

const PASSWORD: &str = "Password";

struct Widgets {
    canvas: Id<Canvas<Ansi>>,
    time: Id<Label>,
    date: Id<Label>,
    user: Id<TextInput>,
    prompt: Id<Label>,
    secret: Id<TextInput>,
    session: Id<ComboBox>,
    note: Id<Label>,
    sign_in: Id<Button>,
    restart: Id<Button>,
    power_off: Id<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Busy,
    Answer,
    Starting,
}

struct Step {
    client: Client,
    result: anyhow::Result<Reply>,
}

enum Msg {
    Tick,
    Step(Box<Step>),
    Cancelled(Client),
    Power(Result<String, String>),
}

pub struct Greeter {
    component: Component,
    w: Widgets,
    sessions: Vec<Session>,
    client: Option<Client>,
    waker: Option<Waker>,
    phase: Phase,
    pending: Option<Secret>,
    user: String,
    notice: Option<String>,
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

fn field_row(ui: &mut Ui, form: Id<Container>, text: &str) -> (Id<Label>, Id<Container>) {
    let row = form_row(ui, form, FormFill::Stacked);
    let label = ui.add(
        row.label,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
    (label, row.control)
}

fn text_of(ui: &Ui, id: Id<TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

fn secret_of(ui: &Ui, id: Id<TextInput>) -> Secret {
    Secret::new(text_of(ui, id))
}

fn clock(at: &Zoned) -> (String, String) {
    (
        locale::format_time(at.hour().unsigned_abs(), at.minute().unsigned_abs(), None),
        locale::format_date(CivilDate::from(at.date()), DateStyle::Long),
    )
}

fn initial_session(sessions: &[Session], remembered: &str, wanted: Option<&str>) -> Option<usize> {
    let by_command = |c: &str| sessions.iter().position(|s| s.command == c);
    let by_program = |p: &str| {
        sessions
            .iter()
            .position(|s| split_words(&s.command).is_ok_and(|w| w.first().is_some_and(|f| f == p)))
    };
    by_command(remembered)
        .or_else(|| wanted.and_then(|w| by_command(w).or_else(|| by_program(w))))
        .or_else(|| by_program(DEFAULT_SESSION))
        .or_else(|| (!sessions.is_empty()).then_some(0))
}

impl Greeter {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        wanted: Option<String>,
    ) -> Greeter {
        let problem = problem_line(&loaded.problems);
        let remembered = state::load();
        let sessions = read_sessions(&session_dirs());
        let chosen = initial_session(&sessions, &remembered.session, wanted.as_deref());
        let (client, error) = match Client::connect() {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        let w = build(
            ui,
            &sessions,
            chosen,
            &remembered.user,
            loaded.value.greeter.animation,
        );
        ui.set_fullscreen(true);
        let mut app = Greeter {
            component,
            w,
            sessions,
            client,
            waker: None,
            phase: Phase::Idle,
            pending: None,
            user: remembered.user,
            notice: None,
        };
        app.reset(ui);
        if let Some(e) = error.or(problem) {
            app.say(ui, &e, true);
        }
        if app.client.is_none() {
            app.lock(ui, true);
        }
        app
    }

    fn say(&mut self, ui: &mut Ui, text: &str, urgent: bool) {
        let tone = if urgent { Tone::Urgent } else { Tone::Muted };
        ui.update(self.w.note, |l| {
            let a = l.set_tone(tone);
            let b = l.set_text(text);
            a | b
        });
        ui.set_hidden(self.w.note, text.is_empty());
    }

    fn lock(&mut self, ui: &mut Ui, locked: bool) {
        ui.set_disabled(self.w.user, locked);
        ui.set_disabled(self.w.secret, locked);
        ui.set_disabled(self.w.session, locked);
        ui.set_disabled(self.w.sign_in, locked);
    }

    fn reset(&mut self, ui: &mut Ui) {
        self.phase = Phase::Idle;
        self.pending = None;
        self.lock(ui, false);
        ui.update(self.w.prompt, |l| l.set_text(PASSWORD));
        ui.update(self.w.secret, |t| {
            let a = t.set_shown(false);
            let b = t.set_value("");
            a | b
        });
        let target = if text_of(ui, self.w.user).is_empty() {
            self.w.user.id()
        } else {
            self.w.secret.id()
        };
        ui.set_focus(Some(target));
    }

    fn fail(&mut self, ui: &mut Ui, text: &str) {
        self.reset(ui);
        self.say(ui, text, true);
    }

    fn busy(&mut self, ui: &mut Ui, phase: Phase) {
        self.phase = phase;
        self.lock(ui, true);
    }

    fn job(
        &mut self,
        ui: &mut Ui,
        call: impl FnOnce(&mut Client) -> anyhow::Result<Reply> + Send + 'static,
    ) {
        let (Some(mut client), Some(waker)) = (self.client.take(), self.waker.clone()) else {
            return self.fail(ui, "The login service is not available.");
        };
        let spawned = waker.spawn_job("greetd", move || {
            let result = call(&mut client);
            if matches!(result, Ok(Reply::Error { .. }) | Err(_)) {
                let _ = client.cancel_session();
            }
            Msg::Step(Box::new(Step { client, result }))
        });
        if let Err(e) = spawned {
            self.fail(ui, &format!("Cannot talk to greetd: {e}"));
        }
    }

    fn abort(&mut self, ui: &mut Ui, notice: Option<String>) {
        let (Some(mut client), Some(waker)) = (self.client.take(), self.waker.clone()) else {
            return self.fail(ui, "The login service is not available.");
        };
        self.notice = notice;
        self.busy(ui, Phase::Busy);
        let _ = waker.spawn_job("greetd", move || {
            let _ = client.cancel_session();
            Msg::Cancelled(client)
        });
    }

    fn submit(&mut self, ui: &mut Ui) {
        match self.phase {
            Phase::Idle => self.begin(ui),
            Phase::Answer => {
                let answer = secret_of(ui, self.w.secret);
                ui.update(self.w.secret, |t| t.set_value(""));
                self.busy(ui, Phase::Busy);
                self.job(ui, move |c| c.respond(Some(&answer)));
            }
            Phase::Busy | Phase::Starting => {}
        }
    }

    fn begin(&mut self, ui: &mut Ui) {
        let user = text_of(ui, self.w.user).trim().to_string();
        if user.is_empty() {
            self.say(ui, "Enter a user name.", true);
            ui.set_focus(Some(self.w.user.id()));
            return;
        }
        if self.sessions.is_empty() {
            self.say(ui, "No session is installed.", true);
            return;
        }
        let password = secret_of(ui, self.w.secret);
        self.pending = (!password.is_empty()).then_some(password);
        ui.update(self.w.secret, |t| t.set_value(""));
        self.user.clone_from(&user);
        self.say(ui, "", false);
        self.busy(ui, Phase::Busy);
        self.job(ui, move |c| c.create_session(&user));
    }

    fn stepped(&mut self, ui: &mut Ui, step: Step) {
        self.client = Some(step.client);
        match step.result {
            Err(e) => self.fail(ui, &format!("{e:#}")),
            Ok(Reply::Success) if self.phase == Phase::Starting => self.finish(ui),
            Ok(Reply::Success) => self.launch(ui),
            Ok(Reply::Error {
                error_type,
                description,
            }) => {
                let text = match error_type {
                    Failure::AuthError => {
                        "Authentication failed. Check the user name and password."
                    }
                    Failure::Error => description.as_str(),
                };
                self.fail(ui, text);
            }
            Ok(Reply::AuthMessage {
                auth_message_type,
                auth_message,
            }) => self.prompted(ui, auth_message_type, &auth_message),
        }
    }

    fn prompted(&mut self, ui: &mut Ui, kind: Prompt, message: &str) {
        match kind {
            Prompt::Info | Prompt::Error => {
                self.say(ui, message.trim(), kind == Prompt::Error);
                self.job(ui, |c| c.respond(None));
            }
            Prompt::Secret | Prompt::Visible => {
                if kind == Prompt::Secret
                    && let Some(answer) = self.pending.take()
                {
                    self.job(ui, move |c| c.respond(Some(&answer)));
                    return;
                }
                let label = message.trim().trim_end_matches(':').trim();
                let label = if label.is_empty() { PASSWORD } else { label };
                ui.update(self.w.prompt, |l| l.set_text(label));
                ui.update(self.w.secret, |t| {
                    let a = t.set_shown(kind == Prompt::Visible);
                    let b = t.set_value("");
                    a | b
                });
                self.phase = Phase::Answer;
                ui.set_disabled(self.w.secret, false);
                ui.set_disabled(self.w.sign_in, false);
                ui.set_focus(Some(self.w.secret.id()));
            }
        }
    }

    fn launch(&mut self, ui: &mut Ui) {
        let chosen = ui
            .get(self.w.session)
            .and_then(ComboBox::value)
            .and_then(|i| self.sessions.get(i));
        let Some(session) = chosen else {
            return self.abort(ui, Some("No session is installed.".into()));
        };
        let words = match split_words(&session.command) {
            Ok(w) if !w.is_empty() => w,
            Ok(_) => return self.abort(ui, Some("That session has no command.".into())),
            Err(e) => return self.abort(ui, Some(e)),
        };
        let kind = if session.x11 { "x11" } else { "wayland" };
        let env = vec![format!("XDG_SESSION_TYPE={kind}")];
        self.phase = Phase::Starting;
        self.job(ui, move |c| c.start_session(&words, &env));
    }

    fn finish(&mut self, ui: &mut Ui) {
        let session = ui
            .get(self.w.session)
            .and_then(ComboBox::value)
            .and_then(|i| self.sessions.get(i))
            .map(|s| s.command.clone())
            .unwrap_or_default();
        let _ = state::save(&Remembered {
            user: self.user.clone(),
            session,
        });
        std::process::exit(0);
    }

    fn power(&mut self, ui: &mut Ui, action: &'static str, text: &str) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        self.say(ui, text, false);
        let _ = waker.spawn_job("power", move || {
            Msg::Power(rot_sys::process::run_tool("systemctl", &[action]))
        });
    }

    fn tick(&mut self, ui: &mut Ui) {
        let now = Zoned::now();
        let (time, date) = clock(&now);
        ui.update(self.w.time, |l| l.set_text(time));
        ui.update(self.w.date, |l| l.set_text(date));
        if let Some(w) = &self.waker {
            let wait = 60 - u64::try_from(now.second()).unwrap_or(0).min(59);
            w.send_after(Duration::from_secs(wait), Msg::Tick);
        }
    }
}

fn build(
    ui: &mut Ui,
    sessions: &[Session],
    chosen: Option<usize>,
    user: &str,
    animate: bool,
) -> Widgets {
    let m = ui.theme().metrics;
    let colors = ui.theme().tokens.colors.clone();
    let root = ui.root();
    ui.set_layout(root, Layout::overlay());
    let canvas = ui.add(root, Canvas::new(Ansi::new(animate)), Layout::default());
    ui.update(canvas, |c| {
        c.update(|_| ());
        true
    });
    let shell = ui.add(
        root,
        Container::new(),
        Layout::column()
            .align(Align::Center)
            .justify(Justify::Center)
            .pad(Space::Xl),
    );
    let panel = ui.add(
        shell,
        Container::new(),
        Layout::column()
            .align(Align::Stretch)
            .pad(Space::Lg)
            .gap(Space::Lg)
            .width(m.dialog_normal + 2.0 * m.lg),
    );
    ui.set_look(
        panel,
        LookOverride {
            bg: Some(Some(colors.surface)),
            edge: Some(Edge::Border),
            border: Some(colors.separator),
            ..LookOverride::default()
        },
    );
    let (time, date) = clock(&Zoned::now());
    let head = ui.add(
        panel,
        Container::new(),
        Layout::column().align(Align::Center).gap(Space::Xs),
    );
    let time = ui.add(head, Label::new(time), Layout::default());
    role(ui, time, TextRole::Title);
    let date = ui.add(head, Label::new(date).tone(Tone::Muted), Layout::default());
    let grid = ui.add(panel, Container::new(), Layout::column().gap(Space::Sm));
    let (_, control) = field_row(ui, grid, "User");
    let user = ui.add(
        control,
        TextInput::new().with_value(user),
        Layout::default().grow(1.0),
    );
    let (prompt, control) = field_row(ui, grid, PASSWORD);
    let secret = ui.add(control, TextInput::password(), Layout::default().grow(1.0));
    let (_, control) = field_row(ui, grid, "Session");
    let session = ui.add(
        control,
        ComboBox::new(sessions.iter().map(|s| s.name.clone()), chosen),
        Layout::default().grow(1.0),
    );
    let note = ui.add(
        panel,
        Label::new("").wrap(true).tone(Tone::Urgent),
        Layout::default(),
    );
    ui.set_hidden(note, true);
    let foot = ui.add(panel, Container::new(), Layout::row().gap(Space::Sm));
    let restart = ui.add(foot, Button::new("Restart"), Layout::default());
    let power_off = ui.add(foot, Button::new("Shut down"), Layout::default());
    ui.add(foot, Container::new(), Layout::default().grow(1.0));
    let sign_in = ui.add(foot, Button::new("Sign in"), Layout::default());
    role(ui, sign_in, TextRole::Strong);
    Widgets {
        canvas,
        time,
        date,
        user,
        prompt,
        secret,
        session,
        note,
        sign_in,
        restart,
        power_off,
    }
}

impl App for Greeter {
    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let loaded = self.component.reload::<Config>(&texts);
        let animate = loaded.value.greeter.animation;
        ui.update(self.w.canvas, |c| {
            c.update(|a| a.set_animate(animate));
            true
        });
    }

    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.waker = Some(waker);
        self.tick(ui);
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Tick => self.tick(ui),
            Msg::Step(s) => self.stepped(ui, *s),
            Msg::Cancelled(c) => {
                self.client = Some(c);
                match self.notice.take() {
                    Some(n) => self.fail(ui, &n),
                    None => self.reset(ui),
                }
            }
            Msg::Power(Ok(_)) => {}
            Msg::Power(Err(e)) => self.say(ui, &e, true),
        }
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::Clicked(w) if w == self.w.sign_in.id() => self.submit(ui),
            Event::Clicked(w) if w == self.w.restart.id() => {
                self.power(ui, "reboot", "Restarting\u{2026}");
            }
            Event::Clicked(w) if w == self.w.power_off.id() => {
                self.power(ui, "poweroff", "Shutting down\u{2026}");
            }
            Event::Submitted(w) if w == self.w.user.id() => {
                ui.focus_next(true);
            }
            Event::Submitted(w) if w == self.w.secret.id() => self.submit(ui),
            Event::Cancel if self.phase == Phase::Answer => self.abort(ui, None),
            _ => {}
        }
    }
}
