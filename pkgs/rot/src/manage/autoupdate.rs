//! Automatic updates: `rot update --auto`, run as root by rot-update.service
//! (modules/base/updates.nix), the settings it reads, the state it records,
//! and what `rot status` and `rot doctor` say about them.
//!
//! A run either skips (recorded with its reason), finds Rot up to date,
//! stages a new system for the next boot, or fails. Failures are retried
//! after 1, 2, 4 and then every 7 days; a manual `rot update` that succeeds
//! clears them.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::common::fsutil;
use crate::common::fsutil::fs_space;
use crate::common::process::{Cmd, Elevation};
use crate::common::tools;
use crate::common::units::human_bytes;

use super::Ctx;
use super::build::Mode;
use super::source;
use super::system::{self, SystemState};
use super::update::{self, Outcome};
use super::util::{
    Cancelled, note, now_unix, run_attached, take_lock, user_temp, utc_date, utc_stamp, warn,
};

/// The running system's settings (`rot.updates.*`).
pub const CONFIG: &str = "/etc/rot/updates.json";
/// What the automatic updates did, written by the service.
pub const STATE: &str = "/var/lib/rot-update/state.json";

const POWER_SUPPLY: &str = "/sys/class/power_supply";
const GIB: u64 = 1 << 30;
const DAY: i64 = 86_400;
/// Days to wait after the 1st, 2nd, 3rd and every later failure in a row.
const BACKOFF_DAYS: [i64; 4] = [1, 2, 4, 7];
/// Slack for the timer's randomised delay, so "a day later" is the next run.
const BACKOFF_SLACK: i64 = 2 * 3_600;
/// Failures in a row after which users are told.
const NOTIFY_FAILURES: u32 = 3;

/// `rot.updates.*` as modules/base/updates.nix writes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub automatic: bool,
    pub schedule: String,
    pub min_battery: u8,
    /// GiB.
    pub min_free_space: u64,
    pub notify: bool,
}

impl Config {
    fn load_from(path: &Path) -> Result<Option<Config>> {
        fsutil::read_opt(path)?
            .map(|text| {
                serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
            })
            .transpose()
    }

    /// The running system's settings; `None` before releases that had them.
    pub fn running() -> Result<Option<Config>> {
        Self::load_from(Path::new(CONFIG))
    }

    /// The settings a generation was built with (`<root>/rot/updates.json`).
    pub fn of_generation(root: &Path) -> Option<Config> {
        Self::load_from(&root.join("rot/updates.json"))
            .ok()
            .flatten()
    }

    fn period_days(&self) -> i64 {
        if self.schedule == "weekly" { 7 } else { 1 }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// A run in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Running>,
    /// When a run last completed its check (up to date, or staged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
    /// The last run that did not check, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skipped>,
    /// Failures since the last successful check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// The last system an automatic update staged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<Staged>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Running {
    pub since: i64,
    pub pid: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Skipped {
    pub at: i64,
    pub reason: String,
    /// Whether the reason needs the user (disk space, unbuilt edits).
    #[serde(default)]
    pub attention: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Failure {
    pub at: i64,
    pub count: u32,
    pub error: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Staged {
    pub at: i64,
    pub path: PathBuf,
    pub generation: Option<u64>,
    pub title: String,
    pub headline: Option<String>,
}

impl State {
    pub fn load() -> State {
        fsutil::read_opt(Path::new(STATE))
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn render(&self) -> Result<Vec<u8>> {
        let mut text = serde_json::to_vec_pretty(self)?;
        text.push(b'\n');
        Ok(text)
    }

    /// As root, directly.
    fn save(&self) -> Result<()> {
        fsutil::atomic_write(Path::new(STATE), &self.render()?, 0o644)
            .with_context(|| format!("recording the outcome in {STATE}"))
    }

    /// When the next attempt may run after failures.
    fn retry_after(&self) -> Option<i64> {
        let f = self.failure.as_ref()?;
        let i = (f.count.max(1) as usize - 1).min(BACKOFF_DAYS.len() - 1);
        Some(f.at + BACKOFF_DAYS[i] * DAY - BACKOFF_SLACK)
    }

    fn running_now(&self) -> Option<&Running> {
        self.running
            .as_ref()
            .filter(|r| Path::new(&format!("/proc/{}", r.pid)).exists())
    }
}

/// `rot update --auto`.
pub fn run(ctx: &Ctx) -> Result<()> {
    if !tools::is_root() {
        bail!(
            "`rot update --auto` is what rot-update.service runs as root; run `rot update` \
             yourself, or `systemctl start rot-update.service`"
        );
    }
    let Some(config) = Config::running()? else {
        note(format_args!(
            "{CONFIG} does not exist: this release has no automatic updates"
        ));
        return Ok(());
    };
    if !config.automatic {
        note("automatic updates are off (`rot set updates on` turns them on)");
        return Ok(());
    }
    let mut state = State::load();
    let now = now_unix();
    if let Some(at) = state.retry_after()
        && now < at
    {
        note(format_args!(
            "the last automatic update failed; the next attempt is after {} \
             (`rot update` tries now)",
            utc_date(at)
        ));
        return Ok(());
    }

    let _lock = match take_lock() {
        Ok(l) => l,
        Err(e) => return skip(&mut state, format!("{e:#}"), false),
    };
    if let Some((reason, attention)) = hold(ctx, &config)? {
        return skip(&mut state, reason, attention);
    }

    state.running = Some(Running {
        since: now,
        pid: std::process::id(),
    });
    state.save()?;
    let ctx = ctx.with_quiet(true);
    let result = update::update_locked(&ctx, Mode::Boot, false);
    state.running = None;
    let now = now_unix();
    match result {
        Ok(outcome) => {
            state.checked = Some(now);
            state.skipped = None;
            state.failure = None;
            if let Outcome::Staged(ready) = outcome {
                if config.notify {
                    notify_users(
                        &ctx,
                        &format!("{} is ready", ready.title),
                        &match &ready.headline {
                            Some(h) => format!("Restart to use it. {h}"),
                            None => "Restart to use it.".to_string(),
                        },
                    );
                }
                state.staged = Some(Staged {
                    at: now,
                    path: ready.path,
                    generation: ready.generation,
                    title: ready.title,
                    headline: ready.headline,
                });
            }
            state.save()
        }
        Err(e) if e.downcast_ref::<Cancelled>().is_some() || ctx.cancel.is_cancelled() => {
            state.skipped = Some(Skipped {
                at: now,
                reason: "interrupted (the service was stopped, or the machine shut down)"
                    .to_string(),
                attention: false,
            });
            state.save()?;
            Err(e)
        }
        Err(e) => {
            let count = state.failure.as_ref().map_or(0, |f| f.count) + 1;
            state.failure = Some(Failure {
                at: now,
                count,
                error: format!("{e:#}"),
            });
            if config.notify && count == NOTIFY_FAILURES {
                notify_users(
                    &ctx,
                    "Rot could not update",
                    &format!(
                        "Automatic updates failed {count} times in a row. Run `rot doctor` in \
                         a terminal to see why."
                    ),
                );
            }
            if let Err(save) = state.save() {
                warn(format_args!("{save:#}"));
            }
            Err(e)
        }
    }
}

fn skip(state: &mut State, reason: String, attention: bool) -> Result<()> {
    note(format_args!("not updating now: {reason}"));
    state.skipped = Some(Skipped {
        at: now_unix(),
        reason,
        attention,
    });
    state.save()
}

/// Why an automatic update should wait, and whether that needs the user.
fn hold(ctx: &Ctx, config: &Config) -> Result<Option<(String, bool)>> {
    if let Some(reason) = unbuilt_edits(ctx)? {
        return Ok(Some((reason, true)));
    }
    if let Some(reason) = battery_reason(&Power::read(Path::new(POWER_SUPPLY)), config.min_battery)
    {
        return Ok(Some((reason, false)));
    }
    if metered(ctx) {
        return Ok(Some((
            "the network connection is metered".to_string(),
            false,
        )));
    }
    let store = Path::new("/nix/store");
    let want = config.min_free_space.saturating_mul(GIB);
    if let Ok((free, _)) = fs_space(store)
        && free < want
    {
        return Ok(Some((
            format!(
                "only {} free in /nix, less than the {} GiB of rot.updates.minFreeSpace; \
                 `rot clean` frees space",
                human_bytes(free),
                config.min_free_space
            ),
            true,
        )));
    }
    Ok(None)
}

/// Edits of the host flake that the next-boot generation was not built
/// from: an automatic update would build and stage them unasked.
fn unbuilt_edits(ctx: &Ctx) -> Result<Option<String>> {
    let dir = ctx.flake_dir()?;
    let state = SystemState::read()?;
    let Some(target) = state.target else {
        return Ok(Some("there is no system profile".to_string()));
    };
    let Some(src) = system::host_source(&target) else {
        return Ok(Some(format!(
            "the next-boot generation does not record its source, so Rot cannot tell whether \
             {} has edits that are not built yet; pass `hostSource = self;` to rot.lib.mkSystem",
            dir.display()
        )));
    };
    let diff = source::diff_trees(&src, dir)?;
    Ok((!diff.is_empty()).then(|| {
        format!(
            "{} file(s) in {} changed since the last build; automatic updates wait until \
             `rot apply` or `rot update` builds them",
            diff.count(),
            dir.display()
        )
    }))
}

/// Mains power and the charge of the system's own batteries.
#[derive(Debug, Default, PartialEq, Eq)]
struct Power {
    mains: bool,
    batteries: Vec<u8>,
}

impl Power {
    fn read(dir: &Path) -> Power {
        let mut p = Power::default();
        let Ok(entries) = fs::read_dir(dir) else {
            return p;
        };
        for e in entries.flatten() {
            let path = e.path();
            let attr = |name: &str| fsutil::read_attr(path.join(name));
            match attr("type").as_deref() {
                Some("Mains" | "USB") => p.mains |= attr("online").as_deref() == Some("1"),
                Some("Battery") if attr("scope").as_deref() != Some("Device") => {
                    if let Some(c) = attr("capacity").and_then(|c| c.parse().ok()) {
                        p.batteries.push(c);
                    }
                }
                _ => {}
            }
        }
        p
    }
}

fn battery_reason(p: &Power, min: u8) -> Option<String> {
    let low = *p.batteries.iter().min()?;
    (!p.mains && low < min)
        .then(|| format!("on battery at {low}%, below the {min}% of rot.updates.minBattery"))
}

/// NetworkManager's overall metered state (yes or guessed yes). Without
/// NetworkManager the connection counts as unmetered; D-Bus activation is
/// off so the check never starts it.
fn metered(ctx: &Ctx) -> bool {
    let Ok(cmd) = Cmd::tool("busctl") else {
        return false;
    };
    let cmd = cmd.args([
        "--system",
        "--timeout=5",
        "--auto-start=no",
        "get-property",
        "org.freedesktop.NetworkManager",
        "/org/freedesktop/NetworkManager",
        "org.freedesktop.NetworkManager",
        "Metered",
    ]);
    cmd.capture(&ctx.cancel)
        .ok()
        .filter(|o| o.success())
        .is_some_and(|o| is_metered(&o.stdout_str()))
}

/// `busctl get-property` prints `u 1`; NM_METERED_YES = 1, GUESS_YES = 3.
fn is_metered(reply: &str) -> bool {
    matches!(
        reply.split_whitespace().collect::<Vec<_>>()[..],
        ["u", "1" | "3"]
    )
}

/// A desktop notification for every user with a running session bus,
/// through their own notification server (org.freedesktop.Notifications).
/// `busctl` runs as that user in a transient unit: no login session.
fn notify_users(ctx: &Ctx, summary: &str, body: &str) {
    let Ok(entries) = fs::read_dir("/run/user") else {
        return;
    };
    let (Ok(run), Ok(busctl)) = (Cmd::tool("systemd-run"), tools::require("busctl")) else {
        return;
    };
    for e in entries.flatten() {
        let Some(uid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let bus = e.path().join("bus");
        if uid < 1000 || !bus.exists() {
            continue;
        }
        let cmd = run
            .clone()
            .args(["--quiet", "--wait", "--pipe", "--collect"])
            .arg(format!("--uid={uid}"))
            .arg(format!(
                "--setenv=DBUS_SESSION_BUS_ADDRESS=unix:path={}",
                bus.display()
            ))
            .arg("--")
            .arg(&busctl)
            .args([
                "--user",
                "--timeout=10",
                "call",
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "Notify",
                "susssasa{sv}i",
                "Rot",
                "0",
                "rot",
                summary,
                body,
                "0",
                "0",
                "-1",
            ]);
        match cmd.capture(&ctx.cancel) {
            Ok(out) if out.success() => note(format_args!("told user {uid}: {summary}")),
            Ok(out) => note(format_args!(
                "could not notify user {uid} (no notification server in their session?): {}",
                out.stderr_str().trim()
            )),
            Err(e) => warn(format_args!("could not notify user {uid}: {e:#}")),
        }
    }
}

/// After a successful manual `rot update`: clear recorded failures so the
/// automatic updates resume on schedule. Only warns.
pub fn forget_failure(ctx: &Ctx) {
    let mut state = State::load();
    if state.failure.is_none() {
        return;
    }
    state.failure = None;
    state.checked = Some(now_unix());
    let result = state.render().and_then(|bytes| {
        if tools::is_root() {
            return state.save();
        }
        let tmp = user_temp("update-state", &bytes)?;
        let cmd = Cmd::tool("install")?
            .args(["-m", "0644", "-o", "root", "-g", "root", "--"])
            .arg(&tmp.0)
            .arg(STATE)
            .elevate(Elevation::Sudo { interactive: true });
        run_attached(
            &ctx.uncancellable(),
            &cmd,
            "clearing the automatic update failure",
        )
    });
    if let Err(e) = result {
        warn(format_args!("{e:#}"));
    }
}

// ---------------------------------------------------------------------------
// rot status and rot doctor
// ---------------------------------------------------------------------------

/// Seconds since the epoch when the running kernel booted.
fn boot_time() -> Option<i64> {
    fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
}

/// What became of the last staged update.
enum StagedState<'a> {
    /// Waiting for a restart.
    Waiting(&'a Staged),
    /// The machine started since, but not with it.
    NotStarted(&'a Staged),
    /// In use, replaced, or never staged.
    Done,
}

fn staged_state<'a>(state: &'a State, system: &SystemState) -> StagedState<'a> {
    let Some(s) = &state.staged else {
        return StagedState::Done;
    };
    if system.booted.as_deref() == Some(s.path.as_path())
        || system.target.as_deref() != Some(s.path.as_path())
    {
        return StagedState::Done;
    }
    match boot_time() {
        Some(t) if t > s.at => StagedState::NotStarted(s),
        _ => StagedState::Waiting(s),
    }
}

fn generation_name(s: &Staged) -> String {
    s.generation.map_or_else(
        || s.path.display().to_string(),
        |g| format!("generation {g}"),
    )
}

/// The `Updates` section of `rot status`.
pub fn status_lines(system: &SystemState) -> Vec<String> {
    let mut out = vec![String::new()];
    let config = match Config::running() {
        Ok(Some(c)) => c,
        Ok(None) => {
            out.push("Updates     manual (this release has no automatic updates)".to_string());
            return out;
        }
        Err(e) => {
            out.push(format!("Updates     unknown: {e:#}"));
            return out;
        }
    };
    if !config.automatic {
        out.push(
            "Updates     manual: `rot update` (`rot set updates on` automates it)".to_string(),
        );
        return out;
    }
    out.push(format!(
        "Updates     automatic, {}, for the next boot",
        config.schedule
    ));
    let state = State::load();
    if let Some(r) = state.running_now() {
        out.push(format!("  running   since {}", utc_stamp(r.since)));
    }
    match staged_state(&state, system) {
        StagedState::Waiting(s) => out.push(format!(
            "  ready     {} ({}), restart to use it{}",
            s.title,
            generation_name(s),
            s.headline
                .as_deref()
                .map(|h| format!(": {h}"))
                .unwrap_or_default()
        )),
        StagedState::NotStarted(s) => out.push(format!(
            "  → {} ({}) was prepared, but the machine started another generation since; \
             `rot doctor` explains",
            s.title,
            generation_name(s)
        )),
        StagedState::Done => {}
    }
    match state.checked {
        Some(t) => out.push(format!("  checked   {}", utc_date(t))),
        None => out.push("  checked   not yet".to_string()),
    }
    if let Some(s) = &state.skipped
        && state.checked.is_none_or(|c| s.at > c)
    {
        out.push(format!("  waiting   {}: {}", utc_date(s.at), s.reason));
    }
    if let Some(f) = &state.failure {
        out.push(format!(
            "  failed    {} ({} in a row): {}",
            utc_date(f.at),
            f.count,
            first_line(&f.error)
        ));
        if let Some(at) = state.retry_after() {
            out.push(format!(
                "  → next attempt after {}; `rot update` shows the whole error now, \
                 `journalctl -u rot-update` the last attempt's log",
                utc_date(at)
            ));
        }
    }
    out
}

/// One `rot status` line for `rot` without a command, when an update waits.
pub fn overview_line(system: &SystemState) -> Option<String> {
    match staged_state(&State::load(), system) {
        StagedState::Waiting(s) => Some(format!("{} is ready: restart to use it", s.title)),
        _ => None,
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// A finding of `rot doctor`.
pub struct Finding {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    pub hint: Option<String>,
}

/// `rot doctor`'s view of automatic updates.
pub fn findings(system: &SystemState) -> Vec<Finding> {
    let pass = |name, detail: String| Finding {
        name,
        ok: true,
        detail,
        hint: None,
    };
    let warn = |name, detail: String, hint: String| Finding {
        name,
        ok: false,
        detail,
        hint: Some(hint),
    };
    let config = match Config::running() {
        Ok(Some(c)) => c,
        Ok(None) => return Vec::new(),
        Err(e) => {
            return vec![warn(
                "automatic updates",
                format!("{e:#}"),
                "run `rot apply` to rewrite /etc/rot/updates.json".to_string(),
            )];
        }
    };
    if !config.automatic {
        return vec![pass(
            "automatic updates",
            "off; `rot update` updates by hand (`rot set updates on` automates it)".to_string(),
        )];
    }
    let state = State::load();
    let mut out = Vec::new();
    let now = now_unix();
    let stale = 3 * config.period_days().max(5) * DAY;
    if let Some(f) = &state.failure {
        out.push(warn(
            "automatic updates",
            format!(
                "failed {} time(s) in a row, last on {}: {}",
                f.count,
                utc_date(f.at),
                first_line(&f.error)
            ),
            format!(
                "`rot update` runs the same steps and shows the whole error; the next \
                 automatic attempt is after {}",
                state
                    .retry_after()
                    .map_or_else(|| "?".to_string(), utc_date)
            ),
        ));
    } else if let Some(s) = state
        .skipped
        .as_ref()
        .filter(|s| s.attention && state.checked.is_none_or(|c| s.at > c))
    {
        out.push(warn(
            "automatic updates",
            format!("waiting since {}: {}", utc_date(s.at), s.reason),
            "the message says what to do; automatic updates resume by themselves afterwards"
                .to_string(),
        ));
    } else if let Some(c) = state.checked.filter(|c| now - c > stale) {
        out.push(warn(
            "automatic updates",
            format!("the last successful check was on {}", utc_date(c)),
            "see `systemctl status rot-update.timer` and `journalctl -u rot-update`, or run \
             `rot update`"
                .to_string(),
        ));
    } else {
        out.push(pass(
            "automatic updates",
            match state.checked {
                Some(c) => format!("{}; last checked {}", config.schedule, utc_date(c)),
                None => format!("{}; no check yet", config.schedule),
            },
        ));
    }
    if let StagedState::NotStarted(s) = staged_state(&state, system) {
        let booted = system
            .booted
            .as_deref()
            .and_then(|b| system.generation_of(b))
            .map_or_else(
                || "an older generation".to_string(),
                |g| format!("generation {g}"),
            );
        out.push(warn(
            "staged update",
            format!(
                "{} ({}) was prepared for the next boot, but the machine started {booted}",
                s.title,
                generation_name(s)
            ),
            "if it was not chosen by hand in the boot menu, it did not finish booting and boot \
             counting fell back; `journalctl --list-boots` and `journalctl -b <boot>` show why, \
             and `rot rollback` makes the working generation the default again"
                .to_string(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_from_sysfs() {
        let dir = std::env::temp_dir().join(format!("rot-test-power-{}", std::process::id()));
        let supply = |name: &str, attrs: &[(&str, &str)]| {
            let d = dir.join(name);
            fs::create_dir_all(&d).unwrap();
            for (k, v) in attrs {
                fs::write(d.join(k), format!("{v}\n")).unwrap();
            }
        };
        supply("AC", &[("type", "Mains"), ("online", "0")]);
        supply("BAT0", &[("type", "Battery"), ("capacity", "35")]);
        supply(
            "hidpp_battery_0",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "5")],
        );
        let p = Power::read(&dir);
        assert_eq!(
            p,
            Power {
                mains: false,
                batteries: vec![35]
            }
        );
        assert!(battery_reason(&p, 50).is_some());
        assert!(battery_reason(&p, 30).is_none());
        supply("AC", &[("online", "1")]);
        assert!(battery_reason(&Power::read(&dir), 100).is_none());
        fs::remove_dir_all(&dir).unwrap();
        assert!(battery_reason(&Power::read(&dir), 100).is_none());
    }

    #[test]
    fn metered_reply() {
        assert!(is_metered("u 1\n"));
        assert!(is_metered("u 3"));
        assert!(!is_metered("u 4"));
        assert!(!is_metered(""));
    }

    #[test]
    fn backoff() {
        let mut s = State::default();
        assert_eq!(s.retry_after(), None);
        let at = 1_000_000;
        for (count, days) in [(1, 1), (2, 2), (3, 4), (4, 7), (9, 7)] {
            s.failure = Some(Failure {
                at,
                count,
                error: String::new(),
            });
            assert_eq!(s.retry_after(), Some(at + days * DAY - BACKOFF_SLACK));
        }
    }

    #[test]
    fn state_round_trip() {
        let s: State = serde_json::from_str("{}").unwrap();
        assert!(s.checked.is_none() && s.staged.is_none());
        let s: State = serde_json::from_str(
            r#"{"checked":5,"staged":{"at":4,"path":"/nix/store/x-nixos-system","generation":7,"title":"Rot 0.2.0","headline":null}}"#,
        )
        .unwrap();
        let text = String::from_utf8(s.render().unwrap()).unwrap();
        assert!(text.contains("\"generation\": 7") && !text.contains("running"));
    }
}
