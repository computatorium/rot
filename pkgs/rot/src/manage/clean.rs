//! `rot clean`: delete old system generations and the user's old build
//! roots, collect garbage, optimise the store and refresh the boot menu.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Args;

use crate::common::fsutil::fs_space;
use crate::common::process::{Cmd, Elevation};
use crate::common::units::human_bytes;
use crate::common::{fsutil, tools};

use super::Ctx;
use super::build;
use super::system::{self, Generation, SystemState};
use super::util::{Cancelled, note, now_unix, run_attached, take_lock, usage, utc_date, warn};

const SUDO: Elevation = Elevation::Sudo { interactive: true };
const DEFAULT_DAYS: u32 = 30;
const STORE: &str = "/nix/store";

#[derive(Clone, Copy, Debug, Args)]
pub struct CleanArgs {
    /// Delete generations older than this, in days, e.g. 30d (the default
    /// unless --keep is given)
    #[arg(long, value_name = "AGE", value_parser = parse_age)]
    pub older_than: Option<u32>,

    /// Always keep the newest N generations
    #[arg(long, value_name = "N")]
    pub keep: Option<usize>,

    /// Show what would be deleted, and delete nothing
    #[arg(long)]
    pub dry_run: bool,
}

fn parse_age(s: &str) -> Result<u32, String> {
    s.strip_suffix('d')
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("`{s}`: give the age in days, e.g. 30d"))
}

/// The generations to delete. Never the next-boot default, the booted or
/// the active one, nor the newest `keep`. With an age, only those older
/// than it, except the one that was the newest at that time (the same rule
/// as `nix-collect-garbage --delete-older-than`). Dangling links always go.
fn select(state: &SystemState, args: CleanArgs, now: i64) -> Vec<&Generation> {
    let days = args.older_than.or(if args.keep.is_none() {
        Some(DEFAULT_DAYS)
    } else {
        None
    });
    let cutoff = days.map(|d| now - i64::from(d) * 86_400);
    let older = |g: &Generation| match (cutoff, g.created) {
        (None, _) => true,
        (Some(c), Some(t)) => t < c,
        (Some(_), None) => false,
    };
    let at_cutoff = cutoff.and_then(|_| state.generations.iter().rev().find(|g| older(g)));
    let newest: BTreeSet<u64> = state
        .generations
        .iter()
        .rev()
        .take(args.keep.unwrap_or(0))
        .map(|g| g.id)
        .collect();
    let in_use = |g: &Generation| {
        Some(g.id) == state.target_id
            || g.path.is_some() && (g.path == state.booted || g.path == state.active)
    };
    state
        .generations
        .iter()
        .filter(|g| !in_use(g))
        .filter(|g| {
            g.path.is_none()
                || (!newest.contains(&g.id) && older(g) && at_cutoff.is_none_or(|k| k.id != g.id))
        })
        .collect()
}

fn describe(g: &Generation) -> String {
    let date = g.created.map_or_else(|| "?".to_string(), utc_date);
    let label = match &g.path {
        Some(p) => system::nixos_label(p).unwrap_or_default(),
        None => "(dangling link)".to_string(),
    };
    format!("  {:>5}  {date}  {label}", g.id)
}

/// `rot clean`.
pub fn run(ctx: &Ctx, args: CleanArgs) -> Result<()> {
    if tools::is_root() && std::env::var_os("SUDO_USER").is_some() {
        return Err(usage(
            "run `rot clean` as your user, without sudo; it asks for your password when it \
             needs root",
        ));
    }
    let _lock = (!args.dry_run).then(take_lock).transpose()?;
    let state = SystemState::read()?;
    let delete = select(&state, args, now_unix());
    let roots_dir = build::gcroots_dir()?;
    let mut roots = build::gcroots(&roots_dir);
    roots.pop();

    let verb = if args.dry_run {
        "would delete"
    } else {
        "deleting"
    };
    if delete.is_empty() {
        note("no system generation is old enough to delete");
    } else {
        note(format_args!(
            "{verb} {} of {} system generation(s):",
            delete.len(),
            state.generations.len()
        ));
        for g in &delete {
            eprintln!("{}", describe(g));
        }
    }
    if !roots.is_empty() {
        note(format_args!(
            "{verb} {} older build result(s) in {}",
            roots.len(),
            roots_dir.display()
        ));
    }

    if args.dry_run {
        let (count, bytes) = unused_paths(ctx)?;
        note(format_args!(
            "{count} unused store path(s) ({}) would be removed",
            human_bytes(bytes)
        ));
        if !delete.is_empty() || !roots.is_empty() {
            note("so would the store paths that only the generations and roots above keep");
        }
        note("dry run: nothing was changed");
        return Ok(());
    }

    let before = fs_space(Path::new(STORE)).ok();
    if !delete.is_empty() {
        let cmd = Cmd::tool("nix-env")?
            .args(["--profile", system::PROFILE, "--delete-generations"])
            .args(delete.iter().map(|g| g.id.to_string()))
            .elevate(SUDO);
        run_attached(ctx, &cmd, "deleting generations")?;
    }
    for root in &roots {
        if let Err(e) = fs::remove_file(root) {
            warn(format_args!("could not remove {}: {e}", root.display()));
        }
    }
    let gc = Cmd::tool("nix-store")?.arg("--gc").elevate(SUDO);
    run_attached(ctx, &gc, "collecting garbage")?;
    if !auto_optimise() {
        let optimise = Cmd::tool("nix-store")?.arg("--optimise").elevate(SUDO);
        run_attached(ctx, &optimise, "optimising the store")?;
    }
    if !delete.is_empty() {
        refresh_boot_menu(ctx)?;
    }
    if let (Some((b, _)), Ok((a, _))) = (before, fs_space(Path::new(STORE))) {
        note(format_args!("freed {}", human_bytes(a.saturating_sub(b))));
    }
    Ok(())
}

/// `nix-store --gc --print-dead`, sized with `nix-store --query --size`.
fn unused_paths(ctx: &Ctx) -> Result<(usize, u64)> {
    let out = Cmd::tool("nix-store")?
        .args(["--gc", "--print-dead"])
        .run_checked(&ctx.cancel, "listing unused store paths")?;
    if ctx.cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let paths: Vec<String> = out
        .stdout_str()
        .lines()
        .filter(|l| l.starts_with(STORE))
        .map(str::to_string)
        .collect();
    let mut bytes = 0;
    for chunk in paths.chunks(500) {
        let sizes = Cmd::tool("nix-store")?
            .args(["--query", "--size"])
            .args(chunk)
            .run_checked(&ctx.cancel, "sizing unused store paths")?;
        bytes += sizes
            .stdout_str()
            .lines()
            .filter_map(|l| l.trim().parse::<u64>().ok())
            .sum::<u64>();
    }
    Ok((paths.len(), bytes))
}

/// Whether Nix already deduplicates new store paths (`auto-optimise-store`).
fn auto_optimise() -> bool {
    fsutil::read_opt(Path::new("/etc/nix/nix.conf"))
        .ok()
        .flatten()
        .is_some_and(|conf| {
            conf.lines().any(|l| {
                l.split_once('=')
                    .is_some_and(|(k, v)| k.trim() == "auto-optimise-store" && v.trim() == "true")
            })
        })
}

/// Rewrite the boot entries from the next-boot generation, so the menu
/// lists only retained generations. Its own `switch-to-configuration boot`
/// does this without touching the profile or the running system.
fn refresh_boot_menu(ctx: &Ctx) -> Result<()> {
    let switch = PathBuf::from(system::PROFILE).join("bin/switch-to-configuration");
    if !switch.exists() {
        bail!(
            "{} does not exist; the boot menu was not refreshed",
            switch.display()
        );
    }
    note("refreshing the boot menu");
    let cmd = Cmd::path(switch).arg("boot").elevate(SUDO);
    run_attached(ctx, &cmd, "refreshing the boot menu")
}
