mod disk;
mod intro;
mod locale;
mod packages;
mod progress;
mod review;
mod storage;
mod user;
mod widgets;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::text::{Line, Span};
use rot_install::config::{InstallConfig, StorageChoice, User};
use rot_storage::{Ids, Snapshot};

use crate::flow::disk::{self as plans, Choices};

use crate::engine::{self, Env};
use crate::flow::Screen;
use widgets::dim;

pub struct App {
    pub env: Arc<Env>,
    pub snap: Option<Snapshot>,
    pub snap_error: Option<String>,

    pub ids: Ids,
    pub cfg: InstallConfig,
    pub choice: Option<StorageChoice>,
    pub picks: Choices,
    pub screen: Screen,
    pub error: Option<String>,
    pub quit: bool,
    pub keyboard: String,
    disk: disk::State,
    storage: storage::State,
    packages: packages::State,
    locale: locale::State,
    user: user::State,
    intro: intro::State,
    review: review::State,
    progress: progress::State,
}

impl App {
    fn new(env: Env) -> Result<App> {
        let detected = env.detected();
        let mut app = App::with(env, &detected)?;
        app.read_disks();
        Ok(app)
    }

    fn read_disks(&mut self) {
        if self.env.firstboot {
            return;
        }
        let (snap, error) = match engine::snapshot() {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        self.picks = Choices::new(plans::groups(snap.as_ref(), &self.ids), self.picks.kind);
        self.snap = snap;
        self.snap_error = error;
    }

    fn with(env: Env, detected: &rot_core::hardware::Detected) -> Result<App> {
        let cfg = InstallConfig {
            hostname: "rot".into(),
            user: User {
                name: String::new(),
                full_name: String::new(),
                admin: true,
            },
            locale: "en_US.UTF-8".into(),
            extra_locales: Vec::new(),
            keymap: "us".into(),
            security: Default::default(),
            timezone: "UTC".into(),
            profile: "standard".into(),
            add_groups: BTreeSet::new(),
            remove_groups: BTreeSet::new(),
            exclude_packages: BTreeSet::new(),
            desktop: None,
            multilib: false,
            update_check: true,
            rot_repo: None,
            storage: None,
        };
        let env = Arc::new(env);
        let ids = Ids::generate()?;
        Ok(App {
            picks: Choices::default(),
            packages: packages::State::new(&env, &cfg, detected),
            locale: locale::State::new(&env, &cfg),
            user: user::State::new(&cfg),
            intro: intro::State::default(),
            env,
            snap: None,
            snap_error: None,
            ids,
            cfg,
            choice: None,
            screen: Screen::Welcome,
            error: None,
            keyboard: String::new(),
            quit: false,
            disk: disk::State::default(),
            storage: storage::State::new(),
            review: review::State::default(),
            progress: progress::State::default(),
        })
    }

    pub fn go(&mut self, delta: i32) {
        let Some(next) = self.screen.step(self.env.firstboot, delta) else {
            return;
        };
        self.error = None;
        self.screen = next;
        match self.screen {
            Screen::Kind => {
                self.read_disks();
                if let Some(e) = &self.snap_error {
                    self.error = Some(format!("The disks could not be read: {e}"));
                }
                disk::enter(self);
            }
            Screen::Disk => disk::enter(self),
            Screen::Storage => storage::enter(self),
            Screen::Review => review::enter(self),
            Screen::Progress => progress::enter(self),
            _ => {}
        }
    }

    fn draw(&self, f: &mut Frame) {
        let [head, body, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .areas(f.area());
        let o = Screen::order(self.env.firstboot);
        let n = o.iter().position(|s| *s == self.screen).unwrap_or(0) + 1;
        f.render_widget(
            Line::from(vec![
                Span::styled(" rot ", widgets::selected()),
                Span::raw(format!(
                    "  {}  (step {n} of {}){}",
                    self.screen.title(),
                    o.len(),
                    if self.env.dry_run {
                        "  ·  dry run"
                    } else {
                        ""
                    }
                )),
            ]),
            head,
        );
        match self.screen {
            Screen::Welcome => intro::draw_welcome(self, f, body),
            Screen::Network => intro::draw_network(self, f, body),
            Screen::Kind | Screen::Disk => disk::draw(self, f, body),
            Screen::Storage => storage::draw(self, f, body),
            Screen::Packages => packages::draw(self, f, body),
            Screen::Locale => locale::draw(self, f, body),
            Screen::User => user::draw(self, f, body),
            Screen::Review => review::draw(self, f, body),
            Screen::Progress => progress::draw(self, f, body),
        }
        let keys = match self.screen {
            Screen::Welcome => "Enter start · F10 quit",
            Screen::Network => "Enter continue · F10 quit",
            Screen::Kind | Screen::Disk => "↑↓ choose · Enter continue · Esc back · F10 quit",
            Screen::Storage => {
                "↑↓ field · ←→/Space change · type in text fields · Enter continue · Esc back"
            }
            Screen::Packages => packages::keys(self),
            Screen::Locale => {
                "Tab next list · type to search · ↑↓ choose · Enter continue · Esc back"
            }
            Screen::User => "↑↓/Tab field · Space toggle · Enter continue · Esc back",
            Screen::Review => "type the word shown, Enter · Esc back · F10 quit",
            Screen::Progress => progress::keys(self),
        };
        let mut lines = vec![Line::styled(format!(" {keys}"), dim())];
        if let Some(e) = &self.error {
            lines.insert(0, Line::styled(format!(" {e}"), widgets::bold()));
        }
        f.render_widget(ratatui::widgets::Paragraph::new(lines), foot);
    }

    fn key(&mut self, k: KeyEvent) {
        let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
        if self.screen == Screen::Progress {
            progress::key(self, k, ctrl_c);
            return;
        }
        if k.code == KeyCode::F(10) || ctrl_c {
            self.quit = true;
            return;
        }
        match self.screen {
            Screen::Welcome | Screen::Network => intro::key(self, k),
            Screen::Kind | Screen::Disk => disk::key(self, k),
            Screen::Storage => storage::key(self, k),
            Screen::Packages => packages::key(self, k),
            Screen::Locale => locale::key(self, k),
            Screen::User => user::key(self, k),
            Screen::Review => review::key(self, k),
            Screen::Progress => {}
        }
    }
}

pub fn run(env: Env) -> Result<()> {
    let mut app = App::new(env)?;
    let mut terminal = ratatui::init();
    let r = (|| -> Result<()> {
        while !app.quit {
            terminal.draw(|f| app.draw(f))?;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                app.key(k);
            }
            intro::tick(&mut app);
            progress::tick(&mut app);
        }
        Ok(())
    })();
    ratatui::restore();
    if let Some(msg) = progress::final_message(&app) {
        println!("{msg}");
    }
    r
}
