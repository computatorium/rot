//! `rot snapshot`: list and roll back through `rot_storage::snapshot` (it
//! reads the snapshot directory and knows Rot's btrfs layout, also from the
//! live medium with `--device`); create, delete and compare through snapper
//! (`rot_core::snapshot`).

use anyhow::Result;
use clap::Subcommand;
use rot_core::snapshot::{self as snapper, DEFAULT_CONFIG};
use rot_storage::snapshot::{self, Facts};
use rot_storage::textlog::TextLog;
use rot_storage::{Executor, SystemRunner, run_steps};
use rot_sys::cancel::CancelToken;

use rot_core::cli::emit;
use rot_core::fmt;
use rot_core::usage;

use crate::ui;

/// JSON-lines log of every rollback.
pub const LOG: &str = "/var/log/rot-rollback.log";

#[derive(Subcommand)]
pub enum SnapshotCmd {
    /// List snapshots (default). snap-pac makes a pre/post pair per pacman transaction.
    List {
        /// A btrfs device with Rot's layout instead of the running system
        /// (from the live medium; open an encrypted root with
        /// `cryptsetup open` first).
        #[arg(long)]
        device: Option<String>,
    },
    /// Take a snapshot now.
    Create {
        /// What the snapshot is for.
        #[arg(short, long, default_value = "manual snapshot (rot)")]
        description: String,
    },
    /// Delete snapshots by number.
    Delete {
        #[arg(required = true)]
        numbers: Vec<u32>,
    },
    /// Files changed between two snapshots (0 = the running system).
    Diff {
        from: u32,
        #[arg(default_value_t = 0)]
        to: u32,
        /// Show the line differences of this file.
        #[arg(long)]
        path: Option<String>,
    },
    /// Make snapshot NUMBER the root file system (the current one is kept).
    Rollback {
        number: u32,
        #[arg(long)]
        device: Option<String>,
        /// Show the steps; change nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

fn need_snapper() -> Result<()> {
    if rot_sys::tools::find("snapper").is_none() {
        usage!("snapper is not installed: `rot group add snapshots` (needs a btrfs root)");
    }
    Ok(())
}

/// What the snapshot directory and layout say, of the running system or of
/// `device`.
fn facts(device: Option<&str>) -> Result<Facts> {
    if !rot_sys::tools::is_root() {
        usage!("reading the snapshots needs root (sudo rot snapshot ...)");
    }
    match device {
        Some(d) => snapshot::read_device(d, &CancelToken::new()),
        None => Facts::running().map_err(|e| rot_core::cli::Usage(format!("{e:#}")).into()),
    }
}

/// UTC `YYYYMMDDTHHMMSS`.
fn stamp() -> Result<String> {
    let out = rot_sys::process::Cmd::tool("date")?
        .args(["-u", "+%Y%m%dT%H%M%S"])
        .run_checked(&CancelToken::new(), "reading the clock")?;
    Ok(out.stdout_str().trim().to_string())
}

pub fn run(json: bool, yes: bool, cmd: Option<SnapshotCmd>) -> Result<()> {
    match cmd.unwrap_or(SnapshotCmd::List { device: None }) {
        SnapshotCmd::List { device } => {
            let s = facts(device.as_deref())?.snapshots;
            emit(json, &s, |s| {
                if s.is_empty() {
                    println!("No snapshots.");
                    return;
                }
                let mut t =
                    fmt::Table::new(&["#", "Type", "Date", "Cleanup", "Description"]).numeric(0);
                for x in s {
                    let pre = x
                        .pre_number
                        .map(|p| format!(" [pre {p}]"))
                        .unwrap_or_default();
                    t.row([
                        x.number.to_string(),
                        x.kind.to_string(),
                        x.date.to_string(),
                        x.cleanup.to_string(),
                        format!("{}{pre}", x.description),
                    ]);
                }
                ui::print_table(&t);
            })
        }
        SnapshotCmd::Create { description } => {
            need_snapper()?;
            let step = snapper::create_step(DEFAULT_CONFIG, &description)
                .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
            ui::run_steps("Create the snapshot?", &[step], yes, false)?;
            Ok(())
        }
        SnapshotCmd::Delete { numbers } => {
            need_snapper()?;
            let existing = facts(None)?.snapshots;
            let step = snapper::delete_step(
                DEFAULT_CONFIG,
                &numbers,
                &existing.iter().map(|s| s.number).collect::<Vec<_>>(),
            )
            .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
            for n in &numbers {
                if let Some(s) = existing.iter().find(|s| s.number == *n) {
                    eprintln!("  #{n} {} {} {}", s.kind, s.date, s.description);
                }
            }
            ui::run_steps(
                "Delete these snapshots? This cannot be undone.",
                &[step],
                yes,
                false,
            )?;
            Ok(())
        }
        SnapshotCmd::Diff { from, to, path } => {
            need_snapper()?;
            if from == to {
                usage!("compare two different snapshots");
            }
            if let Some(p) = path {
                let step = snapper::diff_step(DEFAULT_CONFIG, from, to, &p)
                    .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
                print!("{}", ui::query(&step)?);
                return Ok(());
            }
            let out = ui::query(&snapper::status_step(DEFAULT_CONFIG, from, to)?)?;
            let changes = snapper::parse_status(&out);
            emit(json, &changes, |c| {
                if c.is_empty() {
                    println!("No differences.");
                }
                for x in c {
                    println!("{} {}", x.flags, x.path);
                }
            })
        }
        SnapshotCmd::Rollback {
            number,
            device,
            dry_run,
        } => rollback(json, yes, number, device.as_deref(), dry_run),
    }
}

fn rollback(json: bool, yes: bool, number: u32, device: Option<&str>, dry_run: bool) -> Result<()> {
    let f = facts(device)?;
    let r = snapshot::plan_rollback(&f, number, &stamp()?)
        .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
    if json && dry_run {
        return emit(json, &r, |_| {});
    }
    for l in r.describe() {
        eprintln!("{l}");
    }
    let rows: Vec<(&str, String)> = r
        .steps
        .iter()
        .map(|s| (s.label.as_str(), s.display()))
        .collect();
    rot_core::cli::preview(&rows);
    if dry_run {
        rot_core::cli::dry_run_done();
        return Ok(());
    }
    if !rot_core::cli::confirm(&format!("Roll back to snapshot {number}?"), yes)? {
        rot_core::cli::declined();
        return Ok(());
    }
    let mut log = TextLog::open(Some(std::path::Path::new(LOG)))?;
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let mut ex = Executor::new(&SystemRunner, &mut log);
    ex.cancel = cancel;
    run_steps("rollback", &r.steps, &ex)?;
    eprintln!(
        "Rolled back to snapshot {number}. {}The previous root is kept as {}; once the system works, delete it from the btrfs top level (mount -o subvolid=5 {} /mnt && btrfs subvolume delete /mnt/{}).",
        if r.running { "Reboot now. " } else { "" },
        r.before,
        r.device,
        r.before
    );
    Ok(())
}
