//! `rot-clock --ring alarm|timer <id>`: what a systemd unit runs when an alarm
//! or timer is due. No window and no toolkit: a notification with Stop and
//! Snooze, `pw-play` in a loop until the user answers or `ring_minutes`
//! pass.

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rot_desktop::notify::{self, Notification, Urgency};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::config::{self, Config};
use crate::moment::clock_text;
use crate::state::{State, Store, valid_id};
use crate::units::{self, Op};

const APP: &str = "Rot Clock";
const STOP: &str = "stop";
const SNOOZE: &str = "snooze";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Alarm,
    Timer,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "alarm" => Some(Kind::Alarm),
            "timer" => Some(Kind::Timer),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Alarm => "alarm",
            Kind::Timer => "timer",
        }
    }
}

/// What is ringing.
#[derive(Debug, PartialEq, Eq)]
struct Ringing {
    summary: String,
    body: String,
    snooze_minutes: u32,
    ring_minutes: u32,
    /// A one-shot alarm: its timer is turned off.
    once: bool,
}

/// Mark the alarm or timer as having rung, and say what rings. `None` when
/// no such alarm or timer exists (a stale unit).
fn take(s: &mut State, kind: Kind, id: &str, cfg: &Config) -> Option<Ringing> {
    match kind {
        Kind::Alarm => {
            let a = s.alarm_mut(id)?;
            let once = a.days.is_empty();
            if once {
                a.enabled = false;
            }
            Some(Ringing {
                summary: a.title().to_owned(),
                body: clock_text(a.hour, a.minute, 0, cfg.time_format(), false),
                snooze_minutes: a.snooze_minutes,
                ring_minutes: a.ring_minutes,
                once,
            })
        }
        Kind::Timer => {
            let t = s.timer_mut(id)?;
            t.finish();
            Some(Ringing {
                summary: t.title(),
                body: "Time is up.".to_owned(),
                snooze_minutes: cfg.clock.snooze_minutes,
                ring_minutes: cfg.clock.ring_minutes,
                once: false,
            })
        }
    }
}

/// The sound player, if installed.
pub fn player() -> Option<PathBuf> {
    rot_sys::tools::find("pw-play")
}

/// `pw-play <file>` in a loop on a thread until stopped.
struct Sound {
    cancel: CancelToken,
    thread: Option<JoinHandle<()>>,
}

impl Sound {
    fn start(file: &str) -> Option<Sound> {
        let player = player()?;
        let cancel = CancelToken::new();
        let (token, file) = (cancel.clone(), file.to_owned());
        let thread = std::thread::Builder::new()
            .name("ring-sound".into())
            .spawn(move || {
                while !token.is_cancelled() {
                    let run = Cmd::path(&player)
                        .arg(&file)
                        .own_process_group()
                        .capture(&token);
                    match run {
                        Ok(f) if f.success() || f.cancelled => {}
                        Ok(f) => {
                            eprintln!("rot-clock: {}", f.describe_failure("pw-play"));
                            break;
                        }
                        Err(e) => {
                            eprintln!("rot-clock: cannot run pw-play: {e:#}");
                            break;
                        }
                    }
                }
            })
            .ok()?;
        Some(Sound {
            cancel,
            thread: Some(thread),
        })
    }

    fn stop(mut self) {
        self.cancel.cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn run(kind: Kind, id: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("{id:?} is not an alarm or timer id");
    }
    let cfg = config::load().unwrap_or_else(|e| {
        eprintln!("rot-clock: {e:#}: using the defaults");
        Config::default()
    });
    let mut store = Store::open()?;
    let (_, ringing) = store
        .update(|s| take(s, kind, id, &cfg))
        .context("cannot update the state")?;
    let Some(r) = ringing else {
        bail!(
            "there is no {} {id}; remove the stale unit with: systemctl --user disable --now rot-{}-{id}.timer",
            kind.name(),
            kind.name()
        );
    };
    if r.once {
        let dir = units::user_dir()?;
        for e in units::apply(&dir, &[Op::Disable(id.to_owned())]) {
            eprintln!("rot-clock: {e}");
        }
    }
    let sound = Sound::start(&cfg.clock.sound);
    if sound.is_none() {
        eprintln!("rot-clock: pw-play was not found: ringing without sound");
    }
    let limit = Duration::from_secs(u64::from(r.ring_minutes) * 60);
    let note = Notification::new(APP, &r.summary)
        .body(&r.body)
        .icon("appointment-soon")
        .action(STOP, "Stop")
        .action(SNOOZE, "Snooze")
        .urgency(Urgency::Critical)
        .resident(true)
        .timeout_ms(0);
    let answer = match notify::show_and_wait(&note, limit) {
        Ok((nid, answer)) => {
            if let Some(s) = sound {
                s.stop();
            }
            let _ = notify::close(nid);
            answer
        }
        Err(e) => {
            // No notification server: only the sound tells the user.
            eprintln!("rot-clock: cannot show the notification: {e:#}");
            let _ = rot_sys::cancel::CancelToken::new().wait_timeout(limit);
            if let Some(s) = sound {
                s.stop();
            }
            None
        }
    };
    if answer.as_deref() == Some(SNOOZE) {
        units::start_snooze(kind.name(), id, r.snooze_minutes, &r.summary)
            .context("cannot snooze")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Alarm, Day, Timer};

    fn state() -> State {
        State {
            alarms: vec![
                Alarm {
                    id: "01".into(),
                    hour: 6,
                    minute: 5,
                    label: "Gym".into(),
                    snooze_minutes: 7,
                    ring_minutes: 2,
                    date: Some("2026-12-10".into()),
                    ..Alarm::default()
                },
                Alarm {
                    id: "02".into(),
                    days: vec![Day::Mon],
                    ..Alarm::default()
                },
            ],
            timers: vec![Timer {
                running: true,
                deadline: 5,
                ..Timer::new("03".into(), String::new(), 300)
            }],
            ..State::default()
        }
    }

    #[test]
    fn a_one_shot_alarm_turns_itself_off() {
        let (mut s, cfg) = (state(), Config::default());
        let r = take(&mut s, Kind::Alarm, "01", &cfg).unwrap();
        assert!(r.once);
        assert_eq!(
            (r.summary.as_str(), r.snooze_minutes, r.ring_minutes),
            ("Gym", 7, 2)
        );
        assert!(!s.alarms[0].enabled);
    }

    #[test]
    fn a_repeating_alarm_stays_on() {
        let (mut s, cfg) = (state(), Config::default());
        let r = take(&mut s, Kind::Alarm, "02", &cfg).unwrap();
        assert!(!r.once);
        assert_eq!(r.summary, "Alarm");
        assert!(s.alarms[1].enabled);
    }

    #[test]
    fn a_timer_rings_once_and_stops() {
        let (mut s, cfg) = (state(), Config::default());
        let r = take(&mut s, Kind::Timer, "03", &cfg).unwrap();
        assert_eq!(r.summary, "5 min");
        assert_eq!(r.ring_minutes, cfg.clock.ring_minutes);
        assert!(!s.timers[0].running);
        assert_eq!(s.timers[0].remaining_secs, 0);
    }

    #[test]
    fn unknown_ids_ring_nothing() {
        let (mut s, cfg) = (state(), Config::default());
        assert_eq!(take(&mut s, Kind::Alarm, "ff", &cfg), None);
        assert_eq!(take(&mut s, Kind::Timer, "01", &cfg), None);
        assert_eq!(Kind::parse("timer"), Some(Kind::Timer));
        assert_eq!(Kind::parse("snooze"), None);
    }
}
