//! `rot status`: local state only, immediately. No lock, no Nix
//! evaluation, no network.

use std::path::Path;

use anyhow::Result;

use crate::common::release::ReleaseInfo;

use super::Ctx;
use super::autoupdate;
use super::lockfile;
use super::source;
use super::system::{self, SystemState};
use super::theme;
use super::util::{age, short_rev};

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut out = Vec::new();
    let state = SystemState::read()?;
    release_section(ctx, &mut out);
    host_section(ctx, &state, &mut out);
    system_section(&state, &mut out);
    out.extend(autoupdate::status_lines(&state));
    source_section(ctx, &state, &mut out);
    println!("{}", out.join("\n"));
    Ok(())
}

fn release_section(ctx: &Ctx, out: &mut Vec<String>) {
    let Some(r) = &ctx.release else {
        out.push(format!(
            "Release     unknown: /etc/rot/release.json could not be read ({})",
            ctx.release_problem()
        ));
        return;
    };
    let rev = r.rev.as_deref().map_or("unknown", short_rev);
    out.push(format!("{} {} (rev {rev})", r.name, r.version));
    out.push(format!("  platform  {}", r.platform));
    out.push(format!("  desktop   {}", r.desktop));
    let preference = match theme::read_preference() {
        Ok(Some(m)) if m.as_str() != r.mode => format!(", your preference: {}", m.as_str()),
        Ok(_) => String::new(),
        Err(e) => format!(", your preference could not be read: {e:#}"),
    };
    out.push(format!(
        "  theme     {} ({} by default{preference})",
        r.theme, r.mode
    ));
    out.push(format!("  nixpkgs   {}", input_rev(r)));
}

fn input_rev(r: &ReleaseInfo) -> String {
    r.nixpkgs.rev.as_deref().map_or_else(
        || "unknown revision".to_string(),
        |s| short_rev(s).to_string(),
    )
}

fn host_section(ctx: &Ctx, state: &SystemState, out: &mut Vec<String>) {
    out.push(String::new());
    let dir = ctx.flake_dir_unchecked();
    out.push(format!(
        "Host flake  {}",
        dir.map_or_else(
            || "unknown (pass --flake)".to_string(),
            |d| d.display().to_string()
        )
    ));
    out.push(format!(
        "  attribute nixosConfigurations.\"{}\"",
        ctx.host_unchecked().unwrap_or("?")
    ));
    let Some(dir) = dir else { return };
    let lock_path = dir.join("flake.lock");
    match lockfile::read(&lock_path) {
        Ok(None) => out.push(format!(
            "  lock      {} does not exist yet",
            lock_path.display()
        )),
        Err(e) => out.push(format!("  lock      unreadable: {e:#}")),
        Ok(Some(lock)) => match lockfile::locked_input(&lock, &ctx.input) {
            Err(e) => out.push(format!("  lock      {e:#}")),
            Ok(input) => {
                let when = input
                    .last_modified
                    .map(|t| format!(", {}", age(t)))
                    .unwrap_or_default();
                out.push(format!(
                    "  lock      {} → {} {}{when}",
                    ctx.input,
                    input.source,
                    input.describe()
                ));
                // Compare with the Rot revision of the next-boot system.
                let built = state
                    .target
                    .as_deref()
                    .and_then(|t| ReleaseInfo::load_from(&t.join("rot/release.json")).ok())
                    .or_else(|| ctx.release.clone());
                if let (Some(locked), Some(built_rev)) = (
                    input.rev.as_deref(),
                    built.as_ref().and_then(|b| b.rev.as_deref()),
                ) && locked != built_rev
                {
                    out.push(format!(
                        "  → flake.lock pins {} but the next-boot system was built from {}; \
                             `rot apply` builds it",
                        short_rev(locked),
                        short_rev(built_rev)
                    ));
                }
            }
        },
    }
}

fn describe_system(label: &str, path: Option<&Path>, state: &SystemState) -> String {
    match path {
        None => format!("  {label:<10}unknown"),
        Some(p) => {
            let id = state
                .generation_of(p)
                .map_or_else(|| "gen ?".to_string(), |n| format!("gen {n}"));
            let version = system::nixos_label(p).unwrap_or_else(|| "unknown version".to_string());
            format!("  {label:<10}{id:<8}{version}\n  {:<10}{}", "", p.display())
        }
    }
}

fn system_section(state: &SystemState, out: &mut Vec<String>) {
    out.push(String::new());
    out.push("System".to_string());
    out.push(describe_system("booted", state.booted.as_deref(), state));
    out.push(describe_system("active", state.active.as_deref(), state));
    out.push(describe_system("next boot", state.target.as_deref(), state));

    let booted = state.booted.as_deref();
    let active = state.active.as_deref();
    let target = state.target.as_deref();
    let target_id = state
        .target_id
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    if target.is_some() && target == active && active == booted {
        out.push(format!(
            "  → up to date: generation {target_id} is booted and active"
        ));
        return;
    }
    if target.is_some() && target != booted {
        if target == active {
            out.push(format!(
                "  → generation {target_id} is active; reboot to also use its kernel and \
                 boot-time components"
            ));
        } else {
            out.push(format!("  → reboot to use generation {target_id}"));
        }
    }
    if active.is_some() && active != booted && active != target {
        out.push(
            "  → the active userspace was switched live and is not the next-boot default"
                .to_string(),
        );
    }
    if target.is_some() && target == booted && active != booted {
        out.push(format!(
            "  → the next boot returns to generation {target_id}, the booted system"
        ));
    }
}

fn source_section(ctx: &Ctx, state: &SystemState, out: &mut Vec<String>) {
    let Some(dir) = ctx.flake_dir_unchecked() else {
        return;
    };
    let Some(target) = state.target.as_deref() else {
        return;
    };
    let id = state
        .target_id
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    out.push(String::new());
    let Some(src) = system::host_source(target) else {
        out.push(format!(
            "Source      generation {id} does not record its host source (flake.nix does not \
             pass hostSource)"
        ));
        return;
    };
    match source::diff_trees(&src, dir) {
        Ok(d) if d.is_empty() => out.push(format!(
            "Source      {} matches generation {id}",
            dir.display()
        )),
        Ok(d) => {
            out.push(format!(
                "Source      {} differs from generation {id} in {} file(s):",
                dir.display(),
                d.count()
            ));
            out.extend(d.lines(20));
            out.push("  → `rot apply` builds these changes".to_string());
        }
        Err(e) => out.push(format!("Source      could not compare: {e:#}")),
    }
}

/// `rot` without a command: one status line and the everyday commands.
pub fn overview(ctx: &Ctx) -> Result<()> {
    let mut out = Vec::new();
    let head = ctx.release.as_ref().map_or_else(
        || "Rot (no release metadata)".to_string(),
        |r| format!("{} {} · {}", r.name, r.version, r.desktop),
    );
    let state = SystemState::read().ok();
    let summary = state
        .as_ref()
        .map_or_else(|| "system state unknown".to_string(), brief);
    out.push(format!("{head} · {summary}"));
    if let Some(line) = state.as_ref().and_then(autoupdate::overview_line) {
        out.push(line);
    }
    if let (Some(state), Some(dir)) = (&state, ctx.flake_dir_unchecked())
        && let Some(src) = state.target.as_deref().and_then(system::host_source)
        && let Ok(d) = source::diff_trees(&src, dir)
        && !d.is_empty()
    {
        out.push(format!(
            "{} file(s) in {} changed since the last build; `rot apply` builds them",
            d.count(),
            dir.display()
        ));
    }
    out.push(String::new());
    for (cmd, what) in [
        ("rot search <term>", "find a program"),
        (
            "rot install <name>",
            "install it (rot remove <name> removes it)",
        ),
        (
            "rot update",
            "update the system; the next boot uses it (--now: at once)",
        ),
        ("rot edit", "edit configuration.nix, then `rot apply`"),
        ("rot rollback", "return to the previous generation"),
        ("rot clean", "delete old generations, free disk space"),
        (
            "rot set <setting> <value>",
            "desktop, theme, mode, … (`rot get` lists them)",
        ),
        ("rot group list", "application groups"),
        (
            "rot theme toggle",
            "switch your session between light and dark",
        ),
        ("rot status", "booted, active and next-boot systems"),
        ("rot doctor", "find and explain problems"),
    ] {
        out.push(format!("  {cmd:<28}{what}"));
    }
    out.push(String::new());
    out.push(
        "`rot help <command>` explains a command; --dry-run shows what a change would do."
            .to_string(),
    );
    println!("{}", out.join("\n"));
    Ok(())
}

fn brief(state: &SystemState) -> String {
    let id = state
        .target_id
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    let (booted, active, target) = (
        state.booted.as_deref(),
        state.active.as_deref(),
        state.target.as_deref(),
    );
    match target {
        None => "no system profile".to_string(),
        Some(t) if Some(t) == active && Some(t) == booted => format!("generation {id}, up to date"),
        Some(t) if Some(t) == active => {
            format!("generation {id} active; reboot to use its kernel")
        }
        Some(_) => format!("reboot to use generation {id}"),
    }
}
