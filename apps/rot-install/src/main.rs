#![forbid(unsafe_code)]
mod disks;
mod engine;
mod flow;
mod gui;
mod maintain;
mod tui;

use std::cell::Cell;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use rot_core::{cli, diagnosed, usage};
use rot_install::config::{InstallConfig, check_passphrase, check_password};
use rot_install::system::{LOG_PATH, TargetFiles, firstboot_steps};
use rot_storage::receipt::ReceiptState;
use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::engine::{Env, Prepared, Progress, Secrets};

#[derive(Parser)]
#[command(name = "rot-install", version, about = "Install Rot")]
struct Args {
    #[arg(long)]
    config: Option<PathBuf>,

    #[arg(long)]
    dry_run: bool,

    #[arg(long)]
    firstboot: bool,

    #[arg(long, conflicts_with_all = ["config", "list_disks", "remove_layer", "uninstall"])]
    tui: bool,

    #[arg(short = 'y', long)]
    yes: bool,

    #[arg(long)]
    list_disks: bool,

    #[arg(long, requires = "list_disks")]
    json: bool,

    #[arg(long, conflicts_with_all = ["config", "firstboot", "uninstall", "list_disks"])]
    remove_layer: bool,

    #[arg(long, conflicts_with_all = ["config", "firstboot", "list_disks"])]
    uninstall: bool,

    #[arg(long, value_name = "FILE", requires = "uninstall")]
    receipt: Option<PathBuf>,

    #[arg(long, value_name = "URL")]
    rot_repo: Option<String>,

    #[arg(long, default_value = LOG_PATH)]
    log: PathBuf,
}

struct Given {
    user: Option<Secret>,
    root: Option<Secret>,
    luks: Option<Secret>,
}

impl Given {
    fn take() -> Result<Given, rot_sys::secret::EnvNotCleared> {
        Ok(Given {
            user: rot_sys::secret::take_env("ROT_INSTALL_PASSWORD")?,
            root: rot_sys::secret::take_env("ROT_INSTALL_ROOT_PASSWORD")?,
            luks: rot_sys::secret::take_env("ROT_INSTALL_LUKS_PASSPHRASE")?,
        })
    }
}

fn main() -> ExitCode {
    let given = Given::take();
    rot_sys::secret::harden_process();
    let result = given
        .map_err(anyhow::Error::from)
        .and_then(|given| real_main(Args::parse(), given));
    cli::finish("rot-install", result)
}

fn real_main(a: Args, given: Given) -> Result<()> {
    if a.list_disks || a.dry_run {
        rot_sys::signal::default_sigpipe();
    }
    if a.remove_layer || a.uninstall {
        let o = maintain::Opts {
            dry_run: a.dry_run,
            yes: a.yes,
            log: a.log,
            luks: Cell::new(given.luks),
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
        Some(path) => unattended(env, &path, a.yes, given),
        None => {
            if !env.dry_run && !env.is_root() {
                usage!("run the installer as root (or try it with --dry-run)");
            }
            if !a.tui && graphical() {
                gui::run(env)
            } else {
                tui::run(env)
            }
        }
    }
}

fn graphical() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        && rot_ui::check_display().is_ok()
}

fn unattended(env: Env, path: &std::path::Path, yes: bool, given: Given) -> Result<()> {
    let text = rot_sys::fsutil::read_capped(path, 1 << 20)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let cfg: InstallConfig = match toml::from_str(&text) {
        Ok(c) => c,
        Err(e) => diagnosed!("{}: {e}", path.display()),
    };
    let snap = if env.firstboot {
        None
    } else {
        Some(engine::snapshot()?)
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
    eprintln!("{}", env.keyboard(&p.cfg.keymap, false));
    let secrets = secrets(&p, given)?;
    if !maintain::confirm(&p.confirm_word(), yes)? {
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

fn print_steps(env: &Env, p: &Prepared) -> Result<()> {
    match (&p.plan, p.install(env)?) {
        (Some(plan), Some(install)) => {
            maintain::show_phase(
                "preflight",
                &install.preflight_steps(&rot_core::pacman::keyrings_in(
                    &rot_core::pacman::installed()?,
                )),
            );
            maintain::show_phase("storage", &rot_storage::steps(plan));
            let planned = install.planned_firmware()?;
            maintain::show_phase(
                "receipt",
                &[install.receipt_step(ReceiptState::Installing, planned)?],
            );
            maintain::show_phase("pacstrap", &install.pacstrap_steps());
            maintain::show_phase(
                "system (files from the target shown as templates)",
                &install.configure_steps(&TargetFiles::preview())?,
            );
            maintain::show_phase("firmware", &install.firmware_steps()?);
            maintain::show_phase(
                "fallback (only if the firmware refuses the boot entry)",
                &install.fallback_steps()?,
            );
            maintain::show_phase(
                "receipt",
                &[install.receipt_step(ReceiptState::Installed, planned)?],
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

type Rule = fn(&Secret) -> Result<(), String>;

fn secrets(p: &Prepared, given: Given) -> Result<Secrets> {
    let get = |var: &str, given: Option<Secret>, what: &str, rule: Rule| -> Result<Secret> {
        if let Some(v) = given {
            rule(&v).map_err(|m| anyhow!("{var}: {m}"))?;
            return Ok(v);
        }
        loop {
            let a = prompt_hidden(&format!("{what}: "))?;
            let b = prompt_hidden(&format!("{what} (again): "))?;
            if let Err(m) = rule(&a) {
                eprintln!("{m}");
            } else if a != b {
                eprintln!("The two entries differ; try again.");
            } else {
                return Ok(a);
            }
        }
    };
    let user = get(
        "ROT_INSTALL_PASSWORD",
        given.user,
        &format!("Password for {}", p.cfg.user.name),
        check_password,
    )?;
    let root = if p.cfg.user.admin {
        None
    } else {
        Some(get(
            "ROT_INSTALL_ROOT_PASSWORD",
            given.root,
            "Password for root",
            check_password,
        )?)
    };
    let luks = match &p.plan {
        Some(plan) if plan.luks.is_some() => Some(get(
            "ROT_INSTALL_LUKS_PASSPHRASE",
            given.luks,
            "Disk encryption passphrase",
            check_passphrase,
        )?),
        _ => None,
    };
    Ok(Secrets { user, root, luks })
}

fn prompt_hidden(prompt: &str) -> Result<Secret> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let Ok(echo) = rot_sys::term::NoEcho::new(&std::io::stdin()) else {
        bail!("standard input is not a terminal; set the ROT_INSTALL_* variables instead");
    };
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    drop(echo);
    eprintln!();
    r?;
    let s = Secret::new(line.trim_end_matches(['\n', '\r']).to_string());
    line.clear();
    Ok(s)
}

fn list_disks(env: &Env, json: bool) -> Result<()> {
    let report = disks::report(&engine::snapshot()?, &rot_storage::Ids::generate()?);
    cli::emit(json, &report.disks, |_| {
        disks::print(&report, env.is_root())
    })
}
