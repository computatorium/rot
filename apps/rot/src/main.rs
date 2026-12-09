//! `rot`: headless management for Rot systems.
//!
//! Every command wraps the canonical implementation in rot-core / rot-sys /
//! rot-theme; Settings, Software and the installer use the same libraries.
//! No GUI dependencies. `--json` gives structured output.

mod doctor;
mod pkg;
mod profile;
mod snapshot;
mod sys;
mod theme;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "rot",
    version,
    about = "Manage a Rot system",
    propagate_version = true
)]
struct Cli {
    /// Structured JSON output.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// System overview: release, kernel, platform, packages, services.
    Status {
        /// Also check for pending updates (contacts mirrors).
        #[arg(long)]
        updates: bool,
    },
    /// Diagnose common problems and print the remedy for each.
    Doctor,
    /// Detected hardware.
    Hardware,
    /// Journal messages of the current boot (warnings and worse by default).
    Logs {
        /// Only this systemd unit.
        #[arg(short, long)]
        unit: Option<String>,
        /// Lowest priority shown (emerg..debug).
        #[arg(short, long, default_value = "warning")]
        priority: String,
        /// Follow new messages.
        #[arg(short, long)]
        follow: bool,
    },
    /// Search the repositories.
    Search { terms: Vec<String> },
    /// Install packages (pacman -S --needed; shows a preview and asks).
    Add {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Remove packages and dependencies nothing else needs (pacman -Rs).
    Remove {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// List installed packages.
    List {
        /// Only explicitly installed packages.
        #[arg(short, long)]
        explicit: bool,
        /// Only foreign (AUR/local) packages.
        #[arg(short, long)]
        foreign: bool,
    },
    /// Package details.
    Info { package: String },
    /// Full system upgrade (pacman -Syu) after showing unread Arch news.
    Update {
        /// List pending updates without installing them.
        #[arg(long)]
        check: bool,
        /// With --check: save the result for `rot status` (used by
        /// rot-update-check.timer).
        #[arg(long, requires = "check")]
        record: bool,
        /// Do not fetch Arch news first.
        #[arg(long)]
        no_news: bool,
    },
    /// Arch Linux news published since the last full upgrade.
    News {
        /// Show all recent news, not only unread items.
        #[arg(long)]
        all: bool,
    },
    /// Remove old package cache entries, keeping the newest N versions.
    Clean {
        #[arg(short, long, default_value_t = 2)]
        keep: u32,
    },
    /// List orphaned packages, or remove them with --remove.
    Orphans {
        #[arg(long)]
        remove: bool,
    },
    /// Package groups from the Rot catalog.
    Group {
        #[command(subcommand)]
        cmd: pkg::GroupCmd,
    },
    /// Inspect the package catalog and resolve profiles to package lists.
    Catalog {
        #[command(subcommand)]
        cmd: pkg::CatalogCmd,
    },
    /// Desktop sessions from the Rot catalog.
    Desktop {
        #[command(subcommand)]
        cmd: pkg::DesktopCmd,
    },
    /// Read and change rot.toml.
    Config {
        #[command(subcommand)]
        cmd: sys::ConfigCmd,
    },
    /// Portable profiles: capture, export, compare and apply.
    Profile {
        #[command(subcommand)]
        cmd: profile::ProfileCmd,
    },
    /// Palettes, appearance and generated application themes.
    Theme {
        #[command(subcommand)]
        cmd: theme::ThemeCmd,
    },
    /// Btrfs snapshots of the root file system and rollback.
    Snapshot {
        #[command(subcommand)]
        cmd: snapshot::SnapshotCmd,
    },
    /// Print shell completions.
    Completions { shell: clap_complete::Shell },
    /// Print the rot(1) manual page (roff).
    #[command(hide = true)]
    Manpage,
}

/// Root of Rot's installed data (catalog, palettes, templates).
pub fn data_dir() -> PathBuf {
    std::env::var_os("ROT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/rot"))
}

/// Print `value` as JSON or through `human`.
pub fn emit<T: serde::Serialize>(json: bool, value: &T, human: impl FnOnce(&T)) -> Result<()> {
    if json {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, value)?;
        writeln!(out)?;
    } else {
        human(value);
    }
    Ok(())
}

/// Ask a yes/no question on the terminal; default no.
pub fn confirm(question: &str) -> Result<bool> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("{question} — refusing without a terminal; pass --yes to proceed");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(matches!(s.trim(), "y" | "Y" | "yes"))
}

fn run(cli: Cli) -> Result<()> {
    let json = cli.json;
    match cli.cmd {
        Cmd::Status { updates } => sys::status(json, updates),
        Cmd::Doctor => doctor::run(json),
        Cmd::Hardware => sys::hardware(json),
        Cmd::Logs {
            unit,
            priority,
            follow,
        } => sys::logs(unit, &priority, follow),
        Cmd::Search { terms } => pkg::search(json, &terms),
        Cmd::Add { packages } => pkg::add(packages),
        Cmd::Remove { packages } => pkg::remove(packages),
        Cmd::List { explicit, foreign } => pkg::list(json, explicit, foreign),
        Cmd::Info { package } => pkg::info(&package),
        Cmd::Update {
            check,
            record,
            no_news,
        } => pkg::update(json, check, record, no_news),
        Cmd::News { all } => pkg::news(json, all),
        Cmd::Clean { keep } => pkg::clean(keep),
        Cmd::Orphans { remove } => pkg::orphans(json, remove),
        Cmd::Group { cmd } => pkg::group(json, cmd),
        Cmd::Catalog { cmd } => pkg::catalog(json, cmd),
        Cmd::Desktop { cmd } => pkg::desktop(json, cmd),
        Cmd::Config { cmd } => sys::config(json, cmd),
        Cmd::Profile { cmd } => profile::run(json, cmd),
        Cmd::Theme { cmd } => theme::run(json, cmd),
        Cmd::Snapshot { cmd } => snapshot::run(json, cmd),
        Cmd::Manpage => {
            clap_mangen::Man::new(Cli::command()).render(&mut std::io::stdout())?;
            Ok(())
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "rot", &mut std::io::stdout());
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    // Behave like other Unix tools when output is piped into `head`.
    // SAFETY: called before any threads exist; SIG_DFL is always valid.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot: {e:#}");
            ExitCode::FAILURE
        }
    }
}
