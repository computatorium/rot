//! `rot doctor [--quick] [--json]`: a health check of the configuration and
//! the running system.
//!
//! Every check yields `{area, name, status, detail, hint}` with status
//! pass, warn, fail or skip, and a hint for every warning and failure.
//! The command never takes the Rot lock, never needs root (checks that
//! need it are skipped with a hint) and never uses the network: the only
//! evaluation runs `nix eval --offline --no-update-lock-file`, and `--quick`
//! skips it. Every external program runs under coreutils' `timeout` in its
//! own process group, so neither a hung daemon nor Ctrl-C leaves it behind.
//! Exit status 1 when any check failed.

use std::collections::BTreeSet;
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Result, anyhow};
use serde::Serialize;
use serde_json::Value;

use crate::common::process::{Cmd, Finished, describe_status};
use crate::common::{fsutil, tools};

use super::Ctx;
use super::build;
use super::lockfile;
use super::nix::{error_excerpt, eval_warnings, needs_network, strip_ansi};
use super::palettes::{self, Appearance, CURRENT_APPEARANCE, PALETTES_JSON, Palettes};
use super::pkg;
use super::settings::{self, SETTINGS_FILE};
use super::source;
use super::system::{self, SystemState};
use super::theme::{self, THEME_APPLY};
use super::util::{Cancelled, fs_space, human_bytes, note, now_unix, short_rev, utc_date};

// Areas, in output order.
const RELEASE: &str = "release";
const PLATFORM: &str = "platform";
const HOST: &str = "host";
const SYSTEM: &str = "system";
const STORAGE: &str = "storage";
const BOOT: &str = "boot";
const SESSION: &str = "session";
const FOREIGN: &str = "foreign";
const AREAS: [(&str, &str); 8] = [
    (RELEASE, "Release"),
    (PLATFORM, "Platform"),
    (HOST, "Host configuration"),
    (SYSTEM, "System"),
    (STORAGE, "Storage"),
    (BOOT, "Boot files"),
    (SESSION, "Your session"),
    (FOREIGN, "Packages from other distributions"),
];

/// A lockfile older than this is reported (days).
const LOCK_MAX_AGE_DAYS: i64 = 90;
/// More system generations than this are reported.
const MAX_GENERATIONS: usize = 30;
/// Free space below this fraction of a file system is reported.
const MIN_FREE_FRACTION: f64 = 0.15;
/// Free space on / or /nix below this fails: a system build will not fit.
const FAIL_FREE_BYTES: u64 = 1 << 30;
/// Free space on the ESP below this is reported / fails.
const ESP_WARN_BYTES: u64 = 100 << 20;
const ESP_FAIL_BYTES: u64 = 30 << 20;

/// Time limits (seconds) for external programs.
const EVAL_TIMEOUT: u32 = 900;
const QUERY_TIMEOUT: u32 = 20;

const GC_HINT: &str = "free space with `rot clean` (`rot clean --dry-run` shows what it removes)";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Pass,
    Warn,
    Fail,
    Skip,
}

impl Status {
    fn tag(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
            Status::Skip => "SKIP",
        }
    }
}

#[derive(Debug, Serialize)]
struct Check {
    area: &'static str,
    name: String,
    status: Status,
    detail: String,
    hint: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct Summary {
    passed: usize,
    warnings: usize,
    failures: usize,
    skipped: usize,
}

#[derive(Default)]
struct Report {
    checks: Vec<Check>,
}

impl Report {
    fn add(
        &mut self,
        area: &'static str,
        name: impl Into<String>,
        status: Status,
        detail: impl Into<String>,
        hint: Option<String>,
    ) {
        self.checks.push(Check {
            area,
            name: name.into(),
            status,
            detail: detail.into(),
            hint,
        });
    }

    fn pass(&mut self, area: &'static str, name: impl Into<String>, detail: impl Into<String>) {
        self.add(area, name, Status::Pass, detail, None);
    }

    fn warn(
        &mut self,
        area: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.add(area, name, Status::Warn, detail, Some(hint.into()));
    }

    fn fail(
        &mut self,
        area: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.add(area, name, Status::Fail, detail, Some(hint.into()));
    }

    fn skip(
        &mut self,
        area: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        hint: Option<&str>,
    ) {
        self.add(area, name, Status::Skip, detail, hint.map(str::to_string));
    }

    fn summary(&self) -> Summary {
        let mut s = Summary::default();
        for c in &self.checks {
            match c.status {
                Status::Pass => s.passed += 1,
                Status::Warn => s.warnings += 1,
                Status::Fail => s.failures += 1,
                Status::Skip => s.skipped += 1,
            }
        }
        s
    }
}

pub fn run(ctx: &Ctx, quick: bool, json: bool) -> Result<()> {
    let mut r = Report::default();
    let release = ctx.release.as_ref();
    let platform = release.map(|rel| rel.platform.as_str());
    let esp = esp_mount();

    check_release(ctx, &mut r);
    check_platform(ctx, &mut r);
    let state = SystemState::read();
    check_host(ctx, &mut r, quick, state.as_ref().ok())?;
    check_system(ctx, &mut r, state.as_ref())?;
    check_storage(&mut r, esp.as_deref());
    if platform == Some("apple-silicon") {
        check_apple_boot(&mut r, esp.as_deref());
    }
    check_session(ctx, &mut r)?;
    check_foreign(ctx, &mut r)?;

    // Group by area in the fixed order (stable: checks keep their order).
    r.checks.sort_by_key(|c| {
        AREAS
            .iter()
            .position(|(a, _)| *a == c.area)
            .unwrap_or(AREAS.len())
    });
    let summary = r.summary();
    if json {
        #[derive(Serialize)]
        struct Out<'a> {
            checks: &'a [Check],
            summary: &'a Summary,
        }
        let text = serde_json::to_string_pretty(&Out {
            checks: &r.checks,
            summary: &summary,
        })?;
        println!("{text}");
    } else {
        print_plain(&r, &summary);
    }
    if summary.failures > 0 {
        return Err(anyhow!(
            "{} failed; the hints above say how to fix {}",
            plural(summary.failures, "check", "checks"),
            if summary.failures == 1 { "it" } else { "them" }
        ));
    }
    Ok(())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn print_plain(r: &Report, s: &Summary) {
    let width = r
        .checks
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(28);
    let mut out = Vec::new();
    let mut area = "";
    for c in &r.checks {
        if c.area != area {
            if !area.is_empty() {
                out.push(String::new());
            }
            area = c.area;
            let title = AREAS
                .iter()
                .find(|(a, _)| *a == area)
                .map_or(area, |(_, t)| *t);
            out.push(title.to_string());
        }
        let mut detail = c.detail.lines();
        out.push(
            format!(
                "  {}  {:<width$}  {}",
                c.status.tag(),
                c.name,
                detail.next().unwrap_or("")
            )
            .trim_end()
            .to_string(),
        );
        for line in detail {
            out.push(
                format!("  {:4}  {:<width$}  {line}", "", "")
                    .trim_end()
                    .to_string(),
            );
        }
        if let Some(h) = &c.hint {
            out.push(format!("        hint: {h}"));
        }
    }
    out.push(String::new());
    let mut line = format!(
        "{} passed, {}, {}",
        s.passed,
        plural(s.warnings, "warning", "warnings"),
        plural(s.failures, "failure", "failures")
    );
    if s.skipped > 0 {
        line.push_str(&format!(", {} skipped", s.skipped));
    }
    out.push(line);
    println!("{}", out.join("\n"));
}

// ---------------------------------------------------------------------------
// Running helpers
// ---------------------------------------------------------------------------

/// Result of running an external program for a check.
enum Probe {
    /// The program (or `timeout`) is not installed or could not start.
    Missing(String),
    TimedOut,
    Done(Finished),
}

/// Run `program args…` under `timeout`, in its own process group, with
/// output captured. Only an interruption is an error.
fn probe<I, S>(ctx: &Ctx, secs: u32, program: &str, args: I) -> Result<Probe>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let Some(target) = tools::find(program) else {
        return Ok(Probe::Missing(format!("`{program}` is not installed")));
    };
    let Some(timeout) = tools::find("timeout") else {
        return Ok(Probe::Missing(
            "`timeout` (coreutils) is not installed".to_string(),
        ));
    };
    let cmd = Cmd::path(timeout)
        .arg("--kill-after=5")
        .arg(secs.to_string())
        .arg(target)
        .args(args)
        .own_process_group();
    ctx.check_cancel()?;
    let out = match cmd.capture(&ctx.cancel) {
        Ok(o) => o,
        Err(e) => {
            ctx.check_cancel()?;
            return Ok(Probe::Missing(format!("{e:#}")));
        }
    };
    if out.cancelled || ctx.cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    // 124: timed out; 137: killed after the grace period.
    if matches!(out.status.code(), Some(124 | 137)) {
        return Ok(Probe::TimedOut);
    }
    Ok(Probe::Done(out))
}

/// Last non-empty stderr line, or the exit status.
fn last_error(out: &Finished) -> String {
    let stderr = strip_ansi(&out.stderr_str());
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map_or_else(|| describe_status(out.status), str::to_string)
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Release and platform
// ---------------------------------------------------------------------------

fn check_release(ctx: &Ctx, r: &mut Report) {
    match &ctx.release {
        Some(rel) => r.pass(
            RELEASE,
            "release.json",
            format!(
                "{} {} (rev {}), platform {}, desktop {}",
                rel.name,
                rel.version,
                rel.rev.as_deref().map_or("unknown", short_rev),
                rel.platform,
                rel.desktop
            ),
        ),
        None => r.fail(
            RELEASE,
            "release.json",
            ctx.release_problem(),
            "every Rot generation installs /etc/rot/release.json; boot a working generation or \
             run `rot apply --now --flake /etc/nixos --host <name>`",
        ),
    }
}

/// `uname -m`.
fn uname_machine() -> Option<String> {
    let mut u = std::mem::MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: uname fills the structure it is given.
    if unsafe { libc::uname(u.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: uname succeeded, so the structure is initialised and
    // `machine` is NUL-terminated.
    let u = unsafe { u.assume_init() };
    let machine = unsafe { CStr::from_ptr(u.machine.as_ptr()) };
    Some(machine.to_string_lossy().into_owned())
}

fn check_platform(ctx: &Ctx, r: &mut Report) {
    let compatible = fs::read("/proc/device-tree/compatible").unwrap_or_default();
    let apple = compatible
        .split(|&b| b == 0)
        .any(|s| s.starts_with(b"apple,"));
    let model = fsutil::read_attr("/proc/device-tree/model").filter(|m| !m.is_empty());
    let machine = uname_machine();
    let cpu = machine.as_deref().unwrap_or("unknown CPU");

    match ctx.release.as_ref().map(|rel| rel.platform.as_str()) {
        None => r.skip(PLATFORM, "hardware", "unknown platform (no release metadata)", None),
        Some("apple-silicon") if apple => r.pass(
            PLATFORM,
            "hardware",
            format!("Apple Silicon ({})", model.as_deref().unwrap_or("Mac")),
        ),
        Some("apple-silicon") => r.fail(
            PLATFORM,
            "hardware",
            format!("platform is apple-silicon, but this machine is not an Apple Silicon Mac ({cpu})"),
            "set `platform = \"pc\";` and the matching `system` in /etc/nixos/flake.nix, then \
             `rot apply`",
        ),
        Some("pc") if apple => r.fail(
            PLATFORM,
            "hardware",
            "platform is pc, but this machine is an Apple Silicon Mac",
            "set `platform = \"apple-silicon\";` and `system = \"aarch64-linux\";` in \
             /etc/nixos/flake.nix, then `rot apply`",
        ),
        Some("pc") => r.pass(PLATFORM, "hardware", format!("PC ({cpu})")),
        Some(other) => r.warn(
            PLATFORM,
            "hardware",
            format!("unknown platform `{other}`"),
            "Rot knows the platforms pc and apple-silicon; check `platform` in /etc/nixos/flake.nix",
        ),
    }

    let built_for = fsutil::read_attr(Path::new(system::ACTIVE).join("system"));
    match (built_for, machine) {
        (Some(sys), Some(m)) if sys == format!("{m}-linux") => {
            r.pass(PLATFORM, "architecture", sys);
        }
        (Some(sys), Some(m)) => r.fail(
            PLATFORM,
            "architecture",
            format!("the active system is built for {sys}, but the CPU is {m}"),
            format!("set `system = \"{m}-linux\";` in /etc/nixos/flake.nix, then `rot apply`"),
        ),
        _ => r.skip(
            PLATFORM,
            "architecture",
            "could not read the active system's architecture",
            None,
        ),
    }

    if Path::new("/sys/firmware/efi").is_dir() {
        r.pass(PLATFORM, "UEFI", "booted through UEFI");
    } else {
        r.warn(
            PLATFORM,
            "UEFI",
            "this system was not started through UEFI",
            "Rot installs systemd-boot, which needs UEFI; enable UEFI boot in the firmware setup \
             (or keep the boot loader you configured yourself)",
        );
    }
}

// ---------------------------------------------------------------------------
// Host configuration
// ---------------------------------------------------------------------------

fn check_host(ctx: &Ctx, r: &mut Report, quick: bool, state: Option<&SystemState>) -> Result<()> {
    let Some(dir) = ctx.flake_dir_unchecked() else {
        r.fail(
            HOST,
            "flake directory",
            format!("unknown ({})", ctx.release_problem()),
            "pass --flake <dir> and --host <name>",
        );
        return Ok(());
    };
    if !dir.is_dir() {
        r.fail(
            HOST,
            "flake directory",
            format!("{} does not exist", dir.display()),
            "restore your host configuration; every generation keeps a copy in \
             /nix/var/nix/profiles/system/rot/host-source",
        );
        return Ok(());
    }
    if !dir.join("flake.nix").is_file() {
        r.fail(
            HOST,
            "flake.nix",
            format!("{} has no flake.nix", dir.display()),
            "restore it from /nix/var/nix/profiles/system/rot/host-source",
        );
        return Ok(());
    }
    r.pass(
        HOST,
        "flake.nix",
        dir.join("flake.nix").display().to_string(),
    );

    let lock_path = dir.join("flake.lock");
    let lock_ok = match lockfile::read(&lock_path) {
        Ok(None) => {
            r.fail(
                HOST,
                "flake.lock",
                format!("{} does not exist", lock_path.display()),
                "run `rot update` to lock the inputs",
            );
            false
        }
        Err(e) => {
            r.fail(
                HOST,
                "flake.lock",
                format!("{e:#}"),
                "restore it from /var/lib/rot/lock-backups or run `rot update`",
            );
            false
        }
        Ok(Some(lock)) => match lockfile::locked_input(&lock, &ctx.input) {
            Err(e) => {
                r.fail(
                    HOST,
                    "flake.lock",
                    format!("{e:#}"),
                    format!(
                        "the host flake must have an input `{}` that follows the Rot release; \
                         compare flake.nix with the template (`nix flake init -t <rot>#host`)",
                        ctx.input
                    ),
                );
                false
            }
            Ok(input) => {
                let days = input
                    .last_modified
                    .map(|t| (now_unix() - t).max(0) / 86_400);
                let detail = format!("{} → {} {}", ctx.input, input.source, input.describe());
                match days {
                    Some(d) if d > LOCK_MAX_AGE_DAYS => r.warn(
                        HOST,
                        "flake.lock",
                        format!("{detail}, {d} days old"),
                        "run `rot update` for security fixes and improvements",
                    ),
                    _ => r.pass(HOST, "flake.lock", detail),
                }
                true
            }
        },
    };

    check_settings(ctx, r, dir);

    let host = match ctx.host() {
        Ok(h) => Some(h),
        Err(e) => {
            r.fail(
                HOST,
                "host attribute",
                format!("{e:#}"),
                "pass --host <name>",
            );
            None
        }
    };

    match (quick, lock_ok, host) {
        (true, _, _) => r.skip(HOST, "evaluation", "skipped (--quick)", None),
        (false, true, Some(host)) => check_evaluation(ctx, r, dir, host)?,
        (false, _, _) => r.skip(
            HOST,
            "evaluation",
            "needs a flake.lock and a host attribute",
            Some("fix the problems above first"),
        ),
    }

    check_source(r, dir, state);
    Ok(())
}

/// rot.json: readable, valid for this system and tracked by Git; and no
/// foreign.json left from releases before rot.json.
fn check_settings(ctx: &Ctx, r: &mut Report, dir: &Path) {
    let leftover = dir.join("foreign.json");
    if leftover.exists() {
        r.warn(
            HOST,
            "foreign.json",
            format!(
                "{} is no longer read; package lists now live in foreign.packages of {SETTINGS_FILE}",
                leftover.display()
            ),
            "add its packages again with `rot pkg add <distro>:<name>…`, then delete foreign.json",
        );
    }
    let doc = match settings::Document::load(dir) {
        Ok(d) => d,
        Err(e) => {
            let text = format!("{e:#}");
            let detail = text.split("\nhint:").next().unwrap_or(&text).to_string();
            r.fail(HOST, SETTINGS_FILE, detail, "fix it with `rot edit rot`");
            return;
        }
    };
    if !doc.exists() {
        r.pass(
            HOST,
            SETTINGS_FILE,
            "not present: settings follow their defaults and your .nix files",
        );
        return;
    }
    if dir.join(".git").exists() && settings::git_tracked(ctx, dir, SETTINGS_FILE) == Some(false) {
        r.fail(
            HOST,
            SETTINGS_FILE,
            format!(
                "{} is not tracked by Git, so builds ignore it",
                doc.path.display()
            ),
            format!("run `git -C {} add {SETTINGS_FILE}`", dir.display()),
        );
        return;
    }
    match settings::Target::load(ctx) {
        Err(e) => r.skip(
            HOST,
            SETTINGS_FILE,
            format!("not checked: {e:#}"),
            Some("run `rot update` to move to a release with rot.json support"),
        ),
        Ok(t) => {
            let problems = t.problems(&doc);
            if problems.is_empty() {
                r.pass(
                    HOST,
                    SETTINGS_FILE,
                    format!("{} is valid", doc.path.display()),
                );
            } else {
                r.fail(
                    HOST,
                    SETTINGS_FILE,
                    problems.join("; "),
                    settings::EDIT_HINT,
                );
            }
        }
    }
}

fn check_evaluation(ctx: &Ctx, r: &mut Report, dir: &Path, host: &str) -> Result<()> {
    let flake = match build::flake_ref(dir) {
        Ok(f) => f,
        Err(e) => {
            r.fail(
                HOST,
                "evaluation",
                format!("{e:#}"),
                "move the host flake to a plain path",
            );
            return Ok(());
        }
    };
    let installable =
        format!("{flake}#nixosConfigurations.\"{host}\".config.system.build.toplevel.drvPath");
    note(format_args!(
        "evaluating nixosConfigurations.\"{host}\" (offline; --quick skips this)"
    ));
    let started = Instant::now();
    let args: [&OsStr; 7] = [
        OsStr::new("--extra-experimental-features"),
        OsStr::new("nix-command flakes"),
        OsStr::new("eval"),
        OsStr::new("--raw"),
        OsStr::new(&installable),
        OsStr::new("--no-update-lock-file"),
        OsStr::new("--offline"),
    ];
    let fix_hint = format!(
        "fix the problem in {}, then `rot apply`; `rot build` shows the full output",
        dir.display()
    );
    match probe(ctx, EVAL_TIMEOUT, "nix", args)? {
        Probe::Missing(m) => r.fail(
            HOST,
            "evaluation",
            m,
            "the nix command is part of every Rot system; boot a working generation",
        ),
        Probe::TimedOut => r.warn(
            HOST,
            "evaluation",
            format!("did not finish within {} minutes", EVAL_TIMEOUT / 60),
            "run `rot build` to watch the evaluation",
        ),
        Probe::Done(out) if out.success() => {
            let secs = started.elapsed().as_secs();
            let warnings = eval_warnings(&strip_ansi(&out.stderr_str()));
            if warnings.is_empty() {
                r.pass(HOST, "evaluation", format!("evaluates cleanly ({secs} s)"));
            } else {
                let mut detail = format!(
                    "evaluates with {}:",
                    plural(warnings.len(), "warning", "warnings")
                );
                for w in warnings.iter().take(8) {
                    detail.push_str("\n- ");
                    detail.push_str(w);
                }
                if warnings.len() > 8 {
                    detail.push_str(&format!("\n… and {} more", warnings.len() - 8));
                }
                r.warn(
                    HOST,
                    "evaluation",
                    detail,
                    "each warning names an option to change; they become errors in later releases",
                );
            }
        }
        Probe::Done(out) => {
            let stderr = strip_ansi(&out.stderr_str());
            if needs_network(&stderr) {
                r.warn(
                    HOST,
                    "evaluation",
                    "some locked inputs are not in the local store, and the doctor does not \
                     download them",
                    "run `rot build` (downloads them), then `rot doctor` again",
                );
            } else {
                let excerpt = error_excerpt(&stderr);
                let detail = if excerpt.is_empty() {
                    format!("nix eval failed ({})", describe_status(out.status))
                } else {
                    excerpt
                };
                r.fail(HOST, "evaluation", detail, fix_hint);
            }
        }
    }
    Ok(())
}

/// /etc/nixos against the source recorded in the next-boot generation.
fn check_source(r: &mut Report, dir: &Path, state: Option<&SystemState>) {
    let Some((target, id)) = state.and_then(|s| s.target.as_deref().map(|t| (t, s.target_id)))
    else {
        r.skip(
            HOST,
            "source",
            "no next-boot generation to compare with",
            None,
        );
        return;
    };
    let id = id.map_or_else(|| "?".to_string(), |n| n.to_string());
    let Some(src) = system::host_source(target) else {
        r.warn(
            HOST,
            "source",
            format!("generation {id} does not record the source it was built from"),
            "pass `hostSource = self;` to rot.lib.mkSystem in flake.nix, then `rot apply`",
        );
        return;
    };
    match source::diff_trees(&src, dir) {
        Ok(d) if d.is_empty() => {
            r.pass(
                HOST,
                "source",
                format!("{} matches generation {id}", dir.display()),
            );
        }
        Ok(d) => {
            let mut detail = format!(
                "{} file(s) differ from the source of generation {id}:",
                d.count()
            );
            for line in d.lines(8) {
                detail.push('\n');
                detail.push_str(line.trim_start());
            }
            r.warn(
                HOST,
                "source",
                detail,
                "these changes are not applied yet; `rot apply` builds them (untracked files \
                 in a Git repository need `git add`)",
            );
        }
        Err(e) => r.warn(
            HOST,
            "source",
            format!("could not compare: {e:#}"),
            format!("check the permissions of {}", dir.display()),
        ),
    }
}

// ---------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------

fn check_system(
    ctx: &Ctx,
    r: &mut Report,
    state: Result<&SystemState, &anyhow::Error>,
) -> Result<()> {
    match state {
        Err(e) => r.fail(
            SYSTEM,
            "generations",
            format!("could not read the system profile: {e:#}"),
            "check /nix/var/nix/profiles",
        ),
        Ok(state) => check_generations(r, state),
    }
    check_daemon(ctx, r)?;
    check_failed_units(ctx, r, false)?;
    check_appearance(ctx, r);
    Ok(())
}

/// The running system's palette data, its appearance and the contrast of
/// its colours.
fn check_appearance(ctx: &Ctx, r: &mut Report) {
    let palettes = match Palettes::load() {
        Ok(p) if !p.palettes.is_empty() => {
            r.pass(
                SYSTEM,
                "palettes",
                format!("{} palettes in {PALETTES_JSON}", p.ids().len()),
            );
            Some(p)
        }
        Ok(_) => {
            r.warn(
                SYSTEM,
                "palettes",
                format!("{PALETTES_JSON} lists no palettes"),
                "run `rot apply --now`",
            );
            None
        }
        Err(e) => {
            r.warn(
                SYSTEM,
                "palettes",
                format!("{e:#}"),
                "run `rot apply --now`; `rot theme list` needs this file",
            );
            None
        }
    };
    let Some(rel) = &ctx.release else {
        return;
    };
    let a = match Appearance::load(Path::new(CURRENT_APPEARANCE)) {
        Ok(a) => a,
        Err(e) => {
            r.warn(
                SYSTEM,
                "appearance",
                format!("{e:#}"),
                "run `rot apply --now` to build a system that records its appearance",
            );
            return;
        }
    };
    if let Some(p) = &palettes
        && let Some(problem) = p.palette_problem(&a.palette)
    {
        r.warn(
            SYSTEM,
            "appearance",
            problem,
            "`rot theme set <palette>` chooses a listed palette",
        );
        return;
    }
    if !a.modes.contains(&rel.mode) {
        r.fail(
            SYSTEM,
            "appearance",
            format!(
                "the system mode {} is not a mode of the {} palette ({})",
                rel.mode,
                a.palette,
                a.modes.join(", ")
            ),
            "`rot set mode <mode>` or `rot theme set <palette>`",
        );
        return;
    }
    if rel.desktop != "console" {
        let missing: Vec<String> = a
            .modes
            .iter()
            .map(|m| format!("/etc/rot/theme/{m}"))
            .filter(|d| !Path::new(d).is_dir())
            .collect();
        if !missing.is_empty() {
            r.warn(
                SYSTEM,
                "theme files",
                format!("missing: {}", missing.join(", ")),
                "run `rot apply --now`; if they stay missing, the desktop profile is incomplete",
            );
        }
    }
    if a.theme == "native" {
        r.pass(
            SYSTEM,
            "appearance",
            format!("native theme ({} mode)", rel.mode),
        );
        return;
    }
    let mut weak = Vec::new();
    for m in &a.modes {
        let Some(v) = a.variants.get(m) else {
            continue;
        };
        let pair =
            |fg: &str, bg: &str| -> Option<f64> { palettes::contrast(v.role(fg)?, v.role(bg)?) };
        for (fg, bg, min) in [
            ("text", "background", 4.5),
            ("accentText", "accent", 4.5),
            ("accent", "background", 3.0),
        ] {
            if let Some(c) = pair(fg, bg)
                && c < min
            {
                weak.push(format!("{m} {fg} on {bg} {c:.1}:1 (below {min}:1)"));
            }
        }
    }
    let what = format!("{} palette, accent {}", a.palette, a.accent);
    if weak.is_empty() {
        r.pass(SYSTEM, "appearance", format!("{what}; contrast fine"));
    } else {
        r.warn(
            SYSTEM,
            "contrast",
            format!("{what}: {}", weak.join("; ")),
            "a different accent (`rot theme set <palette> --accent <accent>`) or palette reads \
             better",
        );
    }
}

fn check_generations(r: &mut Report, state: &SystemState) {
    let number = |id: Option<u64>| id.map_or_else(|| "?".to_string(), |n| n.to_string());
    let (booted, active, target) = (
        state.booted.as_deref(),
        state.active.as_deref(),
        state.target.as_deref(),
    );
    let gen_of = |p: Option<&Path>| number(p.and_then(|p| state.generation_of(p)));
    match target {
        None => r.fail(
            SYSTEM,
            "boot state",
            format!("the system profile {} is missing", system::PROFILE),
            "boot a working generation from the boot menu and run `rot apply`",
        ),
        Some(t) if Some(t) == booted && Some(t) == active => r.pass(
            SYSTEM,
            "boot state",
            format!("generation {} is booted, active and the next-boot default", number(state.target_id)),
        ),
        Some(t) if Some(t) != booted => r.warn(
            SYSTEM,
            "boot state",
            format!(
                "reboot pending: generation {} is the next-boot default, generation {} is booted",
                number(state.target_id),
                gen_of(booted)
            ),
            "reboot when convenient to use the new kernel and boot-time components",
        ),
        Some(_) => r.warn(
            SYSTEM,
            "boot state",
            format!(
                "the running userspace (generation {}) is not the next-boot default (generation {})",
                gen_of(active),
                number(state.target_id)
            ),
            "`rot apply --now` activates the default again, or reboot",
        ),
    }

    let count = state.generations.len();
    if count > MAX_GENERATIONS {
        r.warn(
            SYSTEM,
            "generations",
            format!("{count} system generations are kept"),
            GC_HINT,
        );
    } else {
        r.pass(
            SYSTEM,
            "generations",
            format!("{count} system generation(s) kept"),
        );
    }
    let broken: Vec<String> = state
        .generations
        .iter()
        .filter(|g| g.path.is_none())
        .map(|g| g.id.to_string())
        .collect();
    if !broken.is_empty() {
        r.warn(
            SYSTEM,
            "generation links",
            format!("dangling generation link(s): {}", broken.join(", ")),
            "`rot clean` removes them; they cannot be booted",
        );
    }
}

fn check_daemon(ctx: &Ctx, r: &mut Report) -> Result<()> {
    let args = [
        "--extra-experimental-features",
        "nix-command",
        "store",
        "ping",
        "--store",
        "daemon",
        "--json",
    ];
    let hint = "check `systemctl status nix-daemon.socket nix-daemon.service`; \
                `sudo systemctl restart nix-daemon.socket` restarts it";
    match probe(ctx, QUERY_TIMEOUT, "nix", args)? {
        Probe::Missing(m) => r.fail(SYSTEM, "nix daemon", m, hint),
        Probe::TimedOut => r.fail(
            SYSTEM,
            "nix daemon",
            format!("no answer within {QUERY_TIMEOUT} s"),
            hint,
        ),
        Probe::Done(out) if out.success() => {
            let version = serde_json::from_slice::<Value>(&out.stdout)
                .ok()
                .and_then(|v| v.get("version").and_then(Value::as_str).map(str::to_string));
            r.pass(
                SYSTEM,
                "nix daemon",
                version.map_or_else(
                    || "reachable".to_string(),
                    |v| format!("reachable, version {v}"),
                ),
            );
        }
        Probe::Done(out) => r.fail(SYSTEM, "nix daemon", last_error(&out), hint),
    }
    Ok(())
}

/// `systemctl [--user] --failed`: the names of failed units.
fn check_failed_units(ctx: &Ctx, r: &mut Report, user: bool) -> Result<()> {
    let (area, name) = if user {
        (SESSION, "user units")
    } else {
        (SYSTEM, "system units")
    };
    let mut args = vec!["--failed", "--plain", "--no-legend", "--no-pager"];
    if user {
        args.insert(0, "--user");
    }
    match probe(ctx, QUERY_TIMEOUT, "systemctl", args)? {
        Probe::Done(out) if out.success() => {
            let units: Vec<String> = out
                .stdout_str()
                .lines()
                .filter_map(|l| {
                    l.trim()
                        .trim_start_matches(['●', '*', '×'])
                        .split_whitespace()
                        .next()
                        .map(str::to_string)
                })
                .collect();
            if units.is_empty() {
                r.pass(area, name, "no failed units");
                return Ok(());
            }
            let detail = format!("failed: {}", units.join(", "));
            let first = &units[0];
            let (scope, sudo) = if user { ("--user ", "") } else { ("", "sudo ") };
            let journal = if user {
                "journalctl --user"
            } else {
                "journalctl"
            };
            let hint = format!(
                "`systemctl {scope}status {first}` and `{journal} -b -u {first}` show why; \
                 `{sudo}systemctl {scope}reset-failed` clears the list once fixed"
            );
            if user {
                r.warn(area, name, detail, hint);
            } else {
                r.fail(area, name, detail, hint);
            }
        }
        Probe::Done(out) if user => r.skip(
            area,
            name,
            format!(
                "your service manager is not reachable ({})",
                last_error(&out)
            ),
            Some("run `rot doctor` inside your graphical or login session"),
        ),
        Probe::Done(out) => r.warn(
            area,
            name,
            format!("could not list units: {}", last_error(&out)),
            "check `systemctl --failed` yourself",
        ),
        Probe::TimedOut => r.warn(
            area,
            name,
            format!("systemctl did not answer within {QUERY_TIMEOUT} s"),
            "check `systemctl --failed` yourself",
        ),
        Probe::Missing(m) => r.warn(area, name, m, "check `systemctl --failed` yourself"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// Mount point of the EFI system partition: the first of /boot, /efi and
/// /boot/efi mounted with a FAT file system.
fn esp_mount() -> Option<PathBuf> {
    let mounts = fs::read_to_string("/proc/self/mounts").ok()?;
    let fat: Vec<&str> = mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (_dev, dir, fstype) = (f.next()?, f.next()?, f.next()?);
            matches!(fstype, "vfat" | "msdos").then_some(dir)
        })
        .collect();
    ["/boot", "/efi", "/boot/efi"]
        .into_iter()
        .find(|c| fat.contains(c))
        .map(PathBuf::from)
}

fn check_storage(r: &mut Report, esp: Option<&Path>) {
    let mut seen: Vec<(u64, &str)> = Vec::new();
    for path in ["/", "/nix"] {
        let name = format!("free space {path}");
        let dev = match fs::metadata(path) {
            Ok(m) => m.dev(),
            Err(e) => {
                r.warn(
                    STORAGE,
                    name,
                    format!("cannot read {path}: {e}"),
                    "check the mounts",
                );
                continue;
            }
        };
        if let Some((_, other)) = seen.iter().find(|(d, _)| *d == dev) {
            r.pass(STORAGE, name, format!("same file system as {other}"));
            continue;
        }
        seen.push((dev, path));
        match fs_space(Path::new(path)) {
            Ok((avail, total)) if total > 0 => {
                let fraction = avail as f64 / total as f64;
                let detail = format!(
                    "{} free of {} ({:.0}%)",
                    human_bytes(avail),
                    human_bytes(total),
                    fraction * 100.0
                );
                if avail < FAIL_FREE_BYTES {
                    r.fail(
                        STORAGE,
                        name,
                        format!("{detail}: too little for a system build"),
                        GC_HINT,
                    );
                } else if fraction < MIN_FREE_FRACTION {
                    r.warn(STORAGE, name, detail, GC_HINT);
                } else {
                    r.pass(STORAGE, name, detail);
                }
            }
            Ok(_) => r.skip(STORAGE, name, "the file system reports no size", None),
            Err(e) => r.warn(
                STORAGE,
                name,
                format!("statvfs failed: {e}"),
                "check the mounts",
            ),
        }
    }

    let Some(esp) = esp else {
        r.skip(
            STORAGE,
            "free space ESP",
            "no EFI system partition is mounted at /boot or /efi",
            Some("check fileSystems.\"/boot\" in hardware-configuration.nix"),
        );
        return;
    };
    let name = format!("free space {} (ESP)", esp.display());
    let esp_hint = format!(
        "{GC_HINT}; `boot.loader.systemd-boot.configurationLimit = 10;` keeps fewer kernels on the ESP"
    );
    match fs_space(esp) {
        Ok((avail, total)) => {
            let detail = format!("{} free of {}", human_bytes(avail), human_bytes(total));
            if avail < ESP_FAIL_BYTES {
                r.fail(
                    STORAGE,
                    name,
                    format!("{detail}: the next kernel and initrd may not fit"),
                    esp_hint,
                );
            } else if avail < ESP_WARN_BYTES {
                r.warn(STORAGE, name, detail, esp_hint);
            } else {
                r.pass(STORAGE, name, detail);
            }
        }
        Err(e) => r.warn(
            STORAGE,
            name,
            format!("statvfs failed: {e}"),
            "check the ESP mount",
        ),
    }
}

// ---------------------------------------------------------------------------
// Apple Silicon boot files
// ---------------------------------------------------------------------------

fn check_apple_boot(r: &mut Report, esp: Option<&Path>) {
    let Some(esp) = esp else {
        r.fail(
            BOOT,
            "ESP",
            "no EFI system partition is mounted at /boot",
            "the Mac loads m1n1 and the firmware from this installation's ESP; check \
             fileSystems.\"/boot\" in hardware-configuration.nix",
        );
        return;
    };
    let files: [(&str, &str, Status, &str); 3] = [
        (
            "m1n1 boot.bin",
            "m1n1/boot.bin",
            Status::Fail,
            "without it the Mac cannot start this installation; restore it from \
             m1n1/boot.bin.known-good as docs/recovery.md describes, or run \
             `sudo nixos-rebuild boot --install-bootloader --flake /etc/nixos`",
        ),
        (
            "m1n1 known-good",
            "m1n1/boot.bin.known-good",
            Status::Warn,
            "it is written after a complete boot; restart once into the current generation",
        ),
        (
            "peripheral firmware",
            "vendorfw/firmware.cpio",
            Status::Fail,
            "Wi-Fi, Bluetooth and other devices need it: in macOS run the Asahi installer and \
             choose \"Rebuild vendor firmware package\" (docs/install-apple-silicon.md)",
        ),
    ];
    for (name, rel, missing_status, hint) in files {
        let path = esp.join(rel);
        match fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() > 0 => {
                r.pass(
                    BOOT,
                    name,
                    format!("{} ({})", path.display(), human_bytes(m.len())),
                );
            }
            Ok(_) => r.add(
                BOOT,
                name,
                missing_status,
                format!("{} is empty or not a file", path.display()),
                Some(hint.to_string()),
            ),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => r.skip(
                BOOT,
                name,
                format!("{} is readable by root only", esp.display()),
                Some("run `sudo rot doctor` to check the boot files"),
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => r.add(
                BOOT,
                name,
                missing_status,
                format!("{} is missing", path.display()),
                Some(hint.to_string()),
            ),
            Err(e) => r.warn(
                BOOT,
                name,
                format!("{}: {e}", path.display()),
                "check the ESP",
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Session (the invoking user)
// ---------------------------------------------------------------------------

fn check_session(ctx: &Ctx, r: &mut Report) -> Result<()> {
    if tools::is_root() {
        r.skip(
            SESSION,
            "session",
            "skipped when run as root",
            Some("run `rot doctor` as your user to check your session"),
        );
        return Ok(());
    }
    check_failed_units(ctx, r, true)?;
    check_theme(ctx, r);
    Ok(())
}

fn check_theme(ctx: &Ctx, r: &mut Report) {
    let Some(rel) = &ctx.release else {
        return;
    };
    if rel.desktop == "console" {
        return;
    }
    if is_executable(Path::new(THEME_APPLY)) {
        r.pass(SESSION, "theme-apply", THEME_APPLY);
    } else {
        r.warn(
            SESSION,
            "theme-apply",
            format!("{THEME_APPLY} is missing, so `rot theme` cannot switch the appearance"),
            "run `rot apply --now`; if it stays missing, the desktop profile is incomplete",
        );
    }

    let default = theme::Mode::parse(&rel.mode).unwrap_or(theme::Mode::Dark);
    let mut wanted = default;
    match theme::appearance_conf() {
        Err(e) => r.skip(SESSION, "appearance.conf", format!("{e:#}"), None),
        Ok(conf) => match fsutil::read_opt(&conf) {
            Ok(None) => r.pass(
                SESSION,
                "appearance.conf",
                format!("not set; the system default ({}) applies", default.as_str()),
            ),
            Ok(Some(text)) => match text.lines().filter_map(theme::parse_mode_line).next_back() {
                None => r.pass(
                    SESSION,
                    "appearance.conf",
                    format!(
                        "no mode set; the system default ({}) applies",
                        default.as_str()
                    ),
                ),
                Some(v) => match theme::Mode::parse(v) {
                    Some(m) => {
                        wanted = m;
                        r.pass(SESSION, "appearance.conf", format!("mode={v}"));
                    }
                    None => r.warn(
                        SESSION,
                        "appearance.conf",
                        format!("{}: mode={v} is neither dark nor light", conf.display()),
                        "`rot theme dark` or `rot theme light` rewrites it",
                    ),
                },
            },
            Err(e) => r.warn(
                SESSION,
                "appearance.conf",
                format!("{e:#}"),
                "check the file's permissions",
            ),
        },
    }

    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        r.skip(SESSION, "theme link", "HOME is not set", None);
        return;
    };
    let link = home.join(".local/state/rot/theme");
    let fix = format!("`rot theme {}` sets it again", wanted.as_str());
    match fs::symlink_metadata(&link) {
        Err(e) if e.kind() == ErrorKind::NotFound => r.warn(
            SESSION,
            "theme link",
            format!("{} is missing", link.display()),
            format!("it is created when your session starts; log out and in, or {fix}"),
        ),
        Err(e) => r.warn(
            SESSION,
            "theme link",
            format!("{}: {e}", link.display()),
            fix,
        ),
        Ok(m) if !m.file_type().is_symlink() => r.warn(
            SESSION,
            "theme link",
            format!("{} is not a symbolic link", link.display()),
            format!("remove it; {fix}"),
        ),
        Ok(_) => {
            let target = fs::read_link(&link).unwrap_or_default();
            if !link.is_dir() {
                r.warn(
                    SESSION,
                    "theme link",
                    format!(
                        "{} points to {}, which does not exist",
                        link.display(),
                        target.display()
                    ),
                    fix,
                );
            } else if target.file_name() != Some(OsStr::new(wanted.as_str())) {
                r.warn(
                    SESSION,
                    "theme link",
                    format!(
                        "{} points to {}, but your mode is {}",
                        link.display(),
                        target.display(),
                        wanted.as_str()
                    ),
                    fix,
                );
            } else {
                r.pass(SESSION, "theme link", format!("→ {}", target.display()));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Packages from other distributions
// ---------------------------------------------------------------------------

fn check_foreign(ctx: &Ctx, r: &mut Report) -> Result<()> {
    // Problems of rot.json itself are reported under the host configuration.
    let host_lists = ctx
        .flake_dir_unchecked()
        .and_then(|d| settings::Document::load(d).ok())
        .filter(settings::Document::exists)
        .and_then(|doc| {
            let packages = pkg::foreign_lists(&doc).ok()?;
            let repos = pkg::foreign_repos(&doc).ok()?;
            let count: usize = packages.values().map(|s| s.len()).sum::<usize>()
                + repos.values().map(Vec::len).sum::<usize>();
            let ids: BTreeSet<String> = packages
                .into_iter()
                .filter(|(_, l)| !l.is_empty())
                .map(|(id, _)| id)
                .chain(
                    repos
                        .into_iter()
                        .filter(|(_, l)| !l.is_empty())
                        .map(|(id, _)| id),
                )
                .collect();
            Some((doc.path, ids, count))
        });
    let host_count = host_lists.as_ref().map_or(0, |(_, _, n)| *n);
    const ITEM: &str = "foreign";

    let distros = match pkg::load_distros() {
        Err(e) => {
            r.fail(
                FOREIGN,
                "distros.json",
                format!("{e:#}"),
                "run `rot apply --now`",
            );
            return Ok(());
        }
        Ok(None) => {
            if let Some((path, _, _)) = host_lists.as_ref().filter(|_| host_count > 0) {
                r.fail(
                    FOREIGN,
                    ITEM,
                    format!(
                        "{} lists {} but the foreign-packages group is disabled",
                        path.display(),
                        plural(
                            host_count,
                            "package or repository",
                            "packages and repositories"
                        )
                    ),
                    pkg::ENABLE_HINT,
                );
            }
            return Ok(());
        }
        Ok(Some(d)) => d,
    };

    if let Some((path, ids, _)) = &host_lists {
        let unknown: Vec<String> = ids
            .iter()
            .filter_map(|id| match distros.iter().find(|d| &d.id == id) {
                Some(d) if d.available() => None,
                Some(d) => Some(format!(
                    "{id} ({})",
                    d.unavailable.as_deref().unwrap_or_default()
                )),
                None => Some(format!("{id} (unknown)")),
            })
            .collect();
        if unknown.is_empty() {
            r.pass(
                FOREIGN,
                ITEM,
                format!(
                    "{}: {}",
                    path.display(),
                    plural(
                        host_count,
                        "package or repository",
                        "packages and repositories"
                    )
                ),
            );
        } else {
            r.fail(
                FOREIGN,
                ITEM,
                format!(
                    "{} names distributions not available on this system: {}",
                    path.display(),
                    unknown.join("; ")
                ),
                format!(
                    "available: {}; remove the others with `rot pkg remove`, `rot pkg repo \
                     remove` or `rot edit rot`",
                    distros
                        .iter()
                        .filter(|d| d.available())
                        .map(|d| d.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }

    let missing: Vec<&str> = ["podman", "distrobox", pkg::SYNC_TOOL]
        .into_iter()
        .filter(|t| tools::find(t).is_none())
        .collect();
    if missing.is_empty() {
        r.pass(
            FOREIGN,
            "tools",
            "podman, distrobox and rot-foreign-sync are installed",
        );
    } else {
        r.fail(
            FOREIGN,
            "tools",
            format!("not installed: {}", missing.join(", ")),
            "run `rot apply --now` so the running system includes the group",
        );
    }

    if tools::is_root() {
        r.skip(
            FOREIGN,
            "containers",
            "containers belong to users; skipped when run as root",
            Some("run `rot doctor` as your user to check your containers"),
        );
        return Ok(());
    }

    let local_bin = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    let on_path = local_bin.as_ref().is_some_and(|lb| {
        std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| &d == lb))
    });
    if on_path {
        r.pass(FOREIGN, "PATH", "~/.local/bin is on PATH");
    } else {
        r.warn(
            FOREIGN,
            "PATH",
            "~/.local/bin is not on PATH, so exported commands are not found",
            "log out and in again; if it persists, add it in your shell's configuration",
        );
    }

    let user = pkg::current_user();
    let declared = pkg::load_declared(Path::new(pkg::FOREIGN_DIR))?;
    let podman_ok = !missing.contains(&"podman");
    let mut with_repos = 0;
    for (id, d) in &declared {
        if d.is_empty() || !d.applies_to(user.as_deref()) {
            continue;
        }
        if !d.repos.is_empty() {
            with_repos += 1;
        }
        let state = match pkg::load_state(id) {
            Ok(s) => s,
            Err(e) => {
                r.warn(
                    FOREIGN,
                    format!("{id} state"),
                    format!("{e:#}"),
                    format!("`rot pkg sync {id}` rewrites it"),
                );
                None
            }
        };
        let sync_hint = format!("`rot pkg sync {id}` runs the update in the foreground");
        match &state {
            None => r.warn(
                FOREIGN,
                format!("{id} state"),
                "not set up for you yet",
                format!("{sync_hint}; the rot-foreign@{id} user service also does it after login"),
            ),
            Some(s) if s.ok == Some(false) => r.fail(
                FOREIGN,
                format!("{id} state"),
                format!(
                    "last sync failed{}: {}",
                    s.last_sync
                        .map(|t| format!(" on {}", utc_date(t)))
                        .unwrap_or_default(),
                    s.error.as_deref().unwrap_or("no error recorded")
                ),
                format!("{sync_hint} and shows the details"),
            ),
            Some(s) => {
                // Repositories are added together with the first package.
                let pending: Vec<String> = d
                    .packages
                    .iter()
                    .filter(|p| !s.managed.contains(p))
                    .cloned()
                    .chain(
                        d.repos
                            .iter()
                            .filter(|r| !d.packages.is_empty() && !s.repos.contains_key(&r.name))
                            .map(|r| format!("repository {}", r.name)),
                    )
                    .collect();
                if pending.is_empty() {
                    r.pass(
                        FOREIGN,
                        format!("{id} state"),
                        format!(
                            "{} installed{}, last sync {}",
                            plural(d.packages.len(), "package", "packages"),
                            if s.repos.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    ", {} added",
                                    plural(s.repos.len(), "repository", "repositories")
                                )
                            },
                            s.last_sync.map_or_else(|| "unknown".to_string(), utc_date)
                        ),
                    );
                } else {
                    r.warn(
                        FOREIGN,
                        format!("{id} state"),
                        format!("not installed yet: {}", pending.join(", ")),
                        sync_hint.clone(),
                    );
                }
            }
        }
        if podman_ok {
            check_container(ctx, r, id, state.is_some())?;
        }
    }

    if with_repos > 0 {
        r.skip(
            FOREIGN,
            "repositories",
            "whether third-party repositories answer is checked on demand only (doctor stays \
             offline)",
            Some("`rot pkg repo check` fetches and verifies their keys and indexes"),
        );
    }

    // What Rot added for distributions no longer declared, and launchers
    // on the host that do not match the state.
    for id in distros.iter().map(|d| d.id.as_str()) {
        let state = pkg::load_state(id).ok().flatten();
        if !declared.get(id).is_some_and(|d| !d.is_empty())
            && let Some(s) = &state
            && !(s.managed.is_empty() && s.repos.is_empty())
        {
            r.warn(
                FOREIGN,
                format!("{id} state"),
                format!(
                    "no longer declared, but Rot still has {} and {} added",
                    plural(s.managed.len(), "package", "packages"),
                    plural(s.repos.len(), "repository", "repositories")
                ),
                format!("`rot pkg sync {id}` removes them"),
            );
        }
        check_exports(r, id, state.as_ref());
    }
    Ok(())
}

/// Launchers exported from `rot-<id>`: those the state lists that are
/// gone, and those on the host that the state does not list (left over
/// from a deleted state or container, or exported by hand).
fn check_exports(r: &mut Report, id: &str, state: Option<&pkg::SyncState>) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let container = pkg::container_name(id);
    let listed: BTreeSet<PathBuf> = state
        .map(|s| {
            s.exported
                .apps
                .iter()
                .chain(&s.exported.bins)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    let entries = |dir: &str| {
        fs::read_dir(home.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
    };
    let app_prefix = format!("{container}-");
    let marker = format!("# name: {container}");
    let found: Vec<PathBuf> = entries(".local/share/applications")
        .filter(|p| {
            p.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| n.starts_with(&app_prefix) && n.ends_with(".desktop"))
        })
        .chain(entries(".local/bin").filter(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() < 64 * 1024)
                && fs::read_to_string(p).is_ok_and(|t| {
                    t.lines().any(|l| l == "# distrobox_binary") && t.lines().any(|l| l == marker)
                })
        }))
        .collect();
    let show = |paths: &[&PathBuf]| {
        let mut s: Vec<String> = paths
            .iter()
            .take(3)
            .map(|p| p.display().to_string())
            .collect();
        if paths.len() > 3 {
            s.push(format!("and {} more", paths.len() - 3));
        }
        s.join(", ")
    };
    let check = format!("{id} launchers");
    let missing: Vec<&PathBuf> = listed.iter().filter(|p| !p.exists()).collect();
    let orphans: Vec<&PathBuf> = found.iter().filter(|p| !listed.contains(*p)).collect();
    if !missing.is_empty() {
        r.warn(
            FOREIGN,
            check.clone(),
            format!("exported launchers are missing: {}", show(&missing)),
            format!("`rot pkg sync {id}` exports them again"),
        );
    }
    if !orphans.is_empty() {
        r.warn(
            FOREIGN,
            check.clone(),
            format!(
                "launchers for {container} that Rot did not export: {}",
                show(&orphans)
            ),
            "delete them if you no longer use them; they start programs inside the container",
        );
    }
    if missing.is_empty() && orphans.is_empty() && !listed.is_empty() {
        r.pass(
            FOREIGN,
            check,
            format!(
                "{} exported and in place",
                plural(listed.len(), "launcher", "launchers")
            ),
        );
    }
}

fn check_container(ctx: &Ctx, r: &mut Report, id: &str, synced: bool) -> Result<()> {
    let name = pkg::container_name(id);
    let check = format!("{id} container");
    let hint = format!("`rot pkg sync {id}` creates it again");
    match probe(
        ctx,
        QUERY_TIMEOUT,
        "podman",
        ["container", "exists", name.as_str()],
    )? {
        Probe::Done(out) => match out.status.code() {
            Some(0) => r.pass(FOREIGN, check, format!("{name} exists")),
            Some(1) if synced => r.fail(FOREIGN, check, format!("{name} is missing"), hint),
            Some(1) => r.warn(FOREIGN, check, format!("{name} does not exist yet"), hint),
            _ => r.warn(
                FOREIGN,
                check,
                format!("podman could not tell: {}", last_error(&out)),
                "check `podman info`",
            ),
        },
        Probe::TimedOut => r.warn(
            FOREIGN,
            check,
            format!("podman did not answer within {QUERY_TIMEOUT} s"),
            "check `podman info`",
        ),
        Probe::Missing(m) => r.warn(FOREIGN, check, m, "run `rot apply --now`"),
    }
    Ok(())
}
