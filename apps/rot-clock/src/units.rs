//! Alarms and timers as systemd user units, so they fire with the window
//! closed: no resident daemon.
//!
//! * An enabled alarm is `~/.config/systemd/user/rot-alarm-<id>.timer`,
//!   owned by the user and by this app. Its `Unit=` is an instance of the
//!   packaged `rot-alarm@.service`, so removing the package leaves inert
//!   timers and no service that runs a missing program.
//! * A running timer (and a snooze) is a transient unit made with
//!   `systemd-run --user`; pausing stops it.
//!
//! Everything that decides what the files say is a pure function ([`timer_text`], [`plan`]); the `systemctl` calls are at the end.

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

pub fn alarm_service(id: &str) -> String {
    format!("rot-alarm@{id}.service")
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

/// The text of `rot-alarm-<id>.timer`; `None` when the alarm has no time to
/// ring at.
pub fn timer_text(a: &Alarm, wake_system: bool) -> Option<String> {
    Some(format!(
        "{HEADER}[Unit]\nDescription=Rot Clock alarm: {}\n\n[Timer]\nUnit={}\nOnCalendar={}\nPersistent=false\nAccuracySec=1s\nWakeSystem={}\n\n[Install]\nWantedBy=timers.target\n",
        escape_specifiers(a.title()),
        alarm_service(&a.id),
        on_calendar(a)?,
        if wake_system { "true" } else { "false" },
    ))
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
/// gone, and per-alarm service files, are removed.
pub fn plan(alarms: &[Alarm], wake_system: bool, existing: &Existing) -> Plan {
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
        let file = format!("{}.timer", alarm_unit(&a.id));
        let service = format!("{}.service", alarm_unit(&a.id));
        if existing.files.contains_key(&service) {
            remove.push(Op::Remove(service));
        }
        let mut fresh = false;
        let mut changed = false;
        match existing.files.get(&file) {
            None => fresh = true,
            Some(t) if t == timer => {}
            Some(_) => changed = true,
        }
        if fresh || changed {
            write.push(Op::Write {
                file,
                text: timer.clone(),
            });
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
    let plan = plan(alarms, wake_system, &scan(&dir)?);
    let errors = apply(&dir, &plan.ops);
    Ok((plan.notes, errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alarm(id: &str, h: u8, m: u8, days: &[Day], label: &str) -> Alarm {
        Alarm {
            id: id.into(),
            hour: h,
            minute: m,
            days: days.to_vec(),
            label: label.into(),
            ..Alarm::default()
        }
    }

    #[test]
    fn calendars_name_days_or_a_date() {
        assert_eq!(
            on_calendar(&alarm("a", 7, 30, &[Day::Tue, Day::Mon], "")).as_deref(),
            Some("Mon,Tue *-*-* 07:30:00")
        );
        assert_eq!(
            on_calendar(&alarm("a", 0, 5, &Day::ALL, "")).as_deref(),
            Some("*-*-* 00:05:00")
        );
        let mut once = alarm("a", 6, 0, &[], "");
        assert_eq!(on_calendar(&once), None);
        once.date = Some("2026-12-10".into());
        assert_eq!(on_calendar(&once).as_deref(), Some("2026-12-10 06:00:00"));
    }

    #[test]
    fn the_timer_unit_is_exact() {
        let a = alarm("00ff", 7, 30, &[Day::Mon, Day::Tue], "Gym 100%");
        assert_eq!(
            timer_text(&a, false).unwrap(),
            "# Managed by Rot Clock: changes made here are overwritten.\n\
[Unit]\n\
Description=Rot Clock alarm: Gym 100%%\n\
\n\
[Timer]\n\
Unit=rot-alarm@00ff.service\n\
OnCalendar=Mon,Tue *-*-* 07:30:00\n\
Persistent=false\n\
AccuracySec=1s\n\
WakeSystem=false\n\
\n\
[Install]\n\
WantedBy=timers.target\n"
        );
        assert!(timer_text(&a, true).unwrap().contains("WakeSystem=true\n"));
        // A one-shot alarm without a date cannot be scheduled.
        assert_eq!(timer_text(&alarm("a", 7, 0, &[], ""), false), None);
    }

    fn installed(alarms: &[Alarm], wake: bool) -> Existing {
        let mut e = Existing::default();
        for a in alarms.iter().filter(|a| a.enabled) {
            e.files.insert(
                format!("{}.timer", alarm_unit(&a.id)),
                timer_text(a, wake).unwrap(),
            );
            e.enabled.insert(a.id.clone());
        }
        e
    }

    #[test]
    fn nothing_to_do_when_the_files_match() {
        let a = [alarm("01", 7, 0, &Day::ALL, "")];
        assert_eq!(plan(&a, false, &installed(&a, false)), Plan::default());
    }

    #[test]
    fn a_new_alarm_is_written_then_enabled() {
        let a = [alarm("01", 7, 0, &Day::ALL, "Up")];
        let p = plan(&a, false, &Existing::default());
        assert_eq!(p.notes, ["Added the alarm Up (07:00)."]);
        assert_eq!(p.ops.len(), 2);
        assert!(matches!(&p.ops[0], Op::Write { file, .. } if file == "rot-alarm-01.timer"));
        assert_eq!(p.ops[1], Op::Enable("01".into()));
    }

    #[test]
    fn a_changed_alarm_or_setting_rewrites_only_what_differs() {
        let a = [alarm("01", 7, 0, &Day::ALL, "Up")];
        let old = installed(&a, false);
        // WakeSystem changed: only the timer differs.
        let p = plan(&a, true, &old);
        assert_eq!(p.notes, ["Updated the alarm Up (07:00)."]);
        assert_eq!(p.ops.len(), 1);
        assert!(matches!(&p.ops[0], Op::Write { file, .. } if file.ends_with(".timer")));
        // A per-alarm service file left by an older version is removed.
        let mut old = installed(&a, false);
        old.files
            .insert("rot-alarm-01.service".into(), String::new());
        let p = plan(&a, false, &old);
        assert_eq!(p.ops, [Op::Remove("rot-alarm-01.service".into())]);
    }

    #[test]
    fn a_unit_that_is_written_but_not_enabled_gets_enabled() {
        let a = [alarm("01", 7, 0, &Day::ALL, "Up")];
        let mut old = installed(&a, false);
        old.enabled.clear();
        let p = plan(&a, false, &old);
        assert_eq!(p.ops, [Op::Enable("01".into())]);
        assert_eq!(p.notes, ["Enabled the alarm Up (07:00)."]);
    }

    #[test]
    fn turning_an_alarm_off_removes_its_units_quietly() {
        let mut a = [alarm("01", 7, 0, &Day::ALL, "Up")];
        let old = installed(&a, false);
        a[0].enabled = false;
        let p = plan(&a, false, &old);
        assert_eq!(
            p.ops,
            [
                Op::Disable("01".into()),
                Op::Remove("rot-alarm-01.timer".into()),
            ]
        );
        assert!(p.notes.is_empty());
    }

    #[test]
    fn stale_units_are_removed_and_reported() {
        let gone = [alarm("0a", 7, 0, &Day::ALL, "")];
        let mut old = installed(&gone, false);
        old.files
            .insert("rot-alarm-0a.service".into(), String::new());
        let p = plan(&[], false, &old);
        assert_eq!(p.ops.first(), Some(&Op::Disable("0a".into())));
        assert_eq!(p.ops.len(), 3);
        assert_eq!(p.notes, ["Removed the unit of a deleted alarm (0a)."]);
        // Files that are not ours or not valid ids are left alone.
        let mut other = Existing::default();
        other
            .files
            .insert("rot-alarm-../x.timer".into(), String::new());
        other.files.insert("rot-alarm-.timer".into(), String::new());
        assert_eq!(plan(&[], false, &other), Plan::default());
    }

    #[test]
    fn file_names_carry_only_valid_ids() {
        assert_eq!(file_id("rot-alarm-00ff.timer"), Some("00ff"));
        assert_eq!(file_id("rot-alarm-00ff.service"), Some("00ff"));
        assert_eq!(file_id("rot-alarm-00ff.socket"), None);
        assert_eq!(file_id("rot-alarm-XY.timer"), None);
        assert_eq!(file_id("other.timer"), None);
    }

    #[test]
    fn transient_units_are_exact() {
        assert_eq!(
            countdown_argv(
                "timer",
                "rot-timer-0a",
                "0a",
                300,
                "Tea",
                "/usr/bin/rot-clock"
            ),
            [
                "--user",
                "--quiet",
                "--collect",
                "--on-active=300s",
                "--timer-property=AccuracySec=1s",
                "--unit=rot-timer-0a",
                "--description=Rot Clock timer: Tea",
                "/usr/bin/rot-clock",
                "--ring",
                "timer",
                "0a",
            ]
        );
        assert_eq!(snooze_unit("0a"), "rot-snooze-0a");
        assert_eq!(
            countdown_argv("alarm", &snooze_unit("0a"), "0a", 600, "x\ny", EXE)[6],
            "--description=Rot Clock alarm: x y"
        );
    }

    #[test]
    fn what_the_plan_writes_is_what_scan_reads_back() {
        let dir = std::env::temp_dir().join(format!("rot-clock-units-{}", crate::state::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = alarm("01", 7, 0, &Day::ALL, "Up");
        let first = plan(std::slice::from_ref(&a), false, &Existing::default());
        // Only the file operations: no systemctl runs in tests.
        for op in &first.ops {
            if let Op::Write { file, text } = op {
                rot_sys::fsutil::atomic_write(&dir.join(file), text.as_bytes(), 0o644).unwrap();
            }
        }
        let mut found = scan(&dir).unwrap();
        assert_eq!(found.files.len(), 1);
        assert!(found.enabled.is_empty());
        found.enabled.insert("01".into());
        assert_eq!(plan(&[a], false, &found), Plan::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
