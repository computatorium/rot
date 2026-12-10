use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Args;
use rot_core::cli::emit;
use rot_core::fmt;
use rot_desktop::trash;
use rot_vault::{MergeReport, conflicts};
use serde::Serialize;

use super::Ctx;

#[derive(Args)]
pub struct Merge {
    other: PathBuf,
}

#[derive(Args)]
pub struct Conflicts {
    #[arg(long)]
    merge: bool,
    #[arg(long, requires = "merge")]
    keep: bool,
}

#[derive(Serialize)]
struct Counts {
    path: String,
    added: usize,
    updated: usize,
    moved: usize,
    deleted: usize,
    meta: bool,
}

impl Counts {
    fn of(path: &Path, r: MergeReport) -> Counts {
        Counts {
            path: path.display().to_string(),
            added: r.added,
            updated: r.updated,
            moved: r.moved,
            deleted: r.deleted,
            meta: r.meta,
        }
    }
}

fn describe(c: &Counts) -> String {
    format!(
        "{}: {} added, {} updated, {} moved, {} deleted{}",
        c.path,
        c.added,
        c.updated,
        c.moved,
        c.deleted,
        if c.meta { ", settings merged" } else { "" }
    )
}

pub fn run(ctx: &Ctx, a: &Merge) -> Result<()> {
    let mut session = ctx.session()?;
    let report = session.merge_file(&a.other, None)?;
    super::save(&mut session)?;
    let out = Counts::of(&a.other, report);
    emit(ctx.json(), &out, |c| println!("{}", describe(c)))
}

fn discard(path: &Path) -> Result<()> {
    let home = trash::home_trash(&rot_sys::fsutil::xdg_data_home()?);
    let now = fmt::iso_local(fmt::now());
    trash::trash_path(path, &home, rot_sys::user::uid(), &now)
        .with_context(|| format!("cannot move {} to the Trash", path.display()))?;
    Ok(())
}

pub fn list(ctx: &Ctx, a: &Conflicts) -> Result<()> {
    let found = conflicts(&ctx.vault_path()?);
    if !a.merge {
        let names: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
        return emit(ctx.json(), &names, |names| {
            if names.is_empty() {
                eprintln!("No conflict copies");
            }
            for name in names {
                println!("{name}");
            }
        });
    }
    if found.is_empty() {
        eprintln!("No conflict copies");
        return Ok(());
    }
    let mut session = ctx.session()?;
    let mut merged = Vec::new();
    for path in &found {
        let report = session.merge_file(path, None)?;
        merged.push(Counts::of(path, report));
    }
    super::save(&mut session)?;
    if !a.keep {
        for path in &found {
            discard(path)?;
        }
    }
    emit(ctx.json(), &merged, |rows| {
        for row in rows {
            println!("{}", describe(row));
        }
    })
}
