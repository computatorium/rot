//! `rot-install`: the Rot installer. A terminal UI by default; unattended
//! with `--config install.toml`; `--dry-run` plans and prints every step
//! without running anything (no root needed); `--firstboot` configures an
//! installed system (Apple Silicon).

mod engine;
mod maintain;
mod tui;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::channel;

use anyhow::{Context, Result, bail};
use clap::Parser;
use rot_install::config::InstallConfig;
use rot_install::system::{LOG_PATH, TargetFiles, firstboot_steps};
use rot_storage::{AlongsideTarget, Step, StepInput, alongside, units::human_bytes};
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
    #[arg(long)]
    yes: bool,
    /// Print the disks with their stable ids and where Rot could go.
    #[arg(long)]
    list_disks: bool,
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

fn main() {
    let args = Args::parse();
    if let Err(e) = real_main(args) {
        eprintln!("rot-install: {e:#}");
        std::process::exit(1);
    }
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
        return list_disks(&env);
    }
    match a.config {
        Some(path) => unattended(env, &path, a.yes),
        None => {
            if !env.dry_run && !env.is_root() {
                bail!("run the installer as root (or try it with --dry-run)");
            }
            tui::run(env)
        }
    }
}

fn unattended(env: Env, path: &std::path::Path, yes: bool) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let cfg: InstallConfig =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let snap = if env.firstboot {
        None
    } else {
        Some(env.snapshot()?)
    };
    let p = engine::prepare(&env, &cfg, snap.as_ref())?;
    for l in p.review(&env)? {
        println!("{l}");
    }
    if env.dry_run {
        return print_steps(&env, &p);
    }
    if !env.is_root() {
        bail!("installing needs root; nothing was changed");
    }
    let secrets = secrets(&p)?;
    maintain::confirm(p.confirm_word(), yes)?;
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let (tx, rx) = channel();
    let env = Arc::new(env);
    let (e2, p2, digest) = (env.clone(), p.clone(), p.digest.clone());
    let worker = std::thread::spawn(move || engine::run(&e2, &p2, &digest, secrets, cancel, tx));
    let mut result = Ok(());
    for m in rx {
        match m {
            Progress::Event(v) => print_event(&v),
            Progress::Finished(Ok(s)) => println!("\n{s}"),
            Progress::Finished(Err(e)) => result = Err(anyhow::anyhow!(e)),
        }
    }
    let _ = worker.join();
    result
}

fn print_event(v: &serde_json::Value) {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    match v["event"].as_str() {
        Some("phase") => println!("== {} ({} steps)", s("phase"), v["steps"]),
        Some("step-start") => println!("[{} {}] {}", s("phase"), v["index"], s("label")),
        Some("output") => println!("    {}", s("line")),
        Some("step-failed") => eprintln!(
            "FAILED: {}\n  {}\n  Recovery: {}",
            s("label"),
            s("detail"),
            s("recovery")
        ),
        Some("refused") => eprintln!("REFUSED: {}", s("reason")),
        _ => {}
    }
}

/// Every step of every phase, with file contents.
fn print_steps(env: &Env, p: &Prepared) -> Result<()> {
    let print = |phase: &str, steps: &[Step]| {
        println!("\n== {phase} ({} steps)", steps.len());
        for (i, s) in steps.iter().enumerate() {
            println!("{:3}. {}\n     {}", i + 1, s.label, s.display());
            if let StepInput::Text(t) = &s.input {
                for l in t.lines() {
                    println!("       | {l}");
                }
            }
        }
    };
    match (&p.plan, p.install(env)?) {
        (Some(plan), Some(install)) => {
            print("storage", &rot_storage::steps(plan));
            print("pacstrap", &install.pacstrap_steps());
            print(
                "system (files from the target shown as templates)",
                &install.configure_steps(&TargetFiles::preview())?,
            );
        }
        _ => print(
            "firstboot",
            &firstboot_steps(&p.inputs(env), &TargetFiles::preview()),
        ),
    }
    println!("\nDry run: nothing was changed.");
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

fn list_disks(env: &Env) -> Result<()> {
    let snap = env.snapshot()?;
    println!(
        "Platform {}, firmware {}{}.\n",
        snap.platform.id(),
        snap.firmware.id(),
        if env.is_root() {
            ""
        } else {
            " (not root: partitions were not inspected, so next-to-existing modes are not offered)"
        }
    );
    for d in &snap.storage.disks {
        let boot = snap.boot_disk.as_deref() == Some(d.dev.kname.as_str());
        println!(
            "{}{}\n  erase:  mode = {{ kind = \"erase\", disk = \"{}\" }}",
            d.identity_line(),
            if boot {
                "  (the installer's own medium)"
            } else {
                ""
            },
            d.stable_id()
        );
        for p in &d.parts {
            println!(
                "  part:   {}  PARTUUID {}",
                p.describe(),
                p.partuuid.as_deref().unwrap_or("-")
            );
        }
    }
    let sp = alongside::spaces(&snap);
    for s in &sp.spaces {
        let target = match &s.target {
            AlongsideTarget::Free { start } => format!("{{ kind = \"free\", start = {start} }}"),
            AlongsideTarget::Shrink { partuuid } => {
                format!("{{ kind = \"shrink\", partuuid = \"{partuuid}\" }}")
            }
        };
        println!(
            "\nNext to existing systems on {}: {} (up to {})\n  mode = {{ kind = \"alongside\", disk = \"{}\", target = {target} }}",
            s.disk,
            s.reason,
            human_bytes(s.max),
            s.disk_id
        );
    }
    for u in &sp.unusable {
        println!("\nNot usable: {}: {}", u.what, u.why);
    }
    if snap.platform == rot_sys::hw::system::Platform::AppleSilicon {
        for d in &snap.storage.disks {
            if let Ok(regions) = rot_storage::plan::apple_regions(d) {
                for r in regions {
                    println!(
                        "\nAsahi-prepared space on {}: {}\n  mode = {{ kind = \"apple-free\", region_start = {} }}",
                        d.dev.path,
                        human_bytes(r.sectors() * d.log_sec()),
                        r.start
                    );
                }
            }
        }
    }
    Ok(())
}
