//! `rot-install`: the Rot installer. A terminal UI by default; unattended
//! with `--config install.toml`; `--dry-run` plans and prints every step
//! without running anything (no root needed); `--firstboot` configures an
//! installed system (Apple Silicon).

mod disks;
mod engine;
mod maintain;
mod tui;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;

use anyhow::{Context, Result, bail};
use clap::Parser;
use rot_core::{cli, diagnosed, usage};
use rot_install::config::InstallConfig;
use rot_install::system::{LOG_PATH, TargetFiles, firstboot_steps};
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::engine::{Env, Prepared, Progress, Secrets};

#[derive(Parser)]
#[command(name = "rot-install", version, about = "Install Rot")]
struct Args {
    /// Unattended installation from this file (see arch/install.example.toml).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Plan and print every step; run nothing (works without root).
    #[arg(long)]
    dry_run: bool,
    /// Configure this installed system instead (Apple Silicon first boot).
    #[arg(long)]
    firstboot: bool,
    /// Unattended: skip typing the confirmation word.
    #[arg(short = 'y', long)]
    yes: bool,
    /// Print the disks with their stable ids and where Rot could go.
    #[arg(long)]
    list_disks: bool,
    /// With --list-disks: one JSON array of disks.
    #[arg(long, requires = "list_disks")]
    json: bool,
    /// Return this installed system to plain Arch Linux: remove Rot's
    /// packages, repository, login session and key (user data is kept).
    #[arg(long, conflicts_with_all = ["config", "firstboot", "uninstall", "list_disks"])]
    remove_layer: bool,
    /// From the live medium: remove an installation, deleting only what its
    /// receipt names and the disks confirm.
    #[arg(long, conflicts_with_all = ["config", "firstboot", "list_disks"])]
    uninstall: bool,
    /// The receipt for --uninstall (default: read from Rot's root partition).
    #[arg(long, value_name = "FILE", requires = "uninstall")]
    receipt: Option<PathBuf>,
    /// Rot repository server for pacstrap (default: the live medium's copy
    /// in /opt/rot/repo when present, else the catalog's).
    #[arg(long, value_name = "URL")]
    rot_repo: Option<String>,
    /// JSON-lines log.
    #[arg(long, default_value = LOG_PATH)]
    log: PathBuf,
}

fn main() -> ExitCode {
    cli::finish("rot-install", real_main(Args::parse()))
}

fn real_main(a: Args) -> Result<()> {
    if a.remove_layer || a.uninstall {
        let o = maintain::Opts {
            dry_run: a.dry_run,
            yes: a.yes,
            log: a.log,
        };
        return if a.remove_layer {
            maintain::remove_layer(&o)
        } else {
            maintain::uninstall(&o, a.receipt.as_deref())
        };
    }
    let env = Env::load(a.dry_run, a.firstboot, a.log, a.rot_repo)?;
    if a.list_disks {
        return list_disks(&env, a.json);
    }
    match a.config {
        Some(path) => unattended(env, &path, a.yes),
        None => {
            if !env.dry_run && !env.is_root() {
                usage!("run the installer as root (or try it with --dry-run)");
            }
            tui::run(env)
        }
    }
}

fn unattended(env: Env, path: &std::path::Path, yes: bool) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let cfg: InstallConfig = match toml::from_str(&text) {
        Ok(c) => c,
        Err(e) => diagnosed!("{}: {e}", path.display()),
    };
    let snap = if env.firstboot {
        None
    } else {
        Some(env.snapshot()?)
    };
    let p = engine::prepare(&env, &cfg, snap.as_ref())?;
    for l in p.review(&env)? {
        eprintln!("{l}");
    }
    if env.dry_run {
        return print_steps(&env, &p);
    }
    if !env.is_root() {
        usage!("installing needs root; nothing was changed");
    }
    let secrets = secrets(&p)?;
    if !maintain::confirm(p.confirm_word(), yes)? {
        return Ok(());
    }
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let (tx, rx) = channel();
    let env = Arc::new(env);
    let (e2, p2, digest) = (env.clone(), p.clone(), p.digest.clone());
    let worker = std::thread::spawn(move || engine::run(&e2, &p2, &digest, secrets, cancel, tx));
    let mut result = Ok(());
    for m in rx {
        match m {
            Progress::Event(v) => {
                if let Some(l) = rot_storage::textlog::event_line(&v) {
                    eprintln!("{l}");
                }
            }
            Progress::Finished(Ok(s)) => eprintln!("\n{s}"),
            Progress::Finished(Err(e)) => result = Err(anyhow::anyhow!(e)),
        }
    }
    let _ = worker.join();
    result
}

/// Every step of every phase, with file contents.
fn print_steps(env: &Env, p: &Prepared) -> Result<()> {
    match (&p.plan, p.install(env)?) {
        (Some(plan), Some(install)) => {
            maintain::show_phase("storage", &rot_storage::steps(plan));
            maintain::show_phase("pacstrap", &install.pacstrap_steps());
            maintain::show_phase(
                "system (files from the target shown as templates)",
                &install.configure_steps(&TargetFiles::preview())?,
            );
        }
        _ => maintain::show_phase(
            "firstboot",
            &firstboot_steps(&p.inputs(env), &TargetFiles::preview()),
        ),
    }
    cli::dry_run_done();
    Ok(())
}

/// Secrets from the environment (`ROT_INSTALL_PASSWORD`,
/// `ROT_INSTALL_ROOT_PASSWORD`, `ROT_INSTALL_LUKS_PASSPHRASE`), else asked
/// on the terminal without echo.
fn secrets(p: &Prepared) -> Result<Secrets> {
    let get = |var: &str, what: &str| -> Result<Secret> {
        if let Ok(v) = std::env::var(var) {
            // SAFETY: single-threaded at this point; the variable is not needed again.
            unsafe { std::env::remove_var(var) };
            if v.is_empty() {
                bail!("{var} is empty");
            }
            return Ok(Secret::new(v));
        }
        loop {
            let a = prompt_hidden(&format!("{what}: "))?;
            let b = prompt_hidden(&format!("{what} (again): "))?;
            if a.is_empty() {
                eprintln!("It must not be empty.");
            } else if a != b {
                eprintln!("The two entries differ; try again.");
            } else {
                return Ok(a);
            }
        }
    };
    let user = get(
        "ROT_INSTALL_PASSWORD",
        &format!("Password for {}", p.cfg.user.name),
    )?;
    let root = if p.cfg.user.admin {
        None
    } else {
        Some(get("ROT_INSTALL_ROOT_PASSWORD", "Password for root")?)
    };
    let luks = match &p.plan {
        Some(plan) if plan.luks.is_some() => Some(get(
            "ROT_INSTALL_LUKS_PASSPHRASE",
            "Disk encryption passphrase",
        )?),
        _ => None,
    };
    Ok(Secrets { user, root, luks })
}

fn prompt_hidden(prompt: &str) -> Result<Secret> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    // SAFETY: plain termios calls on stdin with a zeroed struct filled by tcgetattr.
    let saved = unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut t) != 0 {
            bail!("standard input is not a terminal; set the ROT_INSTALL_* variables instead");
        }
        let saved = t;
        t.c_lflag &= !libc::ECHO;
        libc::tcsetattr(0, libc::TCSANOW, &t);
        saved
    };
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    // SAFETY: restores the attributes read above.
    unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
    eprintln!();
    r?;
    let s = Secret::new(line.trim_end_matches(['\n', '\r']).to_string());
    line.clear();
    Ok(s)
}

fn list_disks(env: &Env, json: bool) -> Result<()> {
    let report = disks::report(&env.snapshot()?);
    cli::emit(json, &report.disks, |_| {
        disks::print(&report, env.is_root())
    })
}
