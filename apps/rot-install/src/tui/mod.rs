//! The terminal installer: one [`App`] state machine, one module per
//! screen, shared widgets. The UI thread never blocks: installation runs on
//! a worker thread and reports through a channel.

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

use crate::engine::Env;
use widgets::{ACCENT, dim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Network,
    Disk,
    Storage,
    Packages,
    Locale,
    User,
    Review,
    Progress,
}

impl Screen {
    fn title(self) -> &'static str {
        match self {
            Screen::Welcome => "Welcome",
            Screen::Network => "Network",
            Screen::Disk => "Where to install",
            Screen::Storage => "File system, encryption, swap",
            Screen::Packages => "Profile, desktop and software",
            Screen::Locale => "Language, keyboard, time zone",
            Screen::User => "User and computer name",
            Screen::Review => "Review",
            Screen::Progress => "Installation",
        }
    }
}

pub struct App {
    pub env: Arc<Env>,
    pub snap: Option<Snapshot>,
    pub snap_error: Option<String>,
    /// Identifiers for everything Rot creates, fixed for this session.
    pub ids: Ids,
    pub cfg: InstallConfig,
    pub choice: Option<StorageChoice>,
    pub screen: Screen,
    pub error: Option<String>,
    pub quit: bool,
    disk: disk::State,
    storage: storage::State,
    packages: packages::State,
    locale: locale::State,
    user: user::State,
    review: review::State,
    progress: progress::State,
}

impl App {
    fn new(env: Env) -> Result<App> {
        let (snap, snap_error) = if env.firstboot {
            (None, None)
        } else {
            match env.snapshot() {
                Ok(s) => (Some(s), None),
                Err(e) => (None, Some(format!("{e:#}"))),
            }
        };
        let detected = env.detected();
        App::with(env, snap, snap_error, &detected)
    }

    fn with(
        env: Env,
        snap: Option<Snapshot>,
        snap_error: Option<String>,
        detected: &rot_core::hardware::Detected,
    ) -> Result<App> {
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
        Ok(App {
            packages: packages::State::new(&env, &cfg, detected),
            locale: locale::State::new(&env, &cfg),
            user: user::State::new(&cfg),
            env,
            snap,
            snap_error,
            ids: Ids::generate()?,
            cfg,
            choice: None,
            screen: Screen::Welcome,
            error: None,
            quit: false,
            disk: disk::State::default(),
            storage: storage::State::new(),
            review: review::State::default(),
            progress: progress::State::default(),
        })
    }

    fn order(&self) -> Vec<Screen> {
        use Screen::*;
        if self.env.firstboot {
            vec![Welcome, Network, Packages, Locale, User, Review, Progress]
        } else {
            vec![
                Welcome, Network, Disk, Storage, Packages, Locale, User, Review, Progress,
            ]
        }
    }

    /// Go to the next (`+1`) or previous (`-1`) screen.
    pub fn go(&mut self, delta: i32) {
        let o = self.order();
        let i = o.iter().position(|s| *s == self.screen).unwrap_or(0) as i32 + delta;
        if i < 0 || i >= o.len() as i32 {
            return;
        }
        self.error = None;
        self.screen = o[i as usize];
        match self.screen {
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
        let o = self.order();
        let n = o.iter().position(|s| *s == self.screen).unwrap_or(0) + 1;
        f.render_widget(
            Line::from(vec![
                Span::styled(" rot ", widgets::selected()),
                Span::raw(format!(
                    "  {}  ({n}/{}){}",
                    self.screen.title(),
                    o.len(),
                    if self.env.dry_run {
                        "  — dry run"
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
            Screen::Disk => disk::draw(self, f, body),
            Screen::Storage => storage::draw(self, f, body),
            Screen::Packages => packages::draw(self, f, body),
            Screen::Locale => locale::draw(self, f, body),
            Screen::User => user::draw(self, f, body),
            Screen::Review => review::draw(self, f, body),
            Screen::Progress => progress::draw(self, f, body),
        }
        let keys = match self.screen {
            Screen::Welcome | Screen::Network => "Enter continue · F10 quit",
            Screen::Disk => "↑↓ choose · Enter continue · Esc back · F10 quit",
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
            lines.insert(
                0,
                Line::styled(format!(" {e}"), ratatui::style::Style::new().fg(ACCENT)),
            );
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
            Screen::Disk => disk::key(self, k),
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use rot_core::catalog::{BUILTIN, Catalog};
    use rot_core::hardware::{Detected, Rules};
    use rot_install::config::Facts;
    use rot_storage::{Firmware, Mode};
    use rot_sys::hw::system::Platform;

    pub(crate) fn app() -> App {
        let env = Env {
            catalog: Catalog::parse(BUILTIN).unwrap(),
            rules: Rules::parse(rot_core::hardware::BUILTIN).unwrap(),
            facts: Facts {
                platform: "pc".into(),
                locales: ["en_US.UTF-8".to_string(), "de_DE.UTF-8".into()].into(),
                charsets: Default::default(),
                timezones: ["UTC".to_string(), "Europe/Berlin".into()].into(),
                keymaps: ["us".to_string(), "de-latin1".into()].into(),
            },
            live_pacman_conf: "[options]\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n".into(),
            dry_run: true,
            firstboot: false,
            log_path: "/nonexistent/rot-install.log".into(),
            rot_repo: Some("file:///opt/rot/repo".into()),
        };
        let snap = Snapshot::from_lsblk_json(
            include_str!("../../../../crates/rot-storage/tests/fixtures/nvme_empty.json"),
            Platform::Pc,
            Firmware::Uefi,
        )
        .unwrap();
        // An NVIDIA Turing GPU: the open driver is recommended.
        let detected = Detected {
            gpus: vec![(0x10de, 0x1e84)],
            ..Detected::default()
        };
        App::with(env, Some(snap), None, &detected).unwrap()
    }

    pub(crate) fn render(app: &App) -> String {
        let mut t = Terminal::new(TestBackend::new(110, 36)).unwrap();
        t.draw(|f| app.draw(f)).unwrap();
        t.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
        render(app);
    }

    fn typ(app: &mut App, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    #[test]
    fn full_flow_to_review() {
        let mut a = app();
        render(&a);
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Network);
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Disk);
        assert!(render(&a).contains("Erase /dev/nvme0n1"));
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Storage, "{:?}", a.error);
        assert!(matches!(
            a.choice.as_ref().map(|c| &c.mode),
            Some(Mode::Erase { .. })
        ));
        // Encrypt, with a passphrase typed twice.
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Char(' '));
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Down);
        typ(&mut a, "longpassphrase");
        press(&mut a, KeyCode::Down);
        typ(&mut a, "longpassphrase");
        assert!(!render(&a).contains("longpassphrase"), "masked");
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Packages, "{:?}", a.error);
        let screen = render(&a);
        assert!(
            screen.contains("Recommended for this hardware (preselected): nvidia-open"),
            "{screen}"
        );
        assert!(a.packages_chosen().contains("nvidia-open"));
        // Open the kernel group (the category heading is skipped) and leave
        // out its second package.
        for _ in 0..4 {
            press(&mut a, KeyCode::Down);
        }
        press(&mut a, KeyCode::Enter);
        assert!(render(&a).contains("linux-firmware"));
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Char(' '));
        press(&mut a, KeyCode::Esc);
        press(&mut a, KeyCode::Char('c'));
        assert_eq!(a.screen, Screen::Locale, "{:?}", a.error);
        assert!(a.cfg.exclude_packages.contains("linux-firmware"));
        typ(&mut a, "de_");
        press(&mut a, KeyCode::Tab);
        press(&mut a, KeyCode::Tab);
        typ(&mut a, "berlin");
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.cfg.locale, "de_DE.UTF-8");
        assert_eq!(a.cfg.timezone, "Europe/Berlin");
        assert_eq!(a.screen, Screen::User);
        typ(&mut a, "Ada");
        press(&mut a, KeyCode::Down);
        typ(&mut a, "ada");
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Down);
        typ(&mut a, "pw");
        press(&mut a, KeyCode::Down);
        typ(&mut a, "px");
        press(&mut a, KeyCode::Enter);
        assert!(a.error.as_deref().unwrap().contains("differ"));
        press(&mut a, KeyCode::Backspace);
        typ(&mut a, "w");
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Review, "{:?}", a.error);
        let p = a
            .review
            .prepared
            .as_ref()
            .unwrap_or_else(|| panic!("{}", render(&a)));
        assert_eq!(p.confirm_word(), "erase");
        assert!(render(&a).contains("ERASE everything on /dev/nvme0n1"));
        let all = a.review.lines.join("\n");
        assert!(
            all.contains(&format!("Plan digest: {}", &p.digest[..12]))
                && all.contains("systemd-boot")
                && all.contains("Encrypt the root partition"),
            "{all}"
        );
        typ(&mut a, "install");
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.screen, Screen::Review, "the wrong word does not start");
    }

    impl App {
        fn packages_chosen(&self) -> BTreeSet<String> {
            let mut cfg = self.cfg.clone();
            self.packages.apply(&self.env, &mut cfg);
            cfg.groups(&self.env.catalog).into_iter().collect()
        }
    }
}
