//! `rot snapshot list|rollback`: snapper snapshots of the btrfs root and
//! rollback to one of them (`rot_storage::snapshot`). On the installed
//! system, or from the live medium with `--device <btrfs device>` (open an
//! encrypted root with `cryptsetup open` first).

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use anyhow::{Result, bail};
use clap::Subcommand;
use rot_storage::snapshot::{self, Facts};
use rot_storage::{Executor, SystemRunner, run_steps};
use rot_sys::cancel::CancelToken;

/// JSON-lines log of every rollback.
pub const LOG: &str = "/var/log/rot-rollback.log";

#[derive(Subcommand)]
pub enum SnapshotCmd {
    /// List the snapshots (snap-pac makes a pre/post pair per pacman transaction).
    List {
        /// A btrfs device with Rot's layout instead of the running system.
        #[arg(long)]
        device: Option<String>,
    },
    /// Make snapshot NUMBER the root file system (the current one is kept).
    Rollback {
        number: u32,
        #[arg(long)]
        device: Option<String>,
        /// Show the steps; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Do not ask for confirmation.
        #[arg(long)]
        yes: bool,
    },
}

fn facts(device: Option<&str>) -> Result<Facts> {
    if !rot_sys::tools::is_root() {
        bail!("reading the snapshots needs root (sudo rot snapshot …)");
    }
    match device {
        Some(d) => snapshot::read_device(d, &CancelToken::new()),
        None => Facts::running(),
    }
}

/// UTC `YYYYMMDDTHHMMSS`.
fn stamp() -> Result<String> {
    let out = rot_sys::process::Cmd::tool("date")?
        .args(["-u", "+%Y%m%dT%H%M%S"])
        .run_checked(&CancelToken::new(), "reading the clock")?;
    Ok(out.stdout_str().trim().to_string())
}

/// Prints step progress and appends every event to [`LOG`].
struct Progress(Option<std::fs::File>);

impl Write for Progress {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Some(f) = &mut self.0 {
            f.write_all(b)?;
        }
        for line in b.split(|c| *c == b'\n') {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else {
                continue;
            };
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            match v["event"].as_str() {
                Some("step-start") => eprintln!("[{}] {}", v["index"], s("label")),
                Some("output") => eprintln!("    {}", s("line")),
                Some("step-failed") => eprintln!(
                    "FAILED: {}\n  {}\n  Recovery: {}",
                    s("label"),
                    s("detail"),
                    s("recovery")
                ),
                _ => {}
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.as_mut().map_or(Ok(()), std::fs::File::flush)
    }
}

pub fn run(json: bool, cmd: SnapshotCmd) -> Result<()> {
    match cmd {
        SnapshotCmd::List { device } => {
            let f = facts(device.as_deref())?;
            crate::emit(json, &f.snapshots, |list| {
                if list.is_empty() {
                    println!("No snapshots.");
                }
                for s in list {
                    println!(
                        "{:>5}  {:<6} {}  {}{}",
                        s.number,
                        s.kind,
                        s.date,
                        s.description,
                        s.pre_number
                            .map(|p| format!("  (after {p})"))
                            .unwrap_or_default()
                    );
                }
            })
        }
        SnapshotCmd::Rollback {
            number,
            device,
            dry_run,
            yes,
        } => {
            let f = facts(device.as_deref())?;
            let r = snapshot::plan_rollback(&f, number, &stamp()?)?;
            for l in r.describe() {
                println!("{l}");
            }
            if dry_run {
                for (i, s) in r.steps.iter().enumerate() {
                    println!("{:3}. {}\n     {}", i + 1, s.label, s.display());
                }
                println!("Dry run: nothing was changed.");
                return Ok(());
            }
            if !yes && !crate::confirm(&format!("Roll back to snapshot {number}?"))? {
                bail!("not confirmed; nothing was changed");
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(LOG)
                .ok();
            let mut log = Progress(file);
            let cancel = CancelToken::new();
            cancel.install_signal_handler()?;
            let mut ex = Executor::new(&SystemRunner, &mut log);
            ex.cancel = cancel;
            run_steps("rollback", &r.steps, &ex)?;
            println!(
                "Rolled back to snapshot {number}. {}The previous root is kept as {}; once the system works, delete it from the btrfs top level (mount -o subvolid=5 {} /mnt && btrfs subvolume delete /mnt/{}).",
                if r.running { "Reboot now. " } else { "" },
                r.before,
                r.device,
                r.before
            );
            Ok(())
        }
    }
}
