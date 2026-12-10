use std::path::PathBuf;

use anyhow::Result;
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
    #[command(
        about = "Show the backup setup and the last backup",
        long_about = "Show the repository, the folders backed up, the password file, whether the daily schedule is on and the latest backup."
    )]
    Status,

    #[command(
        about = "Create the repository",
        long_about = "Create the restic repository set in `backup.repository`, and a random password file if there is none. Keep a copy of the password elsewhere: without it the backups cannot be read."
    )]
    Init,

    #[command(
        about = "Back up now",
        long_about = "Back up the configured folders now, then remove old backups according to the retention settings."
    )]
    Now {
        #[arg(long, hide = true)]
        scheduled: bool,
    },

    #[command(
        about = "List backups",
        long_about = "List the backups in the repository, oldest first, with their date and size."
    )]
    List,

    #[command(
        about = "Restore files from a backup",
        long_about = "Restore a backup, or only some of its paths, into a directory. The default target is ~/rot-restore-ID.",
        after_help = "Examples:\n  rot backup restore latest --target ~/restored\n  rot backup restore 1a2b3c4d --target ~/restored --include Documents"
    )]
    Restore {
        #[arg(help = "Backup id from `rot backup list`, or `latest`")]
        snapshot: String,

        #[arg(long, value_hint = clap::ValueHint::DirPath, help = "Directory to restore into")]
        target: Option<PathBuf>,

        #[arg(
            long = "include",
            value_name = "PATH",
            help = "Restore only this path; may be repeated"
        )]
        include: Vec<String>,
    },

    #[command(
        about = "Verify the repository",
        long_about = "Check the repository for damage. This reads the repository metadata and can take a while."
    )]
    Check,

    #[command(
        about = "Turn the daily schedule on",
        long_about = "Turn on the daily backup (a systemd user timer)."
    )]
    Enable,

    #[command(
        about = "Turn the daily schedule off",
        long_about = "Turn off the daily backup; backups can still be made with `rot backup now`."
    )]
    Disable,
}

impl BackupCmd {
    pub fn reports(&self) -> bool {
        matches!(self, BackupCmd::Status | BackupCmd::List)
    }
}

fn need_restic() -> Result<()> {
    if rot_sys::tools::find("restic").is_none() {
        usage!("restic is not installed: `rot add restic`");
    }
    Ok(())
}

fn setup() -> Result<(BackupConfig, Restic)> {
    let cfg = rot_core::appearance::load_config()?.backup;
    let r = match Restic::new(&cfg, &rot_sys::fsutil::home()?) {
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
            let last = Restic::new(&cfg, &rot_sys::fsutil::home()?)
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
                None => rot_sys::fsutil::home()?.join(format!("rot-restore-{snapshot}")),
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
