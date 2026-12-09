//! `rot backup`: restic backups configured in `rot.toml [backup]`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::backup::{self, BackupConfig, Restic};
use rot_core::fmt;
use rot_core::service::{self, Manager};
use rot_core::step::Step;
use serde::Serialize;

use rot_core::cli::emit;
use rot_core::usage;

use crate::ui;

#[derive(Subcommand)]
pub enum BackupCmd {
    /// Configuration, timer and last backup (default).
    Status,
    /// Create the repository and its password file.
    Init,
    /// Back up now, then apply the retention policy.
    Now {
        /// Run from the timer: quiet when no repository is reachable.
        #[arg(long, hide = true)]
        scheduled: bool,
    },
    /// List backups.
    List,
    /// Restore a backup into a new directory (never over your files).
    Restore {
        /// Snapshot id from `rot backup list`, or `latest`.
        snapshot: String,
        /// Where to restore (default: ~/rot-restore-<snapshot>).
        #[arg(long, value_hint = clap::ValueHint::DirPath)]
        target: Option<PathBuf>,
        /// Only these paths from the backup.
        #[arg(long = "include", value_name = "PATH")]
        include: Vec<String>,
    },
    /// Verify the repository's integrity.
    Check,
    /// Back up daily with a systemd user timer.
    Enable,
    /// Stop the daily backup.
    Disable,
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .context("HOME is not set")
}

fn need_restic() -> Result<()> {
    if rot_sys::tools::find("restic").is_none() {
        usage!("restic is not installed: `rot add restic`");
    }
    Ok(())
}

fn setup() -> Result<(BackupConfig, Restic)> {
    let cfg = rot_core::appearance::load_config()?.backup;
    let r = match Restic::new(&cfg, &home()?) {
        Ok(r) => r,
        Err(e) => usage!("{e:#}"),
    };
    Ok((cfg, r))
}

fn need_password(r: &Restic) -> Result<()> {
    if !r.password_file().exists() {
        usage!(
            "{} does not exist: run `rot backup init` for a new repository, or put the existing \
             repository's password there",
            r.password_file().display()
        );
    }
    Ok(())
}

#[derive(Serialize)]
struct Status {
    repository: Option<String>,
    password_file: String,
    paths: Vec<String>,
    timer_enabled: bool,
    last: Option<backup::BackupSnapshot>,
}

fn list(r: &Restic) -> Result<Vec<backup::BackupSnapshot>> {
    backup::parse_snapshots(&r.snapshots().capture()?)
}

pub fn run(json: bool, yes: bool, cmd: Option<BackupCmd>) -> Result<()> {
    match cmd.unwrap_or(BackupCmd::Status) {
        BackupCmd::Status => {
            let cfg = rot_core::appearance::load_config()?.backup;
            let last = Restic::new(&cfg, &home()?)
                .ok()
                .filter(|r| r.password_file().exists() && rot_sys::tools::find("restic").is_some())
                .and_then(|r| list(&r).ok())
                .and_then(|mut v| v.pop());
            let s = Status {
                repository: cfg.repository.clone(),
                password_file: cfg.password_file.clone(),
                paths: cfg.paths.clone(),
                timer_enabled: service::is_enabled(Manager::User, backup::TIMER),
                last,
            };
            emit(json, &s, |s| {
                println!(
                    "Repository  {}",
                    s.repository.as_deref().unwrap_or("not configured")
                );
                println!("Paths       {}", s.paths.join(" "));
                println!("Password    {}", s.password_file);
                println!(
                    "Schedule    {}",
                    if s.timer_enabled {
                        "daily (rot-backup.timer)"
                    } else {
                        "manual (`rot backup enable` for daily)"
                    }
                );
                match &s.last {
                    Some(l) => println!(
                        "Last        {} {}",
                        l.short_id,
                        fmt::parse_rfc3339(&l.time)
                            .map(|t| format!("{} ({})", fmt::datetime(t), fmt::ago(t, fmt::now())))
                            .unwrap_or_else(|| l.time.clone())
                    ),
                    None => println!("Last        none"),
                }
                if s.repository.is_none() {
                    println!(
                        "\nSet a repository first: rot config set backup.repository /run/media/$USER/DISK/rot-backup"
                    );
                }
            })
        }
        BackupCmd::Init => {
            need_restic()?;
            let (_, r) = setup()?;
            let pw = r.password_file().to_path_buf();
            // Idempotent: an existing repository that opens with this
            // password is already set up.
            if pw.exists() && r.snapshots().capture().is_ok() {
                eprintln!("The repository is already initialised.");
                return Ok(());
            }
            let mut created = false;
            if !pw.exists() {
                if !rot_core::cli::confirm(
                    &format!(
                        "Create a new random repository password in {}?",
                        pw.display()
                    ),
                    yes,
                )? {
                    return Ok(());
                }
                backup::create_password_file(&pw)?;
                created = true;
            }
            ui::run_steps("Create the repository?", &[r.init()], yes, false)?;
            if created {
                eprintln!(
                    "\nKeep a copy of {} somewhere other than this computer (a password manager):\n\
                     without it the backups cannot be read.",
                    pw.display()
                );
            }
            Ok(())
        }
        BackupCmd::Now { scheduled } => {
            need_restic()?;
            let (cfg, r) = setup()?;
            need_password(&r)?;
            let mut steps = vec![r.backup(&cfg)];
            steps.extend(r.forget(&cfg));
            if scheduled {
                // Unattended: nothing to confirm, the timer is the consent.
                for s in &steps {
                    eprintln!("Running: {}", s.display(false));
                    s.run(false)?;
                }
                return Ok(());
            }
            ui::run_steps("Back up now?", &steps, true, false)?;
            Ok(())
        }
        BackupCmd::List => {
            need_restic()?;
            let (_, r) = setup()?;
            need_password(&r)?;
            let v = list(&r)?;
            emit(json, &v, |v| {
                if v.is_empty() {
                    println!("No backups yet (`rot backup now`).");
                }
                for s in v {
                    let when =
                        fmt::parse_rfc3339(&s.time).map_or_else(|| s.time.clone(), fmt::datetime);
                    let size = s
                        .summary
                        .as_ref()
                        .map(|x| {
                            format!(
                                "{}, {} files, {} new",
                                fmt::bytes(x.total_bytes_processed),
                                x.total_files_processed,
                                fmt::bytes(x.data_added)
                            )
                        })
                        .unwrap_or_default();
                    println!("{}  {when}  {}  {size}", s.short_id, s.paths.join(" "));
                }
            })
        }
        BackupCmd::Restore {
            snapshot,
            target,
            include,
        } => {
            need_restic()?;
            let (_, r) = setup()?;
            need_password(&r)?;
            let target = match target {
                Some(t) if t.is_absolute() => t,
                Some(t) => std::env::current_dir()?.join(t),
                None => home()?.join(format!("rot-restore-{snapshot}")),
            };
            let step = match r.restore(&snapshot, &target, &include) {
                Ok(s) => s,
                Err(e) => usage!("{e:#}"),
            };
            if ui::run_steps("Restore?", &[step], yes, false)? {
                eprintln!(
                    "Restored into {}; copy back what you need.",
                    target.display()
                );
            }
            Ok(())
        }
        BackupCmd::Check => {
            need_restic()?;
            let (_, r) = setup()?;
            need_password(&r)?;
            ui::run_steps("Verify the repository?", &[r.check()], true, false)?;
            Ok(())
        }
        BackupCmd::Enable => timer(true, yes),
        BackupCmd::Disable => timer(false, yes),
    }
}

/// `systemctl --user enable|disable --now rot-backup.timer`.
fn timer(enable: bool, yes: bool) -> Result<()> {
    if enable {
        let (_, r) = setup()?;
        need_password(&r)?;
    }
    let step = Step::new(
        if enable {
            "Back up daily"
        } else {
            "Stop daily backups"
        },
        [
            "systemctl",
            "--user",
            if enable { "enable" } else { "disable" },
            "--now",
            backup::TIMER,
        ],
    );
    ui::run_steps("Change the backup schedule?", &[step], yes, false)?;
    Ok(())
}
