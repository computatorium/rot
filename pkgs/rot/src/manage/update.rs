//! `rot apply` and `rot update`: build first, then stage the exact closure.

use std::cmp::Ordering;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use serde_json::Value;

use crate::common::process::{Cmd, Elevation};
use crate::common::release::ReleaseInfo;

use super::Ctx;
use super::autoupdate;
use super::build::{self, Mode, Proposed, StageArgs, Staging};
use super::lockfile::{self, LockedInput};
use super::nix;
use super::system::SystemState;
use super::util::{
    Cancelled, note, now_unix, run_attached, short_rev, take_lock, user_temp_dir, utc_date,
    utc_stamp, warn,
};

/// Root-owned directory of lockfile backups (last [`KEEP_BACKUPS`] kept).
const LOCK_BACKUPS: &str = "/var/lib/rot/lock-backups";
const KEEP_BACKUPS: usize = 10;

/// Changelog lines and package changes shown without `--verbose`.
const BRIEF_LINES: usize = 20;

const SUDO: Elevation = Elevation::Sudo { interactive: true };

#[derive(Clone, Copy, Debug, Default, Args)]
pub struct UpdateArgs {
    #[command(flatten)]
    pub stage: StageArgs,

    /// Show Nix's build output, the whole changelog and every package change
    #[arg(long, short)]
    pub verbose: bool,

    /// What rot-update.service runs: as root, only when the machine can
    /// spare it, always for the next boot (see /run/current-system/sw/share/doc/rot/updating.md)
    #[arg(long, conflicts_with_all = ["now", "dry_run", "verbose"])]
    pub auto: bool,
}

/// `rot apply [--now] [--dry-run]`.
pub fn apply(ctx: &Ctx, args: StageArgs) -> Result<()> {
    if args.dry_run {
        return build::preview(ctx, Proposed::Current, args.mode());
    }
    let _lock = take_lock()?;
    let built = build::build(ctx, false)?;
    ctx.check_cancel()?;
    build::verify_host_source(ctx, &built.path)?;
    stage_built(ctx, &built.path, args.mode())
}

/// Stage a freshly built closure unless it already is what was asked for.
pub(super) fn stage_built(ctx: &Ctx, path: &Path, mode: Mode) -> Result<()> {
    let state = SystemState::read()?;
    let is_target = state.target.as_deref() == Some(path);
    let is_active = state.active.as_deref() == Some(path);
    if is_target && (mode == Mode::Boot || is_active) {
        let id = state
            .target_id
            .map_or_else(|| "?".to_string(), |n| n.to_string());
        note(format_args!(
            "no changes: the build is identical to generation {id}, which is already the \
             next-boot default{}",
            if is_active { " and active" } else { "" }
        ));
        if mode == Mode::Boot && !is_active {
            note("run `rot apply --now` to activate it without rebooting");
        }
        return Ok(());
    }
    ctx.check_cancel()?;
    let after = build::stage(ctx, Staging::StorePath(path), mode)?;
    build::report_staged(&after, path, mode);
    Ok(())
}

/// What an update did.
pub enum Outcome {
    /// Nothing new: the input is at its newest revision, or the build is
    /// the next-boot default already.
    Current,
    /// A new system is staged.
    Staged(Ready),
}

/// A staged update, for notifications and the recorded state.
pub struct Ready {
    pub path: PathBuf,
    pub generation: Option<u64>,
    /// "Rot 0.2.0", or "Rot 0.1.0 (rev 1a2b3c4d5e6f)" within one version.
    pub title: String,
    /// The headline of the new version's changelog section.
    pub headline: Option<String>,
}

/// `rot update [--now] [--dry-run] [--verbose] [--auto]`.
pub fn update(ctx: &Ctx, args: UpdateArgs) -> Result<()> {
    if args.auto {
        return autoupdate::run(ctx);
    }
    let ctx = ctx.with_quiet(!args.verbose);
    let mode = args.stage.mode();
    if args.stage.dry_run {
        return update_dry_run(&ctx, mode, args.verbose);
    }
    let _lock = take_lock()?;
    if let Outcome::Current = update_locked(&ctx, mode, args.verbose)? {
        already_current(&ctx, mode)?;
    }
    autoupdate::forget_failure(&ctx);
    Ok(())
}

/// Update the Rot input, show what it brings, build, and stage. The caller
/// holds the Rot lock.
pub(super) fn update_locked(ctx: &Ctx, mode: Mode, verbose: bool) -> Result<Outcome> {
    let dir = ctx.flake_dir()?;
    ctx.host()?;
    let lock_path = dir.join("flake.lock");
    let input = ctx.input.as_str();

    let before_text = fs::read(&lock_path).map(Some).or_else(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e).with_context(|| format!("reading {}", lock_path.display()))
        }
    })?;
    let old_lock = lockfile::read(&lock_path)?;
    let old = match &old_lock {
        Some(v) => Some(lockfile::locked_input(v, input).with_context(|| {
            format!(
                "input `{input}` (host.input in /etc/rot/release.json) is not in {}",
                lock_path.display()
            )
        })?),
        None => None,
    };

    let backup = match &before_text {
        Some(_) => Some(Backup::create(ctx, &lock_path)?),
        None => {
            warn(format_args!(
                "{} does not exist yet; it will be created with all inputs locked",
                lock_path.display()
            ));
            None
        }
    };

    note(format_args!(
        "checking for a new Rot release (input `{input}` of {})",
        dir.display()
    ));
    let cmd = Cmd::tool("nix")?
        .args(["flake", "update"])
        .arg(input)
        .arg("--flake")
        .arg(dir)
        .args(["--extra-experimental-features", "nix-command flakes"])
        .elevate(SUDO);
    if let Err(e) = run_attached(ctx, &cmd, "updating the lockfile") {
        restore_if_changed(ctx, &lock_path, before_text.as_deref(), backup.as_ref());
        return Err(e);
    }

    let after_text = fs::read(&lock_path).ok();
    let new_lock = lockfile::read(&lock_path)?
        .ok_or_else(|| anyhow!("{} is missing after the update", lock_path.display()))?;
    let new = lockfile::locked_input(&new_lock, input)?;

    if after_text == before_text {
        note(format_args!(
            "Rot is up to date: `{input}` is at its newest revision, {}",
            new.describe()
        ));
        if let Some(b) = &backup {
            // An identical copy would only push older useful backups out.
            b.discard(ctx);
        }
        return Ok(Outcome::Current);
    }
    if let Some(b) = &backup {
        prune_backups(ctx, Path::new(LOCK_BACKUPS), &b.path);
    }
    let notes = ReleaseNotes::read(
        ctx,
        dir,
        None,
        (old_lock.as_ref(), &new_lock),
        (old.as_ref(), &new),
    );
    notes.print(verbose);

    let built =
        build::build(ctx, false).and_then(|b| build::verify_host_source(ctx, &b.path).map(|()| b));
    let built = match built {
        Ok(b) => b,
        Err(e) => {
            restore_if_changed(ctx, &lock_path, before_text.as_deref(), backup.as_ref());
            return Err(e);
        }
    };
    if ctx.cancel.is_cancelled() {
        restore_if_changed(ctx, &lock_path, before_text.as_deref(), backup.as_ref());
        return Err(Cancelled.into());
    }

    let before = SystemState::read()?;
    let unchanged = before.target.as_deref() == Some(built.path.as_path());
    if let Some(base) = before.target.as_deref().or(before.active.as_deref()) {
        package_changes(ctx, base, &built.path, verbose);
    }
    stage_built(ctx, &built.path, mode).inspect_err(|_| {
        note(format_args!(
            "{} keeps the updated `{input}` revision; run `rot apply` to try staging again",
            lock_path.display()
        ));
    })?;
    if unchanged {
        return Ok(Outcome::Current);
    }
    let generation = SystemState::read()
        .ok()
        .and_then(|s| s.generation_of(&built.path));
    Ok(Outcome::Staged(Ready {
        path: built.path,
        generation,
        title: notes.title(),
        headline: notes.headline(),
    }))
}

/// After "nothing new": say what is still waiting, and with `--now`
/// switch to a newer system that an earlier (automatic) update prepared.
fn already_current(ctx: &Ctx, mode: Mode) -> Result<()> {
    let state = SystemState::read()?;
    let Some(target) = state.target.clone() else {
        return Ok(());
    };
    let id = state
        .target_id
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    let active = state.active.as_deref() == Some(target.as_path());
    if state.booted.as_deref() == Some(target.as_path()) && active {
        return Ok(());
    }
    match mode {
        Mode::Switch if !active => {
            note(format_args!(
                "generation {id}, prepared earlier for the next boot, is newer than the running \
                 system; switching to it"
            ));
            stage_built(ctx, &target, Mode::Switch)
        }
        Mode::Switch => {
            note(format_args!(
                "generation {id} is active; restart to also use its kernel and boot-time components"
            ));
            Ok(())
        }
        Mode::Boot => {
            note(format_args!(
                "generation {id} is prepared for the next boot: restart to use it, or run \
                 `rot update --now` to switch to it at once"
            ));
            Ok(())
        }
    }
}

/// Lock the newest Rot revision into a private copy of flake.lock and
/// preview the system built with it; /etc/nixos is not touched.
fn update_dry_run(ctx: &Ctx, mode: Mode, verbose: bool) -> Result<()> {
    let dir = ctx.flake_dir()?;
    ctx.host()?;
    let input = ctx.input.as_str();
    let tmp = user_temp_dir("update")?;
    let new_lock_path = tmp.0.join("flake.lock");
    note(format_args!(
        "checking for a new Rot release (input `{input}` of {})",
        dir.display()
    ));
    let cmd = nix::cmd()?
        .args(["flake", "update"])
        .arg(input)
        .arg("--flake")
        .arg(dir)
        .arg("--output-lock-file")
        .arg(&new_lock_path);
    run_attached(ctx, &cmd, "checking for updates")?;
    let old_lock = lockfile::read(&dir.join("flake.lock"))?;
    let new_lock = lockfile::read(&new_lock_path)?
        .ok_or_else(|| anyhow!("nix flake update did not write {}", new_lock_path.display()))?;
    let old = old_lock
        .as_ref()
        .map(|v| lockfile::locked_input(v, input))
        .transpose()?;
    let new = lockfile::locked_input(&new_lock, input)?;
    if old.as_ref() == Some(&new) {
        note(format_args!(
            "Rot is up to date: `{input}` is at its newest revision, {}",
            new.describe()
        ));
    } else {
        ReleaseNotes::read(
            ctx,
            dir,
            Some(&new_lock_path),
            (old_lock.as_ref(), &new_lock),
            (old.as_ref(), &new),
        )
        .print(verbose);
    }
    build::preview(ctx, Proposed::Lock(&new_lock_path), mode)
}

// ---------------------------------------------------------------------------
// What an update brings
// ---------------------------------------------------------------------------

/// Versions, Nixpkgs dates and changelog entries between the installed
/// system and the newly locked Rot revision.
struct ReleaseNotes {
    from_version: Option<String>,
    from_rev: Option<String>,
    to_version: Option<String>,
    to_rev: Option<String>,
    nixpkgs: (Option<LockedInput>, Option<LockedInput>),
    /// The new release's source, when it could be located.
    source: Option<PathBuf>,
    sections: Vec<Section>,
}

impl ReleaseNotes {
    /// `reference`: the lockfile to read instead of the host's (dry runs).
    /// Problems reading the new source only warn: they never stop an update.
    fn read(
        ctx: &Ctx,
        dir: &Path,
        reference: Option<&Path>,
        locks: (Option<&Value>, &Value),
        rot: (Option<&LockedInput>, &LockedInput),
    ) -> ReleaseNotes {
        let installed = SystemState::read()
            .ok()
            .and_then(|s| s.target)
            .and_then(|t| ReleaseInfo::load_from(&t.join("rot/release.json")).ok())
            .or_else(|| ctx.release.clone());
        let nixpkgs =
            |lock: Option<&Value>| lock.and_then(|v| lockfile::locked_input(v, "nixpkgs").ok());
        let source = match release_source(ctx, dir, reference) {
            Ok(p) => Some(p),
            Err(e) => {
                if e.downcast_ref::<Cancelled>().is_none() {
                    warn(format_args!(
                        "could not read the new release's changelog: {e:#}"
                    ));
                }
                None
            }
        };
        let to_version = source.as_deref().and_then(source_version);
        let from_version = installed.as_ref().map(|r| r.version.clone());
        let sections = source
            .as_deref()
            .and_then(|s| fs::read_to_string(s.join("CHANGELOG.md")).ok())
            .map(|text| {
                between(
                    parse_changelog(&text),
                    from_version.as_deref(),
                    to_version.as_deref(),
                )
            })
            .unwrap_or_default();
        ReleaseNotes {
            from_rev: installed
                .and_then(|r| r.rev)
                .or_else(|| rot.0.and_then(|o| o.rev.clone())),
            from_version,
            to_version,
            to_rev: rot.1.rev.clone(),
            nixpkgs: (nixpkgs(locks.0), nixpkgs(Some(locks.1))),
            source,
            sections,
        }
    }

    fn new_version(&self) -> bool {
        self.to_version.is_some() && self.to_version != self.from_version
    }

    fn title(&self) -> String {
        let version = self.to_version.as_deref().unwrap_or("update");
        match (&self.to_rev, self.new_version()) {
            (Some(rev), false) => format!("Rot {version} (rev {})", short_rev(rev)),
            _ => format!("Rot {version}"),
        }
    }

    fn headline(&self) -> Option<String> {
        let to = self.to_version.as_deref()?;
        self.sections
            .iter()
            .find(|s| s.version == to)
            .and_then(|s| s.headline.clone())
    }

    fn print(&self, verbose: bool) {
        let rev = |r: &Option<String>| r.as_deref().map_or("unknown", short_rev).to_string();
        let version = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".to_string());
        if self.new_version() && self.from_version.is_some() {
            note(format_args!(
                "Rot {} → {} (rev {} → {})",
                version(&self.from_version),
                version(&self.to_version),
                rev(&self.from_rev),
                rev(&self.to_rev)
            ));
        } else {
            note(format_args!(
                "Rot {}, rev {} → {}",
                version(&self.to_version),
                rev(&self.from_rev),
                rev(&self.to_rev)
            ));
        }
        let date = |i: &Option<LockedInput>| i.as_ref().and_then(|i| i.last_modified).map(utc_date);
        match (date(&self.nixpkgs.0), date(&self.nixpkgs.1)) {
            (Some(a), Some(b)) if a == b => note(format_args!("Nixpkgs {b} (unchanged)")),
            (Some(a), Some(b)) => note(format_args!("Nixpkgs {a} → {b}")),
            (None, Some(b)) => note(format_args!("Nixpkgs {b}")),
            _ => {}
        }
        if self.sections.is_empty() {
            return;
        }
        let mut out = vec!["What's new:".to_string()];
        let mut budget = if verbose { usize::MAX } else { BRIEF_LINES };
        let mut hidden = 0;
        for s in &self.sections {
            let mut head = format!("  {}", s.version);
            if let Some(d) = &s.date {
                head.push_str(&format!(" ({d})"));
            }
            if let Some(h) = &s.headline {
                head.push_str(&format!(": {h}"));
            }
            out.push(head);
            for line in &s.body {
                if budget == 0 {
                    hidden += 1;
                    continue;
                }
                budget -= 1;
                out.push(
                    match line.strip_prefix("### ") {
                        Some(kind) => format!("    {kind}"),
                        None => format!("      {}", line.trim_start()),
                    }
                    .trim_end()
                    .to_string(),
                );
            }
        }
        if hidden > 0 {
            let full = self.source.as_ref().map_or_else(
                || "`rot update --verbose`".to_string(),
                |s| format!("{}/CHANGELOG.md", s.display()),
            );
            out.push(format!("  … {hidden} more line(s): {full}"));
        }
        eprintln!("{}", out.join("\n"));
    }
}

/// Store path of the Rot input as `flake.lock` (or `reference`) locks it.
/// `nix flake update` fetched it already, so `--dry-run` only computes it.
fn release_source(ctx: &Ctx, dir: &Path, reference: Option<&Path>) -> Result<PathBuf> {
    let mut cmd = nix::cmd()?.args([
        "flake",
        "archive",
        "--json",
        "--dry-run",
        "--no-update-lock-file",
        "--no-write-lock-file",
    ]);
    if let Some(r) = reference {
        cmd = cmd.arg("--reference-lock-file").arg(r);
    }
    let cmd = cmd.arg(build::flake_ref(dir)?);
    let out = nix::offline_first(ctx, &cmd)?;
    if !out.success() {
        bail!(out.describe_failure("locating the new release"));
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .context("unexpected output from nix flake archive --json")?;
    let path = v
        .pointer(&format!("/inputs/{}/path", ctx.input))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("nix flake archive does not list input `{}`", ctx.input))?;
    if !path.is_dir() {
        bail!("{} is not in the store", path.display());
    }
    Ok(path)
}

/// `version` in a Rot source's release/release.nix.
fn source_version(src: &Path) -> Option<String> {
    let text = fs::read_to_string(src.join("release/release.nix")).ok()?;
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("version = \"")?;
        let (v, tail) = rest.split_once('"')?;
        (tail.trim() == ";" && parse_version(v).is_some()).then(|| v.to_string())
    })
}

/// One version's section of CHANGELOG.md.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub version: String,
    pub date: Option<String>,
    /// The first paragraph: one sentence, used in notifications.
    pub headline: Option<String>,
    /// The rest: `### Added` style headings and list items.
    pub body: Vec<String>,
}

/// Released versions of a Keep a Changelog file, newest first as written.
/// `## [Unreleased]`, HTML comments and link definitions are left out.
pub fn parse_changelog(text: &str) -> Vec<Section> {
    let mut out = Vec::new();
    let mut cur: Option<Section> = None;
    let mut in_comment = false;
    let mut headline_open = false;
    for line in text.lines() {
        let t = line.trim_end();
        if in_comment {
            in_comment = !t.contains("-->");
            continue;
        }
        if t.trim_start().starts_with("<!--") {
            in_comment = !t.contains("-->");
            continue;
        }
        if t.starts_with('#') && !t.starts_with("###") {
            out.extend(cur.take());
            headline_open = false;
            cur = t.strip_prefix("## ").and_then(parse_heading);
            continue;
        }
        let Some(s) = cur.as_mut() else { continue };
        if t.starts_with('[') && t.contains("]: ") {
            continue;
        }
        let blank = t.trim().is_empty();
        if s.body.is_empty() && is_paragraph(t) {
            match &mut s.headline {
                None => {
                    s.headline = Some(t.trim().to_string());
                    headline_open = true;
                    continue;
                }
                Some(h) if headline_open => {
                    h.push(' ');
                    h.push_str(t.trim());
                    continue;
                }
                Some(_) => {}
            }
        }
        if blank {
            headline_open = false;
            if s.body.last().is_none_or(|l| l.is_empty()) {
                continue;
            }
        }
        s.body.push(t.to_string());
    }
    out.extend(cur);
    for s in &mut out {
        while s.body.last().is_some_and(|l| l.is_empty()) {
            s.body.pop();
        }
    }
    out
}

fn is_paragraph(line: &str) -> bool {
    let t = line.trim_start();
    !t.is_empty()
        && !t.starts_with(['#', '-', '*', '+', '>', '|', '`'])
        && !t
            .split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `[0.2.0] - 2026-12-20`, `0.2.0 - 2026-12-20`, `[v0.2.0]`.
fn parse_heading(h: &str) -> Option<Section> {
    let (version, rest) = match h.trim().split_once(" - ") {
        Some((v, d)) => (v, Some(d.trim())),
        None => (h.trim(), None),
    };
    let version = version.trim_start_matches('[').trim_end_matches(']');
    let version = version.strip_prefix('v').unwrap_or(version);
    parse_version(version)?;
    Some(Section {
        version: version.to_string(),
        date: rest.filter(|d| !d.is_empty()).map(str::to_string),
        headline: None,
        body: Vec::new(),
    })
}

/// MAJOR.MINOR.PATCH[-PRERELEASE] as numbers and pre-release identifiers.
fn parse_version(v: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some(_) => return None,
        None => (v, None),
    };
    let nums: Vec<u64> = core
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    (nums.len() == 3).then_some((nums, pre))
}

/// Semantic version order: a pre-release sorts before its release.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (an, ap) = parse_version(a)?;
    let (bn, bp) = parse_version(b)?;
    Some(an.cmp(&bn).then_with(|| match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let ids = |s: &str| -> Vec<String> { s.split('.').map(str::to_string).collect() };
            let (x, y) = (ids(x), ids(y));
            for (i, j) in x.iter().zip(&y) {
                let o = match (i.parse::<u64>(), j.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => i.cmp(j),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
            x.len().cmp(&y.len())
        }
    }))
}

/// Sections newer than `from` and not newer than `to`. Without `from`,
/// only the `to` section; without `to`, everything newer than `from`.
fn between(sections: Vec<Section>, from: Option<&str>, to: Option<&str>) -> Vec<Section> {
    sections
        .into_iter()
        .filter(|s| {
            let v = s.version.as_str();
            let upto =
                to.is_none_or(|t| compare_versions(v, t).is_some_and(|o| o != Ordering::Greater));
            let after = match from {
                Some(f) => compare_versions(v, f) == Some(Ordering::Greater),
                None => to.is_some_and(|t| compare_versions(v, t) == Some(Ordering::Equal)),
            };
            upto && after
        })
        .collect()
}

/// Package version changes between two system closures
/// (`nix store diff-closures`). Only warns on failure.
fn package_changes(ctx: &Ctx, base: &Path, new: &Path, verbose: bool) {
    let out = nix::cmd().and_then(|cmd| {
        cmd.args(["store", "diff-closures"])
            .arg(base)
            .arg(new)
            .own_process_group()
            .capture(&ctx.cancel)
    });
    let text = match out {
        Ok(out) if out.success() => nix::strip_ansi(&out.stdout_str()),
        Ok(out) => {
            if !out.cancelled {
                warn(out.describe_failure("comparing packages"));
            }
            return;
        }
        Err(e) => {
            warn(format_args!("{e:#}"));
            return;
        }
    };
    let c = ClosureDiff::parse(&text);
    let mut counts = Vec::new();
    for (n, what) in [
        (c.updated, "updated"),
        (c.added, "added"),
        (c.removed, "removed"),
        (c.rebuilt, "rebuilt"),
    ] {
        if n > 0 {
            counts.push(format!("{n} {what}"));
        }
    }
    if counts.is_empty() {
        note("no package changes");
        return;
    }
    note(format_args!("package changes: {}", counts.join(", ")));
    let shown: Vec<&String> = c
        .versions
        .iter()
        .chain(c.sizes.iter().filter(|_| verbose))
        .collect();
    let limit = if verbose { usize::MAX } else { BRIEF_LINES };
    let mut out: Vec<String> = shown.iter().take(limit).map(|l| format!("  {l}")).collect();
    if shown.len() > limit {
        out.push(format!(
            "  … {} more (`rot update --verbose` lists every change)",
            shown.len() - limit
        ));
    }
    if !out.is_empty() {
        eprintln!("{}", out.join("\n"));
    }
}

/// `nix store diff-closures` output: `name: old → new, ±size` for version
/// changes (`∅` for none), `name: ±size` for rebuilds of the same version.
#[derive(Debug, Default, PartialEq, Eq)]
struct ClosureDiff {
    updated: usize,
    added: usize,
    removed: usize,
    rebuilt: usize,
    versions: Vec<String>,
    sizes: Vec<String>,
}

impl ClosureDiff {
    fn parse(text: &str) -> ClosureDiff {
        let mut d = ClosureDiff::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Some((_, change)) = line.split_once(": ") else {
                continue;
            };
            if !change.contains('→') {
                d.rebuilt += 1;
                d.sizes.push(line.to_string());
                continue;
            }
            if change.starts_with("∅ →") {
                d.added += 1;
            } else if change.contains("→ ∅") {
                d.removed += 1;
            } else {
                d.updated += 1;
            }
            d.versions.push(line.to_string());
        }
        d
    }
}

/// A root-owned copy of flake.lock taken before the update.
struct Backup {
    path: PathBuf,
    mode: u32,
    uid: u32,
    gid: u32,
}

impl Backup {
    fn create(ctx: &Ctx, lock_path: &Path) -> Result<Backup> {
        let meta =
            fs::metadata(lock_path).with_context(|| format!("reading {}", lock_path.display()))?;
        let dir = Path::new(LOCK_BACKUPS);
        // 0755: names are listable for pruning; the copies themselves are 0600.
        let mkdir = Cmd::tool("install")?
            .args(["-d", "-m", "0755", "-o", "root", "-g", "root", "--"])
            .arg(dir)
            .elevate(SUDO);
        run_attached(ctx, &mkdir, "creating the lockfile backup directory")?;

        let base = format!("flake.lock.{}", utc_stamp(now_unix()));
        let mut path = dir.join(&base);
        let mut n = 2;
        while build::exists_nofollow(&path)? {
            path = dir.join(format!("{base}-{n}"));
            n += 1;
        }
        let copy = Cmd::tool("install")?
            .args(["-m", "0600", "-o", "root", "-g", "root", "--"])
            .arg(lock_path)
            .arg(&path)
            .elevate(SUDO);
        run_attached(ctx, &copy, "backing up flake.lock")?;
        if !ctx.quiet {
            note(format_args!(
                "saved {} as {}",
                lock_path.display(),
                path.display()
            ));
        }
        Ok(Backup {
            path,
            mode: meta.mode() & 0o7777,
            uid: meta.uid(),
            gid: meta.gid(),
        })
    }

    /// Put the backup back in place with the original owner and mode.
    fn restore(&self, ctx: &Ctx, lock_path: &Path) -> Result<()> {
        let cmd = Cmd::tool("install")?
            .arg("-m")
            .arg(format!("{:o}", self.mode))
            .arg("-o")
            .arg(self.uid.to_string())
            .arg("-g")
            .arg(self.gid.to_string())
            .arg("--")
            .arg(&self.path)
            .arg(lock_path)
            .elevate(SUDO);
        // A restore must still run after Ctrl-C.
        run_attached(&ctx.uncancellable(), &cmd, "restoring flake.lock")
    }

    fn discard(&self, ctx: &Ctx) {
        let path = std::slice::from_ref(&self.path);
        if let Err(e) = build::sudo_remove(ctx, path, "removing the unused backup") {
            warn(format_args!("{e:#}"));
        }
    }
}

fn prune_backups(ctx: &Ctx, dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut others: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("flake.lock."))
        .map(|e| e.path())
        .filter(|p| p != keep)
        .collect();
    others.sort();
    let excess = others.len().saturating_sub(KEEP_BACKUPS - 1);
    if let Err(e) = build::sudo_remove(ctx, &others[..excess], "removing old lockfile backups") {
        warn(format_args!("{e:#}"));
    }
}

/// Undo a lockfile change after a failed or cancelled update/build, and say
/// exactly what happened.
fn restore_if_changed(ctx: &Ctx, lock_path: &Path, before: Option<&[u8]>, backup: Option<&Backup>) {
    let current = fs::read(lock_path).ok();
    if current.as_deref() == before {
        note(format_args!(
            "{} is unchanged; the system is unchanged",
            lock_path.display()
        ));
        return;
    }
    let result = match backup {
        Some(b) => b.restore(ctx, lock_path).map(|()| {
            note(format_args!(
                "restored {} from {}; the system is unchanged",
                lock_path.display(),
                b.path.display()
            ));
        }),
        None => {
            let path = [lock_path.to_path_buf()];
            build::sudo_remove(&ctx.uncancellable(), &path, "removing the new flake.lock").map(
                |()| {
                    note(format_args!(
                        "removed the new {}; the system is unchanged",
                        lock_path.display()
                    ));
                },
            )
        }
    };
    if let Err(e) = result {
        let manual = match backup {
            Some(b) => format!("sudo cp {} {}", b.path.display(), lock_path.display()),
            None => format!("sudo rm {}", lock_path.display()),
        };
        warn(anyhow!(
            "could not restore {}: {e:#}\nrestore it yourself with: {manual}",
            lock_path.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\n\
\n\
All notable changes.\n\
\n\
<!--\n\
## [9.9.9] - template\n\
-->\n\
\n\
## [Unreleased]\n\
\n\
### Added\n\
- Not released yet.\n\
\n\
## [0.3.0] - 2027-01-10\n\
\n\
Apple Silicon laptops sleep\n\
and wake reliably.\n\
\n\
### Fixed\n\
- Suspend on the M1 MacBook Pro.\n\
\n\
## [0.2.0-rc.1] - 2026-12-28\n\
\n\
Release candidate.\n\
\n\
## [0.2.0] - 2027-01-01\n\
\n\
Automatic updates.\n\
\n\
### Added\n\
- `rot update --auto`.\n\
\n\
\n\
- Notifications.\n\
\n\
## [0.1.0] - 2026-12-08\n\
\n\
First release.\n\
\n\
[0.1.0]: https://example.invalid/0.1.0\n";

    #[test]
    fn changelog_sections() {
        let s = parse_changelog(CHANGELOG);
        let versions: Vec<&str> = s.iter().map(|s| s.version.as_str()).collect();
        assert_eq!(versions, ["0.3.0", "0.2.0-rc.1", "0.2.0", "0.1.0"]);
        assert_eq!(
            s[0].headline.as_deref(),
            Some("Apple Silicon laptops sleep and wake reliably.")
        );
        assert_eq!(s[0].date.as_deref(), Some("2027-01-10"));
        assert_eq!(s[0].body, ["### Fixed", "- Suspend on the M1 MacBook Pro."]);
        assert_eq!(
            s[2].body,
            [
                "### Added",
                "- `rot update --auto`.",
                "",
                "- Notifications."
            ]
        );
        assert_eq!(s[3].headline.as_deref(), Some("First release."));
        assert!(s[3].body.is_empty());
    }

    #[test]
    fn changelog_between_versions() {
        let pick = |from, to| -> Vec<String> {
            between(parse_changelog(CHANGELOG), from, to)
                .into_iter()
                .map(|s| s.version)
                .collect()
        };
        assert_eq!(
            pick(Some("0.1.0"), Some("0.3.0")),
            ["0.3.0", "0.2.0-rc.1", "0.2.0"]
        );
        assert_eq!(pick(Some("0.2.0"), Some("0.2.0")), Vec::<String>::new());
        assert_eq!(pick(Some("0.2.0-rc.1"), Some("0.2.0")), ["0.2.0"]);
        assert_eq!(pick(None, Some("0.2.0")), ["0.2.0"]);
        assert_eq!(pick(Some("0.2.0"), None), ["0.3.0"]);
    }

    #[test]
    fn version_order() {
        use Ordering::*;
        assert_eq!(compare_versions("0.10.0", "0.9.9"), Some(Greater));
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0"), Some(Less));
        assert_eq!(compare_versions("1.0.0-rc.2", "1.0.0-rc.10"), Some(Less));
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), Some(Less));
        assert_eq!(compare_versions("1.0", "1.0.0"), None);
        assert_eq!(compare_versions("1.0.0-", "1.0.0"), None);
    }

    #[test]
    fn release_nix_version() {
        let dir = std::env::temp_dir().join(format!("rot-test-version-{}", std::process::id()));
        fs::create_dir_all(dir.join("release")).unwrap();
        fs::write(
            dir.join("release/release.nix"),
            "{\n  # version = \"9.9.9\";\n  version = \"0.2.0\";\n  stateVersion = \"26.11\";\n}\n",
        )
        .unwrap();
        assert_eq!(source_version(&dir).as_deref(), Some("0.2.0"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn closure_diff_summary() {
        let d = ClosureDiff::parse(
            "firefox: 133.0 → 134.0, +1.2 MiB\n\
             rot-wallpaper: ∅ → 1.0, +3.0 MiB\n\
             xterm: 390 → ∅, -1.0 MiB\n\
             bash: +12.0 KiB\n\n",
        );
        assert_eq!((d.updated, d.added, d.removed, d.rebuilt), (1, 1, 1, 1));
        assert_eq!(d.versions.len(), 3);
        assert_eq!(d.sizes, ["bash: +12.0 KiB"]);
    }
}
