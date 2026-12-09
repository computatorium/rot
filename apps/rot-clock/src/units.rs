//! Alarms and timers as systemd user units, so they fire with the window
//! closed: no resident daemon.
//!
//! * An enabled alarm is `~/.config/systemd/user/rot-alarm-<id>.timer` and
//!   `.service`, owned by the user and by this app.
//! * A running timer (and a snooze) is a transient unit made with
//!   `systemd-run --user`; pausing stops it.
//!
//! Everything that decides what the files say is a pure function ([`timer_text`],
//! [`service_text`], [`plan`]); the `systemctl` calls are at the end.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::state::{Alarm, Day, valid_id};

pub const ALARM_PREFIX: &str = "rot-alarm-";
const HEADER: &str = "# Managed by Rot Clock: changes made here are overwritten.\n";

/// The installed binary the units run.
pub const EXE: &str = "/usr/bin/rot-clock";

/// The program the units run: the packaged one, else this one (a build that
/// is not installed).
pub fn exe() -> String {
    if Path::new(EXE).exists() {
        return EXE.to_owned();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| EXE.to_owned())
}

pub fn alarm_unit(id: &str) -> String {
    format!("{ALARM_PREFIX}{id}")
}

pub fn timer_unit(id: &str) -> String {
    format!("rot-timer-{id}")
}

pub fn snooze_unit(id: &str) -> String {
    format!("rot-snooze-{id}")
}

/// The `OnCalendar=` of an alarm: `Mon,Tue *-*-* 07:30:00`, every day
/// `*-*-* 07:30:00`, or the date of a one-shot alarm. `None` for a one-shot
/// alarm without a date.
pub fn on_calendar(a: &Alarm) -> Option<String> {
    let time = format!("{:02}:{:02}:00", a.hour, a.minute);
    let mut days = a.days.clone();
    days.sort();
    days.dedup();
    match days.len() {
        0 => a.once_date().map(|d| format!("{d} {time}")),
        7 => Some(format!("*-*-* {time}")),
        _ => {
            let names: Vec<&str> = days.iter().map(|d| Day::systemd(*d)).collect();
            Some(format!("{} *-*-* {time}", names.join(",")))
        }
    }
}

/// `%` starts a specifier in unit files.
fn escape_specifiers(s: &str) -> String {
    s.replace('%', "%%")
}

/// A program path as `ExecStart=` reads it.
fn exec_word(s: &str) -> String {
    let s = escape_specifiers(s);
    if s.chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '\\')
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s
    }
}

/// The text of `rot-alarm-<id>.timer`; `None` when the alarm has no time to
/// ring at.
pub fn timer_text(a: &Alarm, wake_system: bool) -> Option<String> {
    Some(format!(
        "{HEADER}[Unit]\nDescription=Rot Clock alarm: {}\n\n[Timer]\nOnCalendar={}\nPersistent=false\nAccuracySec=1s\nWakeSystem={}\n\n[Install]\nWantedBy=timers.target\n",
        escape_specifiers(a.title()),
        on_calendar(a)?,
        if wake_system { "true" } else { "false" },
    ))
}

/// The text of `rot-alarm-<id>.service`.
pub fn service_text(a: &Alarm, exe: &str) -> String {
    format!(
        "{HEADER}[Unit]\nDescription=Rot Clock alarm {id}\n\n[Service]\nType=oneshot\nExecStart={} --ring alarm {id}\n",
        exec_word(exe),
        id = a.id,
    )
}

/// What the user unit directory holds that belongs to alarms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Existing {
    /// File name → text, for `rot-alarm-*.timer` and `.service`.
    pub files: BTreeMap<String, String>,
    /// Ids whose timer is enabled (linked in `timers.target.wants`).
    pub enabled: BTreeSet<String>,
}

/// One step of bringing the unit files in line with the alarms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// `systemctl --user disable --now` (before the files go).
    Disable(String),
    Remove(String),
    Write {
        file: String,
        text: String,
    },
    /// `systemctl --user enable --now` (after the reload).
    Enable(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub ops: Vec<Op>,
    /// One line per alarm that was added, changed or removed.
    pub notes: Vec<String>,
}

/// The id of an alarm unit file name (`rot-alarm-<id>.timer`).
fn file_id(file: &str) -> Option<&str> {
    let id = file
        .strip_prefix(ALARM_PREFIX)?
        .strip_suffix(".timer")
        .or_else(|| file.strip_prefix(ALARM_PREFIX)?.strip_suffix(".service"))?;
    valid_id(id).then_some(id)
}

/// What to do so that exactly the enabled alarms have unit files, with the
/// text they should have, and are enabled. Files of alarms that are off or
/// gone are removed; alarm units nobody owns are reported.
pub fn plan(alarms: &[Alarm], wake_system: bool, exe: &str, existing: &Existing) -> Plan {
    let wanted: Vec<(&Alarm, String)> = alarms
        .iter()
        .filter(|a| a.enabled)
        .filter_map(|a| timer_text(a, wake_system).map(|t| (a, t)))
        .collect();
    let wanted_ids: BTreeSet<&str> = wanted.iter().map(|(a, _)| a.id.as_str()).collect();
    let known: BTreeSet<&str> = alarms.iter().map(|a| a.id.as_str()).collect();

    let mut present: BTreeSet<&str> = existing.enabled.iter().map(String::as_str).collect();
    present.extend(existing.files.keys().filter_map(|f| file_id(f)));

    let (mut disable, mut remove, mut write, mut enable) = (vec![], vec![], vec![], vec![]);
    let mut notes = Vec::new();
    for id in present.iter().filter(|id| !wanted_ids.contains(*id)) {
        if existing.enabled.contains(*id) {
            disable.push(Op::Disable((*id).to_owned()));
        }
        for ext in ["timer", "service"] {
            let file = format!("{ALARM_PREFIX}{id}.{ext}");
            if existing.files.contains_key(&file) {
                remove.push(Op::Remove(file));
            }
        }
        if !known.contains(*id) {
            notes.push(format!("Removed the unit of a deleted alarm ({id})."));
        }
    }
    for (a, timer) in &wanted {
        let want = [
            (format!("{}.timer", alarm_unit(&a.id)), timer.clone()),
            (
                format!("{}.service", alarm_unit(&a.id)),
                service_text(a, exe),
            ),
        ];
        let mut fresh = false;
        let mut changed = false;
        for (file, text) in want {
            match existing.files.get(&file) {
                None => fresh = true,
                Some(t) if *t == text => continue,
                Some(_) => changed = true,
            }
            write.push(Op::Write { file, text });
        }
        let when = format!("{:02}:{:02}", a.hour, a.minute);
        if fresh {
            notes.push(format!("Added the alarm {} ({when}).", a.title()));
        } else if changed {
            notes.push(format!("Updated the alarm {} ({when}).", a.title()));
        }
        if !existing.enabled.contains(&a.id) {
            enable.push(Op::Enable(a.id.clone()));
            if !fresh && !changed {
                notes.push(format!("Enabled the alarm {} ({when}).", a.title()));
            }
        }
    }
    let ops = [disable, remove, write, enable].concat();
    Plan { ops, notes }
}

// ── systemctl and systemd-run ───────────────────────────────────────────────

/// `systemd-run` arguments for a countdown that runs `rot-clock --ring
/// timer <id>` after `secs` seconds. `AccuracySec=1s`: a transient timer
/// would otherwise be allowed to fire a minute late.
pub fn countdown_argv(
    kind: &str,
    unit: &str,
    id: &str,
    secs: u64,
    title: &str,
    exe: &str,
) -> Vec<String> {
    [
        "--user".to_owned(),
        "--quiet".to_owned(),
        "--collect".to_owned(),
        format!("--on-active={secs}s"),
        "--timer-property=AccuracySec=1s".to_owned(),
        format!("--unit={unit}"),
        format!(
            "--description=Rot Clock {kind}: {}",
            title.replace('\n', " ")
        ),
        exe.to_owned(),
        "--ring".to_owned(),
        kind.to_owned(),
        id.to_owned(),
    ]
    .to_vec()
}

fn run(program: &str, args: &[String]) -> Result<rot_sys::process::Finished> {
    let cmd = Cmd::tool(program)?.args(args);
    cmd.capture(&CancelToken::new())
        .with_context(|| format!("cannot run {program}"))
}

fn run_checked(program: &str, args: &[String]) -> Result<()> {
    let f = run(program, args)?;
    if f.success() {
        Ok(())
    } else {
        anyhow::bail!(
            "{}",
            f.describe_failure(&format!("{program} {}", args.join(" ")))
        )
    }
}

fn systemctl(args: &[&str]) -> Vec<String> {
    std::iter::once("--user")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// Whether a systemd user manager answers.
pub fn available() -> bool {
    run("systemctl", &systemctl(&["show-environment"])).is_ok_and(|f| f.success())
}

/// A transient timer unit that rings a timer after `secs` seconds.
pub fn start_countdown(id: &str, secs: u64, title: &str) -> Result<()> {
    stop_countdown(id);
    run_checked(
        "systemd-run",
        &countdown_argv("timer", &timer_unit(id), id, secs, title, &exe()),
    )
}

/// A snooze: the same ring again after `minutes`.
pub fn start_snooze(kind: &str, id: &str, minutes: u32, title: &str) -> Result<()> {
    let unit = snooze_unit(id);
    let _ = run("systemctl", &systemctl(&["stop", &format!("{unit}.timer")]));
    run_checked(
        "systemd-run",
        &countdown_argv(kind, &unit, id, u64::from(minutes) * 60, title, &exe()),
    )
}

/// Stop the countdown and any snooze of timer `id` (nothing to stop is fine).
pub fn stop_countdown(id: &str) {
    let _ = run(
        "systemctl",
        &systemctl(&[
            "stop",
            &format!("{}.timer", timer_unit(id)),
            &format!("{}.timer", snooze_unit(id)),
        ]),
    );
}

/// Whether the countdown of timer `id` is still scheduled.
pub fn countdown_active(id: &str) -> bool {
    run(
        "systemctl",
        &systemctl(&["is-active", "--quiet", &format!("{}.timer", timer_unit(id))]),
    )
    .is_ok_and(|f| f.success())
}

/// Whether this user manager may set wake alarms: a throwaway timer with
/// `WakeSystem=true` that is started and stopped again.
pub fn probe_wake_system() -> Result<()> {
    const UNIT: &str = "rot-clock-wake-probe";
    let _ = run("systemctl", &systemctl(&["stop", &format!("{UNIT}.timer")]));
    let args: Vec<String> = [
        "--user",
        "--quiet",
        "--collect",
        "--on-active=1h",
        "--timer-property=WakeSystem=true",
        &format!("--unit={UNIT}"),
        "/usr/bin/true",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let started = run_checked("systemd-run", &args);
    let _ = run("systemctl", &systemctl(&["stop", &format!("{UNIT}.timer")]));
    started
}

/// `~/.config/systemd/user`.
pub fn user_dir() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("systemd/user"))
}

/// Read what alarms already have in `dir`.
pub fn scan(dir: &Path) -> Result<Existing> {
    let mut out = Existing::default();
    let list = |d: &Path| -> Vec<String> {
        std::fs::read_dir(d)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    for name in list(dir) {
        if file_id(&name).is_some()
            && let Some(text) = rot_sys::fsutil::read_opt(&dir.join(&name))?
        {
            out.files.insert(name, text);
        }
    }
    for name in list(&dir.join("timers.target.wants")) {
        if let Some(id) = file_id(&name).filter(|_| name.ends_with(".timer")) {
            out.enabled.insert(id.to_owned());
        }
    }
    Ok(out)
}

/// Carry out `ops` in `dir`; returns what failed, one line each. The
/// manager is told once about the changed files.
pub fn apply(dir: &Path, ops: &[Op]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut fail = |what: &str, e: anyhow::Error| errors.push(format!("{what}: {e:#}"));
    for op in ops {
        if let Op::Disable(id) = op {
            let unit = format!("{}.timer", alarm_unit(id));
            if let Err(e) = run_checked("systemctl", &systemctl(&["disable", "--now", &unit])) {
                fail(&format!("Cannot turn off {unit}"), e);
            }
        }
    }
    let mut touched = false;
    for op in ops {
        match op {
            Op::Remove(file) => {
                touched = true;
                if let Err(e) = std::fs::remove_file(dir.join(file))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    fail(&format!("Cannot remove {file}"), e.into());
                }
            }
            Op::Write { file, text } => {
                touched = true;
                let r = std::fs::create_dir_all(dir)
                    .map_err(anyhow::Error::from)
                    .and_then(|()| {
                        rot_sys::fsutil::atomic_write(&dir.join(file), text.as_bytes(), 0o644)
                    });
                if let Err(e) = r {
                    fail(&format!("Cannot write {file}"), e);
                }
            }
            Op::Disable(_) | Op::Enable(_) => {}
        }
    }
    if touched && let Err(e) = run_checked("systemctl", &systemctl(&["daemon-reload"])) {
        fail("Cannot reload the user manager", e);
    }
    for op in ops {
        if let Op::Enable(id) = op {
            let unit = format!("{}.timer", alarm_unit(id));
            if let Err(e) = run_checked("systemctl", &systemctl(&["enable", "--now", &unit])) {
                fail(&format!("Cannot turn on {unit}"), e);
            }
        }
    }
    errors
}

/// Bring the unit files in line with `alarms`: what changed, and what
/// failed.
pub fn reconcile(alarms: &[Alarm], wake_system: bool) -> Result<(Vec<String>, Vec<String>)> {
    let dir = user_dir()?;
    let plan = plan(alarms, wake_system, &exe(), &scan(&dir)?);
    let errors = apply(&dir, &plan.ops);
    Ok((plan.notes, errors))
}

