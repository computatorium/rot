//! Building the host system and staging it with the native rebuild tool.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use serde::Deserialize;

use crate::common::process::{Cmd, Elevation};
use crate::install::config::nix_str;

use super::Ctx;
use super::nix;
use super::source;
use super::system::{self, SystemState};
use super::util::{Cancelled, note, now_unix, run_attached, state_dir, utc_stamp, warn};

/// Build results kept as GC roots under `$XDG_STATE_HOME/rot/gcroots`.
const KEEP_GCROOTS: usize = 3;

const SUDO: Elevation = Elevation::Sudo { interactive: true };

pub struct Built {
    /// The system closure.
    pub path: PathBuf,
}

/// `nix build` of `nixosConfigurations."<host>".config.system.build.toplevel`
/// from the locked host flake, GC-rooted, without touching the lockfile or
/// activating anything.
pub fn build(ctx: &Ctx, diff: bool) -> Result<Built> {
    let dir = ctx.flake_dir()?;
    let host = ctx.host()?;
    require_lock(dir)?;
    let installable = format!(
        "{}#nixosConfigurations.\"{host}\".config.system.build.toplevel",
        flake_ref(dir)?
    );

    let roots = gcroots_dir()?;
    fs::create_dir_all(&roots).with_context(|| format!("creating {}", roots.display()))?;
    let link = unique_link(&roots, &format!("system-{}", utc_stamp(now_unix())));

    note(format_args!("building {host} from {}", dir.display()));
    // Progress comes from Lix itself on the terminal (`bar-with-logs`
    // degrades to plain log lines when stderr is not a terminal). The out
    // link both GC-roots the result and tells us its path, so stdout is not
    // needed (`--print-out-paths` would only print it twice).
    let cmd = nix::cmd()?
        .arg("build")
        .arg(&installable)
        .args([
            "--no-update-lock-file",
            "--log-format",
            "bar-with-logs",
            "--out-link",
        ])
        .arg(&link);
    run_attached(ctx, &cmd, "building the system").map_err(|e| {
        if e.downcast_ref::<Cancelled>().is_some() {
            e
        } else {
            anyhow!(
                "{e:#}\nhint: nothing was changed; fix the problem shown above in {} and run \
                 the command again",
                dir.display()
            )
        }
    })?;

    let path = fs::canonicalize(&link)
        .with_context(|| format!("resolving the build result {}", link.display()))?;
    if !system::is_system(&path) {
        bail!(
            "{} is not a NixOS system closure; check nixosConfigurations.\"{host}\" in {}/flake.nix",
            path.display(),
            dir.display()
        );
    }
    note(format_args!("built {}", path.display()));
    prune_gcroots(&roots, &link);

    if diff {
        show_diff(ctx, &path);
    }
    Ok(Built { path })
}

fn require_lock(dir: &Path) -> Result<()> {
    if !dir.join("flake.lock").is_file() {
        bail!(
            "{}/flake.lock does not exist, and builds never write the lockfile\n\
             hint: run `rot update` to lock the inputs",
            dir.display()
        );
    }
    Ok(())
}

/// The host flake directory as a flake reference. A plain absolute path is
/// what `nixos-rebuild` itself passes; `#` and `?` would change its meaning.
pub(super) fn flake_ref(dir: &Path) -> Result<&str> {
    let s = dir
        .to_str()
        .with_context(|| format!("{} is not valid UTF-8", dir.display()))?;
    if s.contains(['#', '?']) {
        bail!("the host flake path {s} must not contain `#` or `?`");
    }
    Ok(s)
}

fn unique_link(dir: &Path, base: &str) -> PathBuf {
    let mut link = dir.join(base);
    let mut n = 2;
    while fs::symlink_metadata(&link).is_ok() {
        link = dir.join(format!("{base}-{n}"));
        n += 1;
    }
    link
}

/// `$XDG_STATE_HOME/rot/gcroots`, where builds keep their results alive.
pub fn gcroots_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("gcroots"))
}

/// The Rot build roots in `dir`, oldest first (their names sort by time).
pub fn gcroots(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut roots: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("system-"))
        .map(|e| e.path())
        .collect();
    roots.sort();
    roots
}

/// Keep the newest Rot build roots, always including the one just created.
fn prune_gcroots(dir: &Path, keep: &Path) {
    let others: Vec<PathBuf> = gcroots(dir).into_iter().filter(|p| p != keep).collect();
    let excess = others.len().saturating_sub(KEEP_GCROOTS - 1);
    for old in &others[..excess] {
        if let Err(e) = fs::remove_file(old) {
            warn(format_args!(
                "could not remove old build root {}: {e}",
                old.display()
            ));
        }
    }
}

/// Optional closure difference against the active system
/// (`nix store diff-closures`, available in Lix). Failure only warns.
pub fn show_diff(ctx: &Ctx, new: &Path) {
    let current = Path::new(system::ACTIVE);
    if !current.exists() {
        warn("no active system to compare with");
        return;
    }
    let result = nix::cmd().and_then(|cmd| {
        let cmd = cmd.args(["store", "diff-closures"]).arg(current).arg(new);
        run_attached(ctx, &cmd, "comparing closures")
    });
    if let Err(e) = result
        && e.downcast_ref::<Cancelled>().is_none()
    {
        warn(format_args!("{e:#}"));
    }
}

/// Whether the host flake passes its own source to `rot.lib.mkSystem`.
/// A textual check on non-comment lines of flake.nix: evaluating the flake
/// would be the only exact answer and costs a second evaluation.
fn flake_passes_host_source(dir: &Path) -> bool {
    fs::read_to_string(dir.join("flake.nix"))
        .map(|text| {
            text.lines()
                .map(|l| l.split('#').next().unwrap_or(""))
                .any(|l| l.contains("hostSource"))
        })
        .unwrap_or(false)
}

/// Check that a built system records the source it was built from, and
/// report files of the host flake directory that did not take part.
pub fn verify_host_source(ctx: &Ctx, built: &Path) -> Result<()> {
    let dir = ctx.flake_dir()?;
    match system::host_source(built) {
        None if flake_passes_host_source(dir) => bail!(
            "{} has no rot/host-source although {}/flake.nix passes hostSource; \
             refusing to stage a generation without its source\n\
             hint: pass `hostSource = self;` to rot.lib.mkSystem and keep the Rot input current",
            built.display(),
            dir.display()
        ),
        None => {
            warn(format_args!(
                "{}/flake.nix does not pass `hostSource = self;` to rot.lib.mkSystem, so this \
                 generation does not record its source; rot status and rot rollback cannot \
                 compare it with your files",
                dir.display()
            ));
        }
        Some(src) => match source::diff_trees(&src, dir) {
            Ok(d) if d.is_empty() => {}
            Ok(d) => {
                note(format_args!(
                    "{} file(s) in {} differ from the source that was built \
                     (edited during the build, or not tracked by Git):",
                    d.count(),
                    dir.display()
                ));
                for line in d.lines(10) {
                    eprintln!("{line}");
                }
            }
            Err(e) => warn(format_args!("could not compare the built source: {e:#}")),
        },
    }
    Ok(())
}

/// How a change reaches the system: `--now` and `--dry-run`, the same for
/// every command that builds or stages a system.
#[derive(Clone, Copy, Debug, Default, Args)]
pub struct StageArgs {
    /// Activate the result now as well, not only at the next boot
    #[arg(long)]
    pub now: bool,

    /// Show what would change, and change nothing
    #[arg(long)]
    pub dry_run: bool,
}

impl StageArgs {
    pub fn mode(self) -> Mode {
        if self.now { Mode::Switch } else { Mode::Boot }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Make it the default for the next boot; the running system is unchanged.
    Boot,
    /// Activate it now and make it the boot default.
    Switch,
}

impl Mode {
    /// What staging would do, for dry runs.
    pub fn would(self) -> &'static str {
        match self {
            Mode::Boot => "it would become the default for the next boot",
            Mode::Switch => "it would be activated now and become the default for the next boot",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Mode::Boot => "boot",
            Mode::Switch => "switch",
        }
    }
}

/// What a dry run evaluates instead of the host flake as it is.
#[derive(Clone, Copy, Debug)]
pub enum Proposed<'a> {
    /// The host flake as it is.
    Current,
    /// The host flake with this text as its rot.json.
    Settings(&'a str),
    /// The host flake with this lockfile.
    Lock(&'a Path),
}

#[derive(Deserialize)]
struct Toplevel {
    drv: String,
    out: PathBuf,
}

/// Dry run of a build and its staging: evaluate the proposed system, then
/// show what building it would download and build, or how it differs from
/// the active system when it is already built. Changes nothing.
pub fn preview(ctx: &Ctx, proposed: Proposed<'_>, mode: Mode) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let host = ctx.host()?;
    if !matches!(proposed, Proposed::Lock(_)) {
        require_lock(dir)?;
    }
    let installable = format!("{}#nixosConfigurations.\"{host}\"", flake_ref(dir)?);
    let system = match proposed {
        Proposed::Settings(text) => format!(
            "(c.extendModules {{ modules = [ {{ rot.settingsFile = c.lib.mkForce (builtins.toFile \"rot.json\" {}); }} ]; }})",
            nix_str(text)
        ),
        _ => "c".to_string(),
    };
    let apply = format!(
        "c: let t = {system}.config.system.build.toplevel; in {{ drv = t.drvPath; out = t.outPath; }}"
    );
    let extra: Vec<&OsStr> = match proposed {
        Proposed::Lock(path) => vec![OsStr::new("--reference-lock-file"), path.as_os_str()],
        _ => Vec::new(),
    };
    note(format_args!("evaluating {host} from {}", dir.display()));
    let t: Toplevel = nix::eval_json(ctx, &installable, &apply, &extra, "evaluating the system")
        .map_err(|e| {
            anyhow!(
                "{e:#}\nhint: nothing was changed; fix the problem in {}",
                dir.display()
            )
        })?;

    let state = SystemState::read()?;
    let id = |p: &Path| {
        state
            .generation_of(p)
            .map_or_else(|| "?".to_string(), |n| n.to_string())
    };
    if state.target.as_deref() == Some(t.out.as_path())
        && (mode == Mode::Boot || state.active.as_deref() == Some(t.out.as_path()))
    {
        note(format_args!(
            "no change: the result is generation {}, already the next-boot default",
            id(&t.out)
        ));
        note("dry run: nothing was changed");
        return Ok(());
    }
    if t.out.exists() {
        note(format_args!("already built: {}", t.out.display()));
        show_diff(ctx, &t.out);
    } else {
        let cmd = nix::cmd()?
            .args(["build", "--dry-run", "--no-link"])
            .arg(format!("{}^*", t.drv));
        let out = nix::offline_first(ctx, &cmd)?;
        if !out.success() {
            bail!(out.describe_failure("checking what the build needs"));
        }
        for line in summarize_missing(&nix::strip_ansi(&out.stderr_str())) {
            eprintln!("{line}");
        }
    }
    note(mode.would());
    note("dry run: nothing was changed");
    Ok(())
}

fn summarize_missing(text: &str) -> Vec<String> {
    const SHOWN: usize = 12;
    let mut out = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<String>, names: &mut Vec<String>| {
        if names.is_empty() {
            return;
        }
        let more = names.len().saturating_sub(SHOWN);
        names.truncate(SHOWN);
        out.push(format!("  {}", names.join(", ")));
        if more > 0 {
            out.push(format!("  … and {more} more"));
        }
        names.clear();
    };
    for line in text.lines() {
        let item = line.trim();
        if item.starts_with("/nix/store/") && line.starts_with(char::is_whitespace) {
            let name = item
                .rsplit('/')
                .next()
                .and_then(|base| base.split_once('-'))
                .map_or(item, |(_, n)| n);
            names.push(name.trim_end_matches(".drv").to_string());
        } else if item.starts_with("these ") || item.starts_with("this ") {
            flush(&mut out, &mut names);
            out.push(item.to_string());
        }
    }
    flush(&mut out, &mut names);
    if out.is_empty() {
        out.push("nothing needs to be built or downloaded".to_string());
    }
    out
}

/// What to hand to the rebuild tool.
pub enum Staging<'a> {
    /// An exact, already built system closure (`--store-path`).
    StorePath(&'a Path),
    /// The generation before the profile target (`--rollback`).
    Rollback,
}

/// Stage a system with `sudo nixos-rebuild boot|switch` and report exactly
/// what changed. Returns the state afterwards.
pub fn stage(ctx: &Ctx, what: Staging<'_>, mode: Mode) -> Result<SystemState> {
    let before = SystemState::read()?;
    // --no-reexec: never build a newer nixos-rebuild from the host flake
    // (that would evaluate and possibly download) before staging.
    let mut cmd = Cmd::tool("nixos-rebuild")?
        .arg(mode.action())
        .arg("--no-reexec");
    cmd = match what {
        // An exact closure: no flake auto-detection, nothing is evaluated.
        Staging::StorePath(path) => cmd.arg("--store-path").arg(path).arg("--no-flake"),
        // `--rollback` runs `nix-env --rollback` on the profile, then the
        // previous generation's switch-to-configuration. Naming the host
        // flake (only parsed, never evaluated here) keeps nixos-rebuild from
        // probing a channel-based <nixpkgs> for its version suffix.
        Staging::Rollback => {
            let cmd = cmd.arg("--rollback");
            match ctx.flake_dir() {
                Ok(dir) => cmd.arg("--flake").arg(dir),
                Err(_) => cmd,
            }
        }
    };
    let cmd = cmd.elevate(SUDO);

    let result = run_attached(ctx, &cmd, &format!("nixos-rebuild {}", mode.action()));
    let after = SystemState::read();
    if let Err(e) = result {
        if let Ok(after) = &after {
            explain_failed_stage(&before, after, mode);
        }
        return Err(e);
    }
    after
}

fn explain_failed_stage(before: &SystemState, after: &SystemState, mode: Mode) {
    let number = |id: Option<u64>| id.map_or_else(|| "none".to_string(), |n| n.to_string());
    if after.target_id == before.target_id && after.target == before.target {
        note(format_args!(
            "the system profile is unchanged (generation {}); nothing was staged",
            number(after.target_id)
        ));
        return;
    }
    note(format_args!(
        "the system profile now points to generation {} (was {}), but the rebuild tool \
         reported a failure afterwards",
        number(after.target_id),
        number(before.target_id)
    ));
    match mode {
        Mode::Boot => note(
            "the boot loader may not list the new generation yet; the previous boot entries \
             are still there. Fix the problem shown above and run the command again, or run \
             `rot rollback` to make the previous generation the default again",
        ),
        Mode::Switch => note(
            "activation did not complete cleanly; the running system may be partly switched. \
             Check `systemctl --failed`, then run the command again or `rot rollback --now`",
        ),
    }
}

/// Short line describing a staged result.
pub fn report_staged(state: &SystemState, path: &Path, mode: Mode) {
    let id = state
        .generation_of(path)
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    match mode {
        Mode::Boot => {
            note(format_args!(
                "generation {id} is the default for the next boot; the running system is unchanged"
            ));
            note("reboot to use it");
        }
        Mode::Switch => {
            note(format_args!(
                "generation {id} is active now and the default for the next boot"
            ));
            if state.booted.as_deref() != Some(path) {
                note(
                    "its kernel, initrd and other boot-time components take effect after the next reboot",
                );
            }
        }
    }
}

/// Remove a file as root, ignoring a missing one.
pub fn sudo_remove(ctx: &Ctx, paths: &[PathBuf], what: &str) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let cmd = Cmd::tool("rm")?
        .args(["-f", "--"])
        .args(paths)
        .elevate(SUDO);
    run_attached(ctx, &cmd, what)
}

/// Whether a path exists without following a final symlink.
pub fn exists_nofollow(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("checking {}", p.display())),
    }
}
