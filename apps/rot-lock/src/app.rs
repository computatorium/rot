use std::time::{Duration, Instant};

use rot_core::config::{LayerTexts, Loaded};
use rot_desktop::upower::{Battery, BatteryState};
use rot_sys::pam::Kind;
use rot_sys::secret::Secret;
use rot_ui::auth::{Stage, text_role};
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Button, Event, Host, Id, KeyboardState, Label, Layout, LockEvent, Message, MultiApp,
    OutputEvent, OutputId, SurfaceId, TextInput, TextRole, Tokens, Tone, Ui, Waker, WindowSpec,
};

use crate::auth::{self, Checked, Touched};
use crate::{Config, Look};

const PROGRAM: &str = "rot-lock";
const FREE_TRIES: u32 = 3;
const FIRST_WAIT: u64 = 5;
const LONGEST_WAIT: u64 = 60;
const FINGER_AGAIN: Duration = Duration::from_secs(1);
const FINGER_TRIES: u32 = 3;
const FINGER_SPENT: &str = "Too many fingerprint attempts. Type your password.";

enum Msg {
    Tick,
    Countdown,
    Password(Box<Checked>),
    Finger(Box<Touched>),
    FingerSaid(String),
    FingerAgain,
    Battery(Option<Battery>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Typing,
    Checking,
    Waiting(Instant, String),
    Unlocking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finger {
    Off,
    Running,
    Resting,
    Spent,
    Gone,
}

struct Widgets {
    stage: Stage,
    prompt: Id<Label>,
    secret: Id<TextInput>,
    finger: Id<Label>,
    caps: Id<Label>,
    status: Id<Label>,
    unlock: Id<Button>,
}

struct Screen {
    output: OutputId,
    surface: SurfaceId,
    w: Widgets,
}

pub struct Locker {
    component: Component,
    tokens: Tokens,
    look: Look,
    user: String,
    waker: Option<Waker>,
    screens: Vec<Screen>,
    phase: Phase,
    failures: u32,
    finger: Finger,
    finger_misses: u32,
    finger_note: String,
    note: (String, Tone),
    keyboard: KeyboardState,
    battery: Option<Battery>,
    locked: bool,
}

fn backoff(failures: u32) -> Option<Duration> {
    let over = failures.checked_sub(FREE_TRIES)?;
    let secs = FIRST_WAIT
        .checked_shl(over)
        .unwrap_or(LONGEST_WAIT)
        .min(LONGEST_WAIT);
    Some(Duration::from_secs(secs))
}

fn battery_text(b: &Battery) -> String {
    match b.state {
        BatteryState::Charging => format!("Battery {}%, charging", b.percent),
        BatteryState::Full => "Battery full".into(),
        BatteryState::Discharging | BatteryState::Idle => format!("Battery {}%", b.percent),
    }
}

fn build(tokens: &Tokens, look: &Look, user: &str) -> (Ui, Widgets) {
    let mut ui = Ui::new(tokens);
    let stage = Stage::build(&mut ui, look.animation);
    let name = ui.add(stage.body, Label::new(user), Layout::default());
    text_role(&mut ui, name, TextRole::Strong);
    let (prompt, control) = stage.field(&mut ui, "Password");
    let secret = ui.add(control, TextInput::password(), Layout::default().grow(1.0));
    let finger = ui.add(
        stage.body,
        Label::new("").wrap(true).tone(Tone::Muted),
        Layout::default(),
    );
    let caps = ui.add(
        stage.body,
        Label::new("Caps Lock is on").tone(Tone::Warning),
        Layout::default(),
    );
    let status = ui.add(
        stage.body,
        Label::new("").tone(Tone::Muted),
        Layout::default(),
    );
    stage.spacer(&mut ui);
    let unlock = ui.add(stage.foot, Button::new("Unlock"), Layout::default());
    text_role(&mut ui, unlock, TextRole::Strong);
    ui.set_focus(Some(secret.id()));
    (
        ui,
        Widgets {
            stage,
            prompt,
            secret,
            finger,
            caps,
            status,
            unlock,
        },
    )
}

impl Locker {
    pub fn new(
        loaded: Loaded<Config>,
        component: Component,
        tokens: Tokens,
        user: String,
    ) -> Locker {
        let note = problem_line(&loaded.problems).unwrap_or_default();
        Locker {
            component,
            tokens,
            look: loaded.value.lock,
            user,
            waker: None,
            screens: Vec::new(),
            phase: Phase::Typing,
            failures: 0,
            finger: Finger::Off,
            finger_misses: 0,
            finger_note: String::new(),
            note: (note, Tone::Urgent),
            keyboard: KeyboardState::default(),
            battery: None,
            locked: false,
        }
    }

    fn status_text(&self) -> String {
        let parts: Vec<String> = self
            .keyboard
            .layout
            .iter()
            .cloned()
            .chain(self.battery.as_ref().map(battery_text))
            .collect();
        parts.join("  \u{b7}  ")
    }

    fn prompt_text(&self) -> &'static str {
        match self.finger {
            Finger::Running | Finger::Resting => "Password or fingerprint",
            Finger::Off | Finger::Spent | Finger::Gone => "Password",
        }
    }

    fn render(&self, ui: &mut Ui, w: &Widgets) {
        let typing = self.phase == Phase::Typing;
        w.stage.say(ui, &self.note.0, self.note.1);
        let prompt = self.prompt_text();
        ui.update(w.prompt, |l| l.set_text(prompt));
        let finger = match self.finger {
            Finger::Running | Finger::Resting => self.finger_note.as_str(),
            Finger::Spent => FINGER_SPENT,
            Finger::Off | Finger::Gone => "",
        };
        ui.update(w.finger, |l| l.set_text(finger));
        ui.set_hidden(w.finger, finger.is_empty());
        ui.set_hidden(w.caps, !self.keyboard.caps_lock);
        let status = self.status_text();
        ui.set_hidden(w.status, status.is_empty());
        ui.update(w.status, |l| l.set_text(status));
        ui.set_disabled(w.secret, !typing);
        ui.set_disabled(w.unlock, !typing);
        if typing && ui.focused().is_none() {
            ui.set_focus(Some(w.secret.id()));
        }
    }

    fn render_all(&self, host: &mut Host<'_>) {
        for s in &self.screens {
            if let Some(ui) = host.ui(s.surface) {
                self.render(ui, &s.w);
            }
        }
    }

    fn say(&mut self, host: &mut Host<'_>, text: impl Into<String>, tone: Tone) {
        self.note = (text.into(), tone);
        self.render_all(host);
    }

    fn open(&mut self, host: &mut Host<'_>, output: OutputId) {
        if self.screens.iter().any(|s| s.output == output) {
            return;
        }
        let (mut ui, w) = build(&self.tokens, &self.look, &self.user);
        self.render(&mut ui, &w);
        match host.open(
            WindowSpec::lock("Lock screen", "org.rot.Lock"),
            Some(output),
            ui,
        ) {
            Ok(surface) => self.screens.push(Screen { output, surface, w }),
            Err(e) => {
                eprintln!("{PROGRAM}: cannot cover an output: {e:#}");
                if self.screens.is_empty() {
                    eprintln!(
                        "{PROGRAM}: no output is covered; leaving so the compositor starts a new lock screen"
                    );
                    std::process::exit(1);
                }
            }
        }
    }

    fn close(&mut self, host: &mut Host<'_>, output: OutputId) {
        for s in self.screens.iter().filter(|s| s.output == output) {
            host.close(s.surface);
        }
        self.screens.retain(|s| s.output != output);
    }

    fn tick(&mut self, host: &mut Host<'_>) {
        let mut wait = Duration::from_secs(60);
        for s in &self.screens {
            if let Some(ui) = host.ui(s.surface) {
                wait = s.w.stage.tick(ui);
            }
        }
        if let Some(w) = &self.waker {
            w.send_after(wait, Msg::Tick);
        }
    }

    fn clear_fields(&self, host: &mut Host<'_>) {
        for s in &self.screens {
            if let Some(ui) = host.ui(s.surface) {
                ui.update(s.w.secret, |t| t.set_value(""));
            }
        }
    }

    fn submit(&mut self, host: &mut Host<'_>, surface: SurfaceId) {
        if self.phase != Phase::Typing {
            return;
        }
        let Some(screen) = self.screens.iter().find(|s| s.surface == surface) else {
            return;
        };
        let field = screen.w.secret;
        let Some(secret) = host
            .ui(surface)
            .and_then(|ui| ui.get(field))
            .map(|t| Secret::new(t.value().to_string()))
        else {
            return;
        };
        self.clear_fields(host);
        if secret.is_empty() {
            return;
        }
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let user = self.user.clone();
        let spawned = waker.spawn_job("rot-lock-pam", move || {
            Msg::Password(Box::new(auth::password(&user, secret)))
        });
        match spawned {
            Ok(()) => {
                self.phase = Phase::Checking;
                self.say(host, "Checking\u{2026}", Tone::Muted);
            }
            Err(e) => self.say(
                host,
                format!("Cannot check the password: {e}"),
                Tone::Urgent,
            ),
        }
    }

    fn checked(&mut self, host: &mut Host<'_>, c: Checked) {
        if self.phase == Phase::Unlocking {
            return;
        }
        let failure = match c.result {
            Ok(()) => return self.unlock(host),
            Err(f) => f,
        };
        let text = match failure.kind {
            _ if !c.said.is_empty() => c.said.join(" "),
            Kind::Denied => "Wrong password.".to_string(),
            Kind::Refused => format!("This account cannot sign in: {failure}"),
            Kind::Unavailable | Kind::Error => format!("Cannot check the password: {failure}"),
        };
        if failure.kind == Kind::Denied {
            self.failures += 1;
        }
        match backoff(self.failures) {
            Some(wait) if failure.kind == Kind::Denied => {
                self.phase = Phase::Waiting(Instant::now() + wait, text);
                self.countdown(host);
            }
            _ => {
                self.phase = Phase::Typing;
                self.say(host, text, Tone::Urgent);
            }
        }
    }

    fn countdown(&mut self, host: &mut Host<'_>) {
        let Phase::Waiting(until, reason) = &self.phase else {
            return;
        };
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.phase = Phase::Typing;
            return self.say(host, "", Tone::Muted);
        }
        let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        let text = format!("{reason} Try again in {secs} s.");
        self.say(host, text, Tone::Urgent);
        if let Some(w) = &self.waker {
            w.send_after(left.min(Duration::from_secs(1)), Msg::Countdown);
        }
    }

    fn start_finger(&mut self, host: &mut Host<'_>) {
        if !self.look.fingerprint
            || self.phase == Phase::Unlocking
            || matches!(self.finger, Finger::Spent | Finger::Gone)
        {
            return;
        }
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let user = self.user.clone();
        let spawned = waker.clone().spawn_job("rot-lock-finger", move || {
            let say = waker.clone();
            Msg::Finger(Box::new(auth::finger(&user, move |t| {
                say.send(Msg::FingerSaid(t));
            })))
        });
        self.finger = if spawned.is_ok() {
            Finger::Running
        } else {
            Finger::Gone
        };
        self.render_all(host);
    }

    fn touched(&mut self, host: &mut Host<'_>, t: Touched) {
        if self.phase == Phase::Unlocking {
            return;
        }
        match t.result {
            Ok(()) => self.unlock(host),
            Err(f) if f.kind == Kind::Refused => {
                self.finger = Finger::Gone;
                self.say(
                    host,
                    format!("This account cannot sign in: {f}"),
                    Tone::Urgent,
                );
            }
            Err(_) if t.quick => {
                self.finger = Finger::Gone;
                self.render_all(host);
            }
            Err(_) => {
                self.finger_misses += 1;
                if self.finger_misses >= FINGER_TRIES {
                    self.finger = Finger::Spent;
                    self.render_all(host);
                    return;
                }
                self.finger = Finger::Resting;
                if let Some(w) = &self.waker {
                    w.send_after(FINGER_AGAIN, Msg::FingerAgain);
                }
            }
        }
    }

    fn unlock(&mut self, host: &mut Host<'_>) {
        self.phase = Phase::Unlocking;
        self.clear_fields(host);
        self.render_all(host);
        if self.locked {
            host.unlock_session();
            host.quit();
        }
    }

    fn on_msg(&mut self, host: &mut Host<'_>, m: Msg) {
        match m {
            Msg::Tick => self.tick(host),
            Msg::Countdown => self.countdown(host),
            Msg::Password(c) => self.checked(host, *c),
            Msg::Finger(t) => self.touched(host, *t),
            Msg::FingerSaid(t) => {
                self.finger_note = t;
                self.render_all(host);
            }
            Msg::FingerAgain if self.finger == Finger::Resting => self.start_finger(host),
            Msg::FingerAgain => {}
            Msg::Battery(b) => {
                self.battery = b;
                self.render_all(host);
            }
        }
    }
}

fn watch_battery(waker: Waker) {
    let spawned = std::thread::Builder::new()
        .name("rot-lock-power".into())
        .spawn(move || {
            futures_lite::future::block_on(rot_desktop::abus::supervise_bus(
                PROGRAM,
                "battery",
                true,
                Ok,
                |_| true,
                |conn| {
                    let w = waker.clone();
                    async move {
                        rot_desktop::upower::watch_battery(&conn, PROGRAM, "battery", |b| {
                            w.send(Msg::Battery(b))
                        })
                        .await
                    }
                },
            ));
        });
    if let Err(e) = spawned {
        eprintln!("{PROGRAM}: no battery level: {e}");
    }
}

impl MultiApp for Locker {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        self.waker = Some(waker.clone());
        if let Err(e) = host.lock_session() {
            eprintln!("{PROGRAM}: {e:#}");
            std::process::exit(1);
        }
        watch_battery(waker);
        self.tick(host);
    }

    fn output(&mut self, host: &mut Host<'_>, ev: OutputEvent) {
        match ev {
            OutputEvent::Added(info) => self.open(host, info.id),
            OutputEvent::Removed(id) => self.close(host, id),
            OutputEvent::Changed(_) => {}
        }
    }

    fn session_lock(&mut self, host: &mut Host<'_>, ev: LockEvent) {
        match ev {
            LockEvent::Locked => {
                self.locked = true;
                if self.phase == Phase::Unlocking {
                    self.unlock(host);
                } else {
                    self.start_finger(host);
                }
            }
            LockEvent::Finished if self.locked || self.phase == Phase::Unlocking => host.quit(),
            LockEvent::Finished => {
                eprintln!(
                    "{PROGRAM}: the compositor refused the lock: another lock screen holds the session"
                );
                std::process::exit(1);
            }
        }
    }

    fn keyboard(&mut self, host: &mut Host<'_>, state: &KeyboardState) {
        self.keyboard = state.clone();
        self.render_all(host);
    }

    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event) {
        let Some(s) = self.screens.iter().find(|s| s.surface == surface) else {
            return;
        };
        let (secret, unlock) = (s.w.secret.id(), s.w.unlock.id());
        match e {
            Event::Submitted(w) if w == secret => self.submit(host, surface),
            Event::Clicked(w) if w == unlock => self.submit(host, surface),
            Event::Cancel => self.clear_fields(host),
            _ => {}
        }
    }

    fn message(&mut self, host: &mut Host<'_>, msg: Message) {
        if let Ok(m) = msg.downcast::<Msg>() {
            self.on_msg(host, *m);
        }
    }

    fn surface_closed(&mut self, _host: &mut Host<'_>, surface: SurfaceId) {
        self.screens.retain(|s| s.surface != surface);
    }

    fn theme_changed(&mut self, host: &mut Host<'_>, tokens: &Tokens) {
        self.tokens = tokens.clone();
        for s in &self.screens {
            if let Some(ui) = host.ui(s.surface) {
                ui.set_tokens(tokens);
            }
        }
    }

    fn config_changed(&mut self, host: &mut Host<'_>, texts: LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let look = self.component.reload::<Config>(&texts).value.lock;
        for s in &self.screens {
            if let Some(ui) = host.ui(s.surface) {
                s.w.stage.set_animate(ui, look.animation);
            }
        }
        let start = look.fingerprint && self.finger == Finger::Off && self.locked;
        self.look = look;
        if start {
            self.start_finger(host);
        }
    }
}
