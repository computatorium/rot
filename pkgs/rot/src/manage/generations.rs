//! `rot generations` and `rot rollback`.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use crate::common::process::Cmd;

use super::Ctx;
use super::build::{self, Mode, StageArgs, Staging};
use super::source;
use super::system::{self, SystemState};
use super::util::{Cancelled, note, take_lock, usage, warn};

/// One entry of `nixos-rebuild list-generations --json` (nixos-rebuild-ng's
/// `GenerationJson`). `current` marks the profile target.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerationJson {
    generation: u64,
    #[serde(default)]
    date: String,
    #[serde(default)]
    nixos_version: String,
    #[serde(default)]
    kernel_version: String,
    #[serde(default)]
    specialisations: Vec<String>,
    #[serde(default)]
    current: bool,
}

/// `rot generations`: the native listing, formatted compactly and marked
/// with what is booted, active and the next-boot default.
pub fn list(ctx: &Ctx) -> Result<()> {
    let cmd = Cmd::tool("nixos-rebuild")?.args(["list-generations", "--json", "--no-flake"]);
    let out = cmd.capture(&ctx.cancel)?;
    if out.cancelled {
        return Err(Cancelled.into());
    }
    if !out.success() {
        bail!(out.describe_failure("nixos-rebuild list-generations"));
    }
    let mut gens: Vec<GenerationJson> = serde_json::from_slice(&out.stdout)
        .context("parsing the output of nixos-rebuild list-generations --json")?;
    gens.sort_by_key(|g| std::cmp::Reverse(g.generation));
    let state = SystemState::read()?;

    let path_of = |id: u64| state.generation(id).and_then(|g| g.path.as_deref());
    let rows: Vec<[String; 5]> = gens
        .iter()
        .map(|g| {
            let path = path_of(g.generation);
            let mut marks = Vec::new();
            if g.current || state.target_id == Some(g.generation) {
                marks.push("next boot");
            }
            if path.is_some() && path == state.active.as_deref() {
                marks.push("active");
            }
            if path.is_some() && path == state.booted.as_deref() {
                marks.push("booted");
            }
            let mut info = marks.join(", ");
            if !g.specialisations.is_empty() {
                if !info.is_empty() {
                    info.push_str("; ");
                }
                info.push_str("specialisations: ");
                info.push_str(&g.specialisations.join(" "));
            }
            [
                g.generation.to_string(),
                // "YYYY-MM-DD HH:MM:SS" → minutes are enough.
                g.date.get(..16).unwrap_or(&g.date).to_string(),
                g.nixos_version.clone(),
                g.kernel_version.clone(),
                info,
            ]
        })
        .collect();

    let header = ["GEN", "BUILT", "NIXOS VERSION", "KERNEL", ""];
    let mut width = header.map(|h| h.chars().count());
    for row in &rows {
        for (w, cell) in width.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: [&str; 5]| {
        format!(
            "{:>w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            cells[0],
            cells[1],
            cells[2],
            cells[3],
            cells[4],
            w0 = width[0],
            w1 = width[1],
            w2 = width[2],
            w3 = width[3],
        )
        .trim_end()
        .to_string()
    };
    println!("{}", line(header));
    for row in &rows {
        println!("{}", line(row.each_ref().map(String::as_str)));
    }
    if rows.is_empty() {
        note("no system generations found");
    }
    Ok(())
}

/// `rot rollback [GENERATION] [--now]`.
///
/// Approach, after reading nixos-rebuild-ng:
/// * the generation `nix-env --rollback` would pick (the newest one below
///   the profile target, also the default) goes through
///   `nixos-rebuild boot|switch --rollback`, which moves the profile back
///   without creating a generation;
/// * any other retained generation goes through the exact-store-path
///   interface, `nixos-rebuild boot|switch --store-path <its closure>`.
///   nixos-rebuild has no "select generation N" action; `--store-path`
///   records the closure as a new generation (newest number), so no
///   existing generation is renumbered or removed and the one rolled away
///   from stays available as a fallback.
///
/// /etc/nixos is never touched.
pub fn rollback(ctx: &Ctx, generation: Option<u64>, args: StageArgs) -> Result<()> {
    let _lock = (!args.dry_run).then(take_lock).transpose()?;
    let state = SystemState::read()?;
    let target_id = state
        .target_id
        .ok_or_else(|| anyhow!("the system profile {} is missing", system::PROFILE))?;
    let previous = state.previous_of_target().map(|g| g.id);
    let chosen_id = match generation {
        Some(n) => {
            if state.generation(n).is_none() {
                return Err(usage(format!(
                    "generation {n} is not retained; `rot generations` lists the available ones"
                )));
            }
            n
        }
        None => previous.ok_or_else(|| {
            anyhow!("no generation older than {target_id} is retained, so there is nothing to roll back to")
        })?,
    };
    let chosen = state
        .generation(chosen_id)
        .and_then(|g| g.path.clone())
        .ok_or_else(|| anyhow!("the link of generation {chosen_id} is broken"))?;
    if !system::is_system(&chosen) {
        bail!(
            "generation {chosen_id} ({}) is not a usable NixOS system",
            chosen.display()
        );
    }
    let mode = args.mode();
    let label = system::nixos_label(&chosen).unwrap_or_default();
    note(format_args!("selected generation {chosen_id} {label}"));
    if args.dry_run {
        build::show_diff(ctx, &chosen);
        note(mode.would());
        note("dry run: nothing was changed");
        return Ok(());
    }

    if chosen_id == target_id {
        if mode == Mode::Boot || state.active.as_deref() == Some(chosen.as_path()) {
            note(format_args!(
                "generation {chosen_id} is already the next-boot default{}",
                if state.active.as_deref() == Some(chosen.as_path()) {
                    " and active"
                } else {
                    ""
                }
            ));
            explain(ctx, chosen_id, &chosen);
            return Ok(());
        }
        let after = build::stage(ctx, Staging::StorePath(&chosen), mode)?;
        build::report_staged(&after, &chosen, mode);
    } else if Some(chosen_id) == previous {
        let after = build::stage(ctx, Staging::Rollback, mode)?;
        if after.target.as_deref() != Some(chosen.as_path()) {
            warn(format_args!(
                "the next-boot default is now {}, not generation {chosen_id} as expected",
                after
                    .target
                    .as_deref()
                    .map_or_else(|| "unknown".to_string(), |p| p.display().to_string())
            ));
        }
        build::report_staged(&after, &chosen, mode);
    } else {
        let after = build::stage(ctx, Staging::StorePath(&chosen), mode)?;
        if let Some(id) = after.target_id.filter(|&id| id != chosen_id) {
            note(format_args!(
                "nixos-rebuild recorded generation {chosen_id}'s system as generation {id}"
            ));
        }
        build::report_staged(&after, &chosen, mode);
    }
    explain(ctx, chosen_id, &chosen);
    Ok(())
}

/// Explain what a rollback did not change.
fn explain(ctx: &Ctx, id: u64, system_path: &Path) {
    match (system::host_source(system_path), ctx.flake_dir()) {
        (None, _) => note(format_args!(
            "generation {id} does not record its host source, so its configuration cannot be \
             compared with your files; your files were not changed"
        )),
        (Some(_), Err(e)) => warn(format_args!("{e:#}")),
        (Some(src), Ok(dir)) => match source::diff_trees(&src, dir) {
            Ok(d) if d.is_empty() => note(format_args!(
                "{} matches the source generation {id} was built from",
                dir.display()
            )),
            Ok(d) => {
                note(format_args!(
                    "{} differs from the source generation {id} was built from:",
                    dir.display()
                ));
                for line in d.lines(15) {
                    eprintln!("{line}");
                }
                note(format_args!(
                    "your edits in {} are kept; the next `rot apply` will build them again",
                    dir.display()
                ));
                note(format_args!(
                    "to go back to generation {id}'s configuration, copy files from {}",
                    src.display()
                ));
            }
            Err(e) => warn(format_args!("could not compare sources: {e:#}")),
        },
    }
    note(
        "a rollback selects a previous system closure only: it does not restore personal data, \
         firmware, or every boot component (the boot loader itself and firmware stay as they are)",
    );
}
