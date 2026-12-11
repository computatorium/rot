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
use rot_install::recovery::{self, Machine};

use crate::ui;

pub const LOG: &str = "/var/log/rot-rollback.log";

#[derive(Subcommand)]
pub enum SnapshotCmd {
    #[command(
        about = "List snapshots",
        long_about = "List the snapshots of the root file system with their number, type, date and description. Needs root."
    )]
    List {
        #[arg(
            long,
            help = "Read the snapshots of this unmounted btrfs device instead of the running system"
        )]
        device: Option<String>,
    },

    #[command(
        about = "Take a snapshot now",
        long_about = "Take a snapshot of the root file system now. Snapshots are also taken automatically around package changes.",
        after_help = "Example:\n  sudo rot snapshot add -d 'before changing the kernel'"
    )]
    Add {
        #[arg(
            short,
            long,
            default_value = "manual snapshot (rot)",
            help = "Description to store with the snapshot"
        )]
        description: String,
    },

    #[command(
        about = "Delete snapshots",
        long_about = "Delete snapshots by number. This cannot be undone; the snapshots are listed first and you are asked to confirm."
    )]
    Remove {
        #[arg(
            required = true,
            value_name = "NUMBER",
            help = "Snapshot numbers from `rot snapshot list`"
        )]
        numbers: Vec<u32>,
    },

    #[command(
        about = "Show what changed between two snapshots",
        long_about = "List the files that differ between two snapshots; 0 is the running system. With --path show the line-by-line difference of one file.",
        after_help = "Examples:\n  sudo rot snapshot diff 12\n  sudo rot snapshot diff 12 15 --path /etc/fstab"
    )]
    Diff {
        #[arg(help = "Older snapshot number")]
        from: u32,
        #[arg(
            default_value_t = 0,
            help = "Newer snapshot number, 0 for the running system"
        )]
        to: u32,

        #[arg(long, help = "Show the difference of this one file")]
        path: Option<String>,
    },

    #[command(
        about = "Record this boot as the last known-good state",
        long_about = "Take a snapshot of this boot, copy the running kernel and initramfs next to it on /boot and point the boot menu entry \"Rot, last known-good state\" at it; the previous known-good snapshot is deleted. Booting that entry starts the snapshot with a temporary writable layer; `sudo rot snapshot rollback N` from there keeps it. rot-known-good.timer runs this a few minutes after every boot. Needs root, snapper and systemd-boot with separate kernel images."
    )]
    KnownGood,

    #[command(
        about = "Return the system to a snapshot",
        long_about = "Make a snapshot the new root file system. The current root is kept beside it under a new name, so a rollback can itself be undone. Reboot afterwards. Review the plan first with --dry-run.",
        after_help = "Examples:\n  sudo rot snapshot rollback 12 --dry-run\n  sudo rot snapshot rollback 12"
    )]
    Rollback {
        #[arg(help = "Snapshot number to return to")]
        number: u32,
        #[arg(
            long,
            help = "Operate on this unmounted btrfs device, for example from a rescue system"
        )]
        device: Option<String>,

        #[arg(long, help = "Print the plan and change nothing")]
        dry_run: bool,
    },
}

impl SnapshotCmd {
    pub fn reports(&self) -> bool {
        match self {
            SnapshotCmd::List { .. } => true,
            SnapshotCmd::Diff { path, .. } => path.is_none(),
            SnapshotCmd::Rollback { dry_run, .. } => *dry_run,
            SnapshotCmd::Add { .. } | SnapshotCmd::Remove { .. } | SnapshotCmd::KnownGood => false,
        }
    }
}

fn need_snapper() -> Result<()> {
    if rot_sys::tools::find("snapper").is_none() {
        usage!("snapper is not installed: `rot group add snapshots` (needs a btrfs root)");
    }
    Ok(())
}

fn facts(device: Option<&str>) -> Result<Facts> {
    if !rot_sys::tools::is_root() {
        usage!("reading the snapshots needs root (sudo rot snapshot ...)");
    }
    match device {
        Some(d) => snapshot::read_device(d, &CancelToken::new()),
        None => Facts::running().map_err(|e| rot_core::cli::Usage(format!("{e:#}")).into()),
    }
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
        SnapshotCmd::Add { description } => {
            need_snapper()?;
            let step = snapper::create_step(DEFAULT_CONFIG, &description)
                .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
            ui::run_steps("Create the snapshot?", &[step], yes, false)?;
            Ok(())
        }
        SnapshotCmd::Remove { numbers } => {
            need_snapper()?;
            let existing = facts(None)?.snapshots;
            let step = snapper::delete_step(
                DEFAULT_CONFIG,
                &numbers,
                &existing.iter().map(|s| s.number).collect::<Vec<_>>(),
                recovery::known_good_number(),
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
        SnapshotCmd::KnownGood => known_good(yes),
    }
}

fn known_good(yes: bool) -> Result<()> {
    need_snapper()?;
    if !rot_sys::tools::is_root() {
        usage!("marking the known-good state needs root (sudo rot snapshot known-good)");
    }
    if !recovery::rescue_safe()
        && let Some(step) = recovery::rescue_withdrawal()
    {
        run_logged("rescue", &[step])?;
    }
    let m = Machine::read().map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
    if let Some(why) = m.skip_reason() {
        eprintln!("Not marked: {why}.");
        return Ok(());
    }
    let step = snapper::known_good_step(DEFAULT_CONFIG, &m.userdata())
        .map_err(|e| rot_core::cli::Usage(format!("{e:#}")))?;
    if !rot_core::cli::confirm(
        "Snapshot this boot and make it the last known-good boot entry?",
        yes,
    )? {
        rot_core::cli::declined();
        return Ok(());
    }
    let out = ui::query(&step)?;
    let Ok(number) = out.trim().parse::<u32>() else {
        anyhow::bail!(
            "snapper printed {:?} instead of the new snapshot number",
            out.trim()
        );
    };
    let Some(snap) = snapshot::list(std::path::Path::new("/.snapshots"))?
        .into_iter()
        .find(|e| e.number == number)
    else {
        anyhow::bail!("snapshot {number} was created but cannot be read from /.snapshots");
    };
    run_logged("known-good", &m.steps(&snap)?)?;
    eprintln!(
        "Snapshot {number} is the last known-good state; the boot menu entry \"Rot, last known-good state\" starts it."
    );
    Ok(())
}

fn run_logged(what: &str, steps: &[rot_storage::Step]) -> Result<()> {
    let mut log = TextLog::open(None)?;
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let mut ex = Executor::new(&SystemRunner, &mut log);
    ex.cancel = cancel;
    run_steps(what, steps, &ex)?;
    Ok(())
}

fn rollback(json: bool, yes: bool, number: u32, device: Option<&str>, dry_run: bool) -> Result<()> {
    let f = facts(device)?;
    let r = snapshot::plan_rollback(&f, number, &rot_core::locale::utc_stamp())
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
