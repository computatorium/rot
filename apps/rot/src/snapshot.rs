//! `rot snapshot`: snapper front end over `rot_core::snapshot`.
//!
//! Kept in its own module: rolling back belongs to the installation
//! lifecycle, which may add its commands next to these.

use anyhow::Result;
use clap::Subcommand;
use rot_core::snapshot::{self, DEFAULT_CONFIG};

use crate::ui::{self, emit, usage};

#[derive(Subcommand)]
pub enum SnapshotCmd {
    /// List snapshots (default).
    List {
        #[arg(short, long, default_value = DEFAULT_CONFIG)]
        config: String,
    },
    /// Take a snapshot now.
    Create {
        /// What the snapshot is for.
        #[arg(short, long, default_value = "manual snapshot (rot)")]
        description: String,
        #[arg(short, long, default_value = DEFAULT_CONFIG)]
        config: String,
    },
    /// Delete snapshots by number.
    Delete {
        #[arg(required = true)]
        numbers: Vec<u32>,
        #[arg(short, long, default_value = DEFAULT_CONFIG)]
        config: String,
    },
    /// Files changed between two snapshots (0 = the running system).
    Diff {
        from: u32,
        #[arg(default_value_t = 0)]
        to: u32,
        /// Show the line differences of this file.
        #[arg(long)]
        path: Option<String>,
        #[arg(short, long, default_value = DEFAULT_CONFIG)]
        config: String,
    },
}

fn need_snapper() -> Result<()> {
    if rot_sys::tools::find("snapper").is_none() {
        usage!("snapper is not installed: `rot group add snapshots` (needs a btrfs root)");
    }
    Ok(())
}

fn list(config: &str) -> Result<Vec<snapshot::Snapshot>> {
    let out = match ui::query(&snapshot::list_step(config)?) {
        Ok(o) => o,
        Err(e)
            if ["does not exist", "Unknown config"]
                .iter()
                .any(|m| format!("{e:#}").contains(m)) =>
        {
            usage!(
                "snapper has no configuration {config:?}; on a btrfs root create it with \
             `sudo snapper -c {config} create-config /` (the Rot installer does this)"
            )
        }
        Err(e) => return Err(e),
    };
    snapshot::parse_list(&out, config)
}

pub fn run(json: bool, yes: bool, cmd: Option<SnapshotCmd>) -> Result<()> {
    need_snapper()?;
    match cmd.unwrap_or(SnapshotCmd::List {
        config: DEFAULT_CONFIG.into(),
    }) {
        SnapshotCmd::List { config } => {
            let s = list(&config)?;
            emit(json, &s, |s| {
                if s.is_empty() {
                    println!("No snapshots in configuration {config}.");
                    return;
                }
                println!(
                    "{:>5}  {:<6} {:<19}  {:<8} description",
                    "#", "type", "date", "cleanup"
                );
                for x in s {
                    let mark = match (x.active, x.default) {
                        (true, _) => " (running)",
                        (_, true) => " (boots)",
                        _ => "",
                    };
                    let pre = x
                        .pre_number
                        .map(|p| format!(" [pre {p}]"))
                        .unwrap_or_default();
                    println!(
                        "{:>5}  {:<6} {:<19}  {:<8} {}{pre}{mark}",
                        x.number, x.kind, x.date, x.cleanup, x.description
                    );
                }
                println!(
                    "\nRollback is not offered here: to undo changes to single files, \
                     compare with `rot snapshot diff N` and copy them back from \
                     /.snapshots/N/snapshot/."
                );
            })
        }
        SnapshotCmd::Create {
            description,
            config,
        } => {
            let step = snapshot::create_step(&config, &description)
                .map_err(|e| ui::Usage(format!("{e:#}")))?;
            ui::run_steps("Create the snapshot?", &[step], yes, false)?;
            Ok(())
        }
        SnapshotCmd::Delete { numbers, config } => {
            let existing = list(&config)?;
            let step = snapshot::delete_step(&config, &numbers, &existing)
                .map_err(|e| ui::Usage(format!("{e:#}")))?;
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
        SnapshotCmd::Diff {
            from,
            to,
            path,
            config,
        } => {
            if from == to {
                usage!("compare two different snapshots");
            }
            if let Some(p) = path {
                let step = snapshot::diff_step(&config, from, to, &p)
                    .map_err(|e| ui::Usage(format!("{e:#}")))?;
                print!("{}", ui::query(&step)?);
                return Ok(());
            }
            let out = ui::query(&snapshot::status_step(&config, from, to)?)?;
            let changes = snapshot::parse_status(&out);
            emit(json, &changes, |c| {
                if c.is_empty() {
                    println!("No differences.");
                }
                for x in c {
                    println!("{} {}", x.flags, x.path);
                }
            })
        }
    }
}
