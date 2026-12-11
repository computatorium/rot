use std::time::{Duration, Instant};

use rot_sys::process::Reaped;
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing::{info, warn};

use crate::config::OnScreenKeyboard;
use crate::idle::{Idle, SleepLock, Step};
use crate::logind::{self, Logind};
use crate::spawn::{self, EnvInputs};
use crate::state::Rot;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

const RELOCK_WAIT: Duration = Duration::from_secs(2);

const CLEAN_EVERY: Duration = Duration::from_secs(6 * 3600);

const LOCATION_AGENT: &str = "/usr/lib/geoclue-2.0/demos/agent";

#[derive(Default)]
pub struct Startup {
    theme_pid: Option<u32>,
    theme_done: bool,
    xwayland_done: bool,
    autostarted: bool,
    target_started: bool,
    greeter_pid: Option<u32>,
    pub greeter_failed: bool,

    pub started: bool,
    idle: Idle,
    idle_timer: Option<RegistrationToken>,
    sleep: SleepLock,
    relock_timer: Option<RegistrationToken>,
    logind: Option<Logind>,
    reader_pid: Option<u32>,
    agent_pid: Option<u32>,
    osk_pid: Option<u32>,
    method_pid: Option<u32>,
    osk_choice: OnScreenKeyboard,
    clean_timer: Option<RegistrationToken>,
}

impl Rot {
    pub fn update_child_env(&mut self) {
        let cur = &self.c.config.raw.input.cursor;
        let own = rot_sys::fsutil::xdg_config_dirs_raw();
        let env = spawn::session_env(&EnvInputs {
            wayland_display: &self.c.socket_name,
            ipc_sock: self.c.ipc_path.as_deref(),
            xdg_config_dirs: own.as_deref(),
            cursor_theme: &cur.theme,
            cursor_size: cur.size,
            x_display: self.c.x_display.filter(|_| self.c.x_published),
            x_scale: self
                .c
                .config
                .raw
                .xwayland
                .enable
                .then(|| crate::xwayland::effective_scale(&self.c)),
            input_method: self.c.config.raw.input.method,
        });
        if env != self.c.child_env {
            self.c.child_env = env;
            if self.c.startup.target_started {
                spawn::import_environment(self.c.child_env.clone());
            }
        }
    }

    pub fn session_start(&mut self) {
        self.c.startup.started = true;
        self.start_logind();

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
        self.reset_night_light();
        self.reset_session_helpers();
        self.start_privacy_clean();
    }

    pub fn reset_session_helpers(&mut self) {
        if !self.c.startup.started {
            return;
        }
        let want_reader = self.c.config.raw.accessibility.screen_reader;
        let want_agent = self.c.config.raw.privacy.location;
        let method = self.c.config.raw.input.method.program();
        let env = self.c.child_env.clone();
        let s = &mut self.c.startup;
        toggle(
            &mut s.method_pid,
            method.is_some(),
            method.unwrap_or_default(),
            &env,
        );
        toggle(&mut s.reader_pid, want_reader, "orca", &env);
        toggle(&mut s.agent_pid, want_agent, LOCATION_AGENT, &env);
        let choice = self.c.config.raw.accessibility.on_screen_keyboard;
        if choice != self.c.startup.osk_choice {
            self.c.startup.osk_choice = choice;
            self.set_osk(Some(choice != OnScreenKeyboard::Off));
        }
    }

    pub fn set_osk(&mut self, on: Option<bool>) {
        let program = match self.c.startup.osk_choice {
            OnScreenKeyboard::Off => OnScreenKeyboard::Wvkbd,
            other => other,
        }
        .program();
        let want = on.unwrap_or(self.c.startup.osk_pid.is_none());
        let env = self.c.child_env.clone();
        toggle(&mut self.c.startup.osk_pid, false, "", &env);
        if let (true, Some(program)) = (want, program) {
            toggle(&mut self.c.startup.osk_pid, true, program, &env);
        }
    }

    fn start_privacy_clean(&mut self) {
        if rot_sys::tools::find("rot").is_none() {
            return;
        }
        self.c.startup.clean_timer = self
            .c
            .handle
            .insert_source(Timer::immediate(), |_, _, rot| {
                let argv = ["rot".to_string(), "privacy".into(), "clean".into()];
                spawn::spawn(&argv, &rot.c.child_env);
                TimeoutAction::ToDuration(CLEAN_EVERY)
            })
            .ok();
    }

    pub fn xwayland_settled(&mut self) {
        if !self.c.startup.xwayland_done {
            self.c.startup.xwayland_done = true;
            self.maybe_autostart();
        }
    }

    fn stop(&mut self) {
        self.c.exiting = true;
        self.c.signal.stop();
    }

    pub fn session_end(&mut self) {
        if self.c.startup.target_started {
            self.c.startup.target_started = false;
            spawn::stop_session();
        }
    }

    pub fn child_exited(&mut self, exited: Reaped) {
        let pid = exited.pid;
        if self.c.lock.locker_pid() == Some(pid) {
            self.c.lock.set_locker_pid(None);
            if self.c.lock.is_locked() {
                self.arm_relock();
            }
        }
        if self.c.startup.greeter_pid == Some(pid) {
            info!(success = exited.success, "greeter exited");
            self.c.startup.greeter_failed = !exited.success;
            self.stop();
        }
        for slot in [
            &mut self.c.startup.reader_pid,
            &mut self.c.startup.agent_pid,
            &mut self.c.startup.osk_pid,
            &mut self.c.startup.method_pid,
        ] {
            if *slot == Some(pid) {
                *slot = None;
            }
        }
        if self.c.startup.theme_pid == Some(pid) {
            self.c.startup.theme_pid = None;
            self.c.startup.theme_done = true;

            if let Ok(look) = crate::theme::load() {
                self.set_look(look);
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
        if self.c.config_paths.greeter.is_some() {
            let pid = self
                .c
                .config
                .autostart
                .first()
                .and_then(|argv| spawn::spawn_client(argv, &self.c.child_env));
            self.c.startup.greeter_pid = pid;
            if pid.is_none() {
                self.c.startup.greeter_failed = true;
                self.stop();
            }
            return;
        }
        self.c.startup.target_started = true;
        spawn::start_session(self.c.child_env.clone());
        let cmds = self.c.config.autostart.clone();
        if !cmds.is_empty() {
            info!(count = cmds.len(), "running autostart");
        }
        for argv in cmds {
            spawn::spawn(&argv, &self.c.child_env);
        }
    }

    pub fn start_added_autostart(&mut self, old: &[Vec<String>]) {
        let s = &self.c.startup;
        if !s.autostarted || self.c.config_paths.greeter.is_some() {
            return;
        }
        let added: Vec<Vec<String>> = self
            .c
            .config
            .autostart
            .iter()
            .filter(|argv| !old.contains(argv))
            .cloned()
            .collect();
        for argv in added {
            spawn::spawn(&argv, &self.c.child_env);
        }
    }

    pub fn activity(&mut self) {
        self.c.startup.idle.activity(Instant::now());
        if self.c.dpms_off {
            self.set_dpms(true);
        }
    }

    pub fn reset_idle_timer(&mut self) {
        if let Some(t) = self.c.startup.idle_timer.take() {
            self.c.handle.remove(t);
        }
        let i = &self.c.config.raw.idle;
        self.c.startup.idle.configure(
            i.lock_after,
            i.dpms_after,
            [i.suspend_after_battery, i.suspend_after_ac],
        );
        if let Some(l) = &self.c.startup.logind {
            l.set_hold(i.lock_before_sleep);
        }
        if !self.c.startup.idle.enabled() {
            return;
        }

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
                if let (Some(idle), Some(l)) = (v.suspend, &rot.c.startup.logind) {
                    let i = &rot.c.config.raw.idle;
                    l.suspend_if_due(idle.as_secs(), i.suspend_after_battery, i.suspend_after_ac);
                }
                TimeoutAction::ToDuration(v.next)
            });
        self.c.startup.idle_timer = token.ok();
    }

    pub fn spawn_lock(&mut self) {
        let locked = self.c.lock.is_locked();
        if self.c.lock.locker_pid().is_some() {
            self.hold_lock();
            return;
        }
        if self.c.lock.has_live_locker() {
            return;
        }
        if locked {
            info!("the session is locked without a lock screen; starting one");
        } else {
            info!("locking the session");
        }
        match spawn::spawn(&self.c.config.lock_command, &self.c.child_env) {
            Some(pid) => {
                self.c.lock.set_locker_pid(Some(pid));
                self.hold_lock();
            }
            None if locked => self.arm_relock(),
            None => warn!("the lock command did not start; the session stays unlocked"),
        }
    }

    pub fn arm_relock(&mut self) {
        if self.c.startup.relock_timer.is_some() {
            return;
        }
        self.c.startup.relock_timer = self
            .c
            .handle
            .insert_source(Timer::from_duration(RELOCK_WAIT), |_, _, rot| {
                rot.c.startup.relock_timer = None;
                if rot.c.lock.is_locked() && !rot.c.lock.has_live_locker() {
                    rot.spawn_lock();
                }
                TimeoutAction::Drop
            })
            .ok();
    }

    pub fn sync_lock_hint(&self) {
        if let Some(l) = &self.c.startup.logind {
            l.set_locked(self.c.lock.is_locked());
        }
    }

    fn start_logind(&mut self) {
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
                if !start {
                    crate::backend::udev::woke(self);
                    self.activity();
                }
            }
        }
    }

    fn sleep_step(&mut self, step: Step) {
        if step.spawn {
            self.spawn_lock();
        }
        if step.release
            && let Some(l) = &self.c.startup.logind
        {
            l.release();
        }
    }

    pub fn set_dpms(&mut self, on: bool) {
        if self.c.dpms_off == !on {
            return;
        }
        self.c.dpms_off = !on;
        info!(on, "output power");
        if !on {
            let outs: Vec<_> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
            for o in outs {
                self.c.lock.rendered(&o);
            }
        }

        crate::backend::udev::set_power(self, on);
        self.sync_suspended();
        if on {
            self.c.startup.idle.activity(Instant::now());
            self.queue_redraw_all();
        }
    }
}

fn toggle(pid: &mut Option<u32>, want: bool, program: &str, env: &[(String, String)]) {
    match (want, *pid) {
        (true, None) => *pid = spawn::spawn(&[program.to_string()], env),
        (false, Some(p)) => {
            let _ = rot_sys::signal::send(p, rot_sys::signal::Signal::Term);
            *pid = None;
        }
        _ => {}
    }
}
