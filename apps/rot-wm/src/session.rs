//! Session start-up and power: environment export, `rot theme apply`,
//! `[autostart]`, and idle handling (`[idle]`: lock and DPMS timers, lock
//! before sleep, logind `Lock`; outputs come back on with any input).
//!
//! Start-up order, once the Wayland socket and IPC socket exist and the
//! backend has outputs:
//! 1. the session environment ([`crate::spawn::session_env`]) is exported
//!    to the systemd user manager and D-Bus activation (DRM sessions);
//! 2. XWayland starts (if enabled) and `rot theme apply` runs (if `rot`
//!    is installed) — in parallel;
//! 3. when both have finished (or after 5 s, whichever is first) the
//!    `[autostart]` commands run, so they see DISPLAY and fresh theme
//!    files. The environment is exported again once DISPLAY exists.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing::{info, warn};

use crate::idle::{Idle, SLEEP_LOCK_WAIT, SleepLock, Step};
use crate::logind::{self, Logind};
use crate::spawn::{self, EnvInputs};
use crate::state::Rot;

/// Longest the session waits for theme apply / XWayland before autostart.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Startup {
    theme_pid: Option<u32>,
    theme_done: bool,
    xwayland_done: bool,
    autostarted: bool,
    /// Set when the session started (the environment may be exported).
    pub started: bool,
    idle: Idle,
    idle_timer: Option<RegistrationToken>,
    sleep: SleepLock,
    sleep_timer: Option<RegistrationToken>,
    logind: Option<Logind>,
}

impl Rot {
    /// Recompute the children's environment; export it on a real session.
    pub fn update_child_env(&mut self) {
        let cur = &self.c.config.raw.input.cursor;
        let own = std::env::var("XDG_CONFIG_DIRS").ok();
        let env = spawn::session_env(&EnvInputs {
            wayland_display: &self.c.socket_name,
            ipc_sock: self.c.ipc_path.as_deref(),
            xdg_config_dirs: own.as_deref(),
            cursor_theme: &cur.theme,
            cursor_size: cur.size,
            x_display: self.c.x_display,
        });
        if env != self.c.child_env {
            self.c.child_env = env;
            if !self.c.nested && self.c.startup.started {
                spawn::import_environment(&self.c.child_env);
            }
        }
    }

    /// Everything after the backend is up (see the module docs).
    pub fn session_start(&mut self) {
        self.c.startup.started = true;
        self.start_logind();
        // Force one export of the complete environment.
        self.c.child_env.clear();
        self.update_child_env();
        if self.c.config.raw.xwayland.enable {
            crate::xwayland::start(self);
        } else {
            self.c.startup.xwayland_done = true;
        }
        if rot_sys::tools::find("rot").is_some() {
            let argv = ["rot".to_string(), "theme".into(), "apply".into()];
            self.c.startup.theme_pid = spawn::spawn(&argv, &self.c.child_env);
        }
        if self.c.startup.theme_pid.is_none() {
            self.c.startup.theme_done = true;
        }
        let _ = self
            .c
            .handle
            .insert_source(Timer::from_duration(SETTLE_TIMEOUT), |_, _, rot| {
                if !rot.c.startup.autostarted {
                    warn!("theme apply or XWayland still busy after 5 s; running autostart now");
                    rot.c.startup.theme_done = true;
                    rot.c.startup.xwayland_done = true;
                    rot.maybe_autostart();
                }
                TimeoutAction::Drop
            });
        self.maybe_autostart();
        self.reset_idle_timer();
    }

    /// XWayland is ready or failed for good.
    pub fn xwayland_settled(&mut self) {
        if !self.c.startup.xwayland_done {
            self.c.startup.xwayland_done = true;
            self.maybe_autostart();
        }
    }

    /// A child was reaped.
    pub fn child_exited(&mut self, pid: u32) {
        if self.c.startup.theme_pid == Some(pid) {
            self.c.startup.theme_pid = None;
            self.c.startup.theme_done = true;
            // `rot theme apply` may have written new appearance settings.
            if let Ok(c) = crate::theme::load()
                && c != self.c.colors
            {
                self.c.colors = c;
                self.c.theme_commit.increment();
                self.queue_redraw_all();
            }
            self.maybe_autostart();
        }
    }

    fn maybe_autostart(&mut self) {
        let s = &self.c.startup;
        if s.autostarted || !s.theme_done || !s.xwayland_done {
            return;
        }
        self.c.startup.autostarted = true;
        let cmds = self.c.config.autostart.clone();
        if !cmds.is_empty() {
            info!(count = cmds.len(), "running autostart");
        }
        for argv in cmds {
            spawn::spawn(&argv, &self.c.child_env);
        }
    }

    // ---- idle ----------------------------------------------------------

    /// Input happened: remember it (O(1); the timer re-arms itself) and
    /// wake the outputs if they were off.
    pub fn activity(&mut self) {
        self.c.startup.idle.activity(Instant::now());
        if self.c.dpms_off {
            self.set_dpms(true);
        }
    }

    /// (Re)arm the one idle timer from the configuration.
    pub fn reset_idle_timer(&mut self) {
        if let Some(t) = self.c.startup.idle_timer.take() {
            self.c.handle.remove(t);
        }
        let i = &self.c.config.raw.idle;
        self.c.startup.idle.configure(i.lock_after, i.dpms_after);
        if let Some(l) = &self.c.startup.logind {
            l.set_hold(i.lock_before_sleep);
        }
        if !self.c.startup.idle.enabled() {
            return;
        }
        // Fires once now to compute the first deadline, then re-arms itself.
        let token = self
            .c
            .handle
            .insert_source(Timer::immediate(), |_, _, rot| {
                let inhibited = !rot.c.idle_inhibitors.is_empty();
                let v = rot.c.startup.idle.tick(
                    Instant::now(),
                    inhibited,
                    rot.c.lock.is_locked(),
                    rot.c.dpms_off,
                );
                if v.lock {
                    rot.spawn_lock();
                }
                if v.dpms_off {
                    rot.set_dpms(false);
                }
                TimeoutAction::ToDuration(v.next)
            });
        self.c.startup.idle_timer = token.ok();
    }

    /// Run `idle.lock_command` (unless the session is already locked).
    pub fn spawn_lock(&mut self) {
        if !self.c.lock.may_spawn_locker() {
            return;
        }
        if self.c.lock.is_locked() {
            info!("the session is locked without a locker; starting a new one");
        } else {
            info!("locking the session");
        }
        spawn::spawn(&self.c.config.lock_command, &self.c.child_env);
    }

    // ---- logind --------------------------------------------------------

    fn start_logind(&mut self) {
        if self.c.nested {
            return;
        }
        let (tx, rx) = smithay::reexports::calloop::channel::channel();
        let hold = self.c.config.raw.idle.lock_before_sleep;
        let src = self.c.handle.insert_source(rx, |ev, _, rot| {
            if let smithay::reexports::calloop::channel::Event::Msg(m) = ev {
                rot.logind_msg(m);
            }
        });
        if src.is_ok() {
            self.c.startup.logind = Logind::start(tx, hold);
        }
        // The lock confirmation (every output showed a locked frame) ends
        // the wait of a suspend.
        let (ping, source) = match smithay::reexports::calloop::ping::make_ping() {
            Ok(p) => p,
            Err(_) => return,
        };
        if self
            .c
            .handle
            .insert_source(source, |_, _, rot| {
                let step = rot.c.startup.sleep.lock_confirmed();
                rot.sleep_step(step);
            })
            .is_ok()
        {
            self.c.lock.set_ping(ping);
        }
    }

    fn logind_msg(&mut self, m: logind::Msg) {
        match m {
            logind::Msg::Lock => self.spawn_lock(),
            logind::Msg::Sleep(start) => {
                let enabled = self.c.config.raw.idle.lock_before_sleep;
                let step = self.c.startup.sleep.prepare(
                    start,
                    enabled,
                    self.c.lock.is_locked(),
                    self.c.lock.is_confirmed(),
                );
                self.sleep_step(step);
            }
        }
    }

    fn sleep_step(&mut self, step: Step) {
        if step.spawn {
            self.spawn_lock();
        }
        if step.arm_timeout {
            if let Some(t) = self.c.startup.sleep_timer.take() {
                self.c.handle.remove(t);
            }
            self.c.startup.sleep_timer = self
                .c
                .handle
                .insert_source(Timer::from_duration(SLEEP_LOCK_WAIT), |_, _, rot| {
                    rot.c.startup.sleep_timer = None;
                    let step = rot.c.startup.sleep.timeout();
                    rot.sleep_step(step);
                    TimeoutAction::Drop
                })
                .ok();
        }
        if step.release {
            if let Some(t) = self.c.startup.sleep_timer.take() {
                self.c.handle.remove(t);
            }
            if let Some(l) = &self.c.startup.logind {
                l.release();
            }
        }
    }

    /// Power every output on or off (`dpms on|off` action, idle timeout).
    pub fn set_dpms(&mut self, on: bool) {
        if self.c.dpms_off == !on {
            return;
        }
        self.c.dpms_off = !on;
        info!(on, "output power");
        if !on {
            // Dark outputs show nothing: a pending lock is safe to confirm.
            let outs: Vec<_> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
            for o in outs {
                self.c.lock.rendered(&o);
            }
        }

        crate::backend::set_power(self, on);
        self.sync_suspended();
        if on {
            self.c.startup.idle.activity(Instant::now());
            self.queue_redraw_all();
        }
    }
}
