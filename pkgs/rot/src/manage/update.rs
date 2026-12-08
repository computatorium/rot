//! `rot apply` and `rot update`: build first, then stage the exact closure
//! with the native rebuild tool. Neither touches inputs other than the Rot
//! input nor any of the user's files except `flake.lock` during `update`.
//!
//! Changing the lockfile and writing boot files are separate steps; Rot
//! restores the lockfile when the build fails but never claims the two form
//! one atomic transaction.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use crate::common::process::{Cmd, Elevation};

use super::Ctx;
use super::build::{self, Mode, Proposed, StageArgs, Staging};
use super::lockfile::{self, LockedInput};
use super::nix;
use super::system::SystemState;
use super::util::{
    Cancelled, note, now_unix, run_attached, take_lock, user_temp_dir, utc_stamp, warn,
};

/// Root-owned directory of lockfile backups (last [`KEEP_BACKUPS`] kept).
const LOCK_BACKUPS: &str = "/var/lib/rot/lock-backups";
const KEEP_BACKUPS: usize = 10;

const SUDO: Elevation = Elevation::Sudo { interactive: true };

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

/// `rot update [--now] [--dry-run]`.
pub fn update(ctx: &Ctx, args: StageArgs) -> Result<()> {
    if args.dry_run {
        return update_dry_run(ctx, args.mode());
    }
    let _lock = take_lock()?;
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
    let old = match lockfile::read(&lock_path)? {
        Some(v) => Some(lockfile::locked_input(&v, input).with_context(|| {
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
        "updating input `{input}` of {}",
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
    let new = match lockfile::read(&lock_path)? {
        Some(v) => lockfile::locked_input(&v, input)?,
        None => bail!("{} is missing after the update", lock_path.display()),
    };

    if after_text == before_text {
        let rev = new.describe();
        note(format_args!(
            "`{input}` is already at the newest revision: {rev}"
        ));
        note("nothing to update; run `rot apply` to build local changes");
        if let Some(b) = &backup {
            // An identical copy would only push older useful backups out.
            b.discard(ctx);
        }
        return Ok(());
    }
    report_change(input, old.as_ref(), &new);
    if let Some(b) = &backup {
        prune_backups(ctx, Path::new(LOCK_BACKUPS), &b.path);
    }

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

    stage_built(ctx, &built.path, args.mode()).inspect_err(|_| {
        note(format_args!(
            "{} keeps the updated `{input}` revision; run `rot apply` to try staging again",
            lock_path.display()
        ));
    })
}

/// Lock the newest Rot revision into a private copy of flake.lock and
/// preview the system built with it; /etc/nixos is not touched.
fn update_dry_run(ctx: &Ctx, mode: Mode) -> Result<()> {
    let dir = ctx.flake_dir()?;
    ctx.host()?;
    let input = ctx.input.as_str();
    let tmp = user_temp_dir("update")?;
    let new_lock = tmp.0.join("flake.lock");
    note(format_args!(
        "looking for a newer `{input}` of {}",
        dir.display()
    ));
    let cmd = nix::cmd()?
        .args(["flake", "update"])
        .arg(input)
        .arg("--flake")
        .arg(dir)
        .arg("--output-lock-file")
        .arg(&new_lock);
    run_attached(ctx, &cmd, "checking for updates")?;
    let locked = |path: &Path| -> Result<Option<LockedInput>> {
        lockfile::read(path)?
            .map(|v| lockfile::locked_input(&v, input))
            .transpose()
    };
    let old = locked(&dir.join("flake.lock"))?;
    let new = locked(&new_lock)?
        .ok_or_else(|| anyhow!("nix flake update did not write {}", new_lock.display()))?;
    if old.as_ref() == Some(&new) {
        note(format_args!(
            "`{input}` is already at the newest revision: {}",
            new.describe()
        ));
    } else {
        report_change(input, old.as_ref(), &new);
    }
    build::preview(ctx, Proposed::Lock(&new_lock), mode)
}

fn report_change(input: &str, old: Option<&LockedInput>, new: &LockedInput) {
    match old {
        Some(o) if o.source != new.source => note(format_args!(
            "{input}: {} {} → {} {}",
            o.source,
            o.describe(),
            new.source,
            new.describe()
        )),
        Some(o) => note(format_args!(
            "{input}: {} → {}",
            o.describe(),
            new.describe()
        )),
        None => note(format_args!("{input}: locked at {}", new.describe())),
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
        note(format_args!(
            "saved {} as {}",
            lock_path.display(),
            path.display()
        ));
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
