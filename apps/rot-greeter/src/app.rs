use rot_core::config::{LayerTexts, Loaded};
use rot_core::greeter::{DEFAULT_SESSION, Session, read_sessions, session_dirs, split_words};
use rot_sys::secret::Secret;
use rot_ui::auth::{Stage, text_role};
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    App, Button, ComboBox, Event, Id, Label, Layout, Message, TextInput, TextRole, Tone, Ui, Waker,
};

use crate::Config;
use crate::greetd::{Client, Failure, Prompt, Reply};
use crate::state::{self, Remembered};

const PASSWORD: &str = "Password";

struct Widgets {
    stage: Stage,
    user: Id<TextInput>,
    prompt: Id<Label>,
    secret: Id<TextInput>,
    session: Id<ComboBox>,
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

fn text_of(ui: &Ui, id: Id<TextInput>) -> String {
    ui.get(id)
        .map(|t| t.value().to_string())
        .unwrap_or_default()
}

fn secret_of(ui: &Ui, id: Id<TextInput>) -> Secret {
    Secret::new(text_of(ui, id))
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
        self.w.stage.say(ui, text, tone);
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
        let wait = self.w.stage.tick(ui);
        if let Some(w) = &self.waker {
            w.send_after(wait, Msg::Tick);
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
    let stage = Stage::build(ui, animate);
    let (_, control) = stage.field(ui, "User");
    let user = ui.add(
        control,
        TextInput::new().with_value(user),
        Layout::default().grow(1.0),
    );
    let (prompt, control) = stage.field(ui, PASSWORD);
    let secret = ui.add(control, TextInput::password(), Layout::default().grow(1.0));
    let (_, control) = stage.field(ui, "Session");
    let session = ui.add(
        control,
        ComboBox::new(sessions.iter().map(|s| s.name.clone()), chosen),
        Layout::default().grow(1.0),
    );
    let restart = ui.add(stage.foot, Button::new("Restart"), Layout::default());
    let power_off = ui.add(stage.foot, Button::new("Shut down"), Layout::default());
    stage.spacer(ui);
    let sign_in = ui.add(stage.foot, Button::new("Sign in"), Layout::default());
    text_role(ui, sign_in, TextRole::Strong);
    Widgets {
        stage,
        user,
        prompt,
        secret,
        session,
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
        self.w.stage.set_animate(ui, loaded.value.greeter.animation);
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
