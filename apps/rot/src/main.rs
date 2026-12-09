//! `rot`: headless management for Rot systems.
//!
//! Every command wraps the canonical implementation in rot-core / rot-sys /
//! rot-theme; Settings, Software and the installer use the same libraries.
//! No GUI dependencies. `--json` gives structured output; exit status 0 is
//! success, 1 failure, 2 a usage error or a diagnosed problem; nothing
//! prompts without a terminal (`--yes` answers in advance).

mod backup;
mod boot;
mod doctor;
mod pkg;
mod profile;
mod snapshot;
mod sys;
mod theme;
mod ui;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};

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
    /// Answer confirmations with yes (needed without a terminal).
    #[arg(short = 'y', long, global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

/// journald priorities, most severe first.
#[derive(Clone, Copy, ValueEnum)]
pub enum Priority {
    Emerg,
    Alert,
    Crit,
    Err,
    Warning,
    Notice,
    Info,
    Debug,
}

#[derive(Subcommand)]
enum Cmd {
    /// System overview: release, kernel, platform, packages, services.
    Status {
        /// Also check for pending updates (contacts mirrors).
        #[arg(long)]
        updates: bool,
    },
    /// Diagnose problems and print the remedy for each (read-only).
    Doctor {
        /// Skip checks that use the network.
        #[arg(long)]
        offline: bool,
    },
    /// Fix what `rot doctor` found, where a safe fix exists (previewed, confirmed).
    Repair {
        /// Only these checks (ids as `rot doctor` shows them).
        #[arg(value_name = "CHECK")]
        checks: Vec<String>,
        /// Show what would run, change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Skip checks that use the network.
        #[arg(long)]
        offline: bool,
    },
    /// Detected hardware and the driver groups it needs.
    Hardware,
    /// Journal messages (current boot, warnings and worse by default).
    Logs {
        /// Only this systemd unit.
        #[arg(short, long)]
        unit: Option<String>,
        /// Lowest priority shown.
        #[arg(short, long, value_enum, default_value = "warning")]
        priority: Priority,
        /// Since a time: "2026-12-01 10:00", "yesterday", "-1h".
        #[arg(short = 'S', long, allow_hyphen_values = true)]
        since: Option<String>,
        /// Until a time (same forms as --since).
        #[arg(short = 'U', long, allow_hyphen_values = true)]
        until: Option<String>,
        /// Boot: 0 this one, -1 the previous, …
        #[arg(short, long, default_value = "0", allow_hyphen_values = true)]
        boot: i32,
        /// All boots instead of one.
        #[arg(long, conflicts_with = "boot")]
        all_boots: bool,
        /// Kernel messages only.
        #[arg(short, long)]
        kernel: bool,
        /// The user's own services instead of the system's.
        #[arg(long)]
        user: bool,
        /// Only messages matching this pattern (PCRE, case-insensitive).
        #[arg(short, long)]
        grep: Option<String>,
        /// At most this many of the newest messages.
        #[arg(short = 'n', long)]
        lines: Option<u32>,
        /// Follow new messages.
        #[arg(short, long)]
        follow: bool,
    },
    /// Boot loader, entries, kernels and EFI partition; set default and timeout.
    Boot {
        #[command(subcommand)]
        cmd: Option<boot::BootCmd>,
    },
    /// Search the repositories.
    Search { terms: Vec<String> },
    /// Install packages (pacman -S --needed; pacman previews and asks).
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
    /// btrfs snapshots (snapper): list, create, delete, compare.
    Snapshot {
        #[command(subcommand)]
        cmd: Option<snapshot::SnapshotCmd>,
    },
    /// Back up your files with restic (rot.toml [backup]).
    Backup {
        #[command(subcommand)]
        cmd: Option<backup::BackupCmd>,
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
    /// Return this system to plain Arch Linux (runs `rot-install --remove-layer`).
    Uninstall {
        /// Show what would change; change nothing.
        #[arg(long)]
        dry_run: bool,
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

fn run(cli: Cli) -> Result<()> {
    let (json, yes) = (cli.json, cli.yes);
    match cli.cmd {
        Cmd::Status { updates } => sys::status(json, updates),
        Cmd::Doctor { offline } => doctor::doctor(json, offline),
        Cmd::Repair {
            checks,
            dry_run,
            offline,
        } => doctor::repair(json, yes, &checks, dry_run, offline),
        Cmd::Hardware => sys::hardware(json),
        Cmd::Logs {
            unit,
            priority,
            since,
            until,
            boot,
            all_boots,
            kernel,
            user,
            grep,
            lines,
            follow,
        } => sys::logs(&sys::LogQuery {
            json,
            unit,
            priority,
            since,
            until,
            boot: (!all_boots).then_some(boot),
            kernel,
            user,
            grep,
            lines,
            follow,
        }),
        Cmd::Boot { cmd } => boot::run(json, yes, cmd),
        Cmd::Search { terms } => pkg::search(json, &terms),
        Cmd::Add { packages } => pkg::add(packages, yes),
        Cmd::Remove { packages } => pkg::remove(packages, yes),
        Cmd::List { explicit, foreign } => pkg::list(json, explicit, foreign),
        Cmd::Info { package } => pkg::info(&package),
        Cmd::Update {
            check,
            record,
            no_news,
        } => pkg::update(json, yes, check, record, no_news),
        Cmd::News { all } => pkg::news(json, all),
        Cmd::Clean { keep } => pkg::clean(keep, yes),
        Cmd::Orphans { remove } => pkg::orphans(json, yes, remove),
        Cmd::Snapshot { cmd } => snapshot::run(json, yes, cmd),
        Cmd::Backup { cmd } => backup::run(json, yes, cmd),
        Cmd::Group { cmd } => pkg::group(json, yes, cmd),
        Cmd::Catalog { cmd } => pkg::catalog(json, cmd),
        Cmd::Desktop { cmd } => pkg::desktop(json, yes, cmd),
        Cmd::Config { cmd } => sys::config(json, cmd),
        Cmd::Profile { cmd } => profile::run(json, yes, cmd),
        Cmd::Theme { cmd } => theme::run(json, cmd),
        Cmd::Uninstall { dry_run } => pkg::uninstall(yes, dry_run),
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
            if e.downcast_ref::<ui::Usage>().is_some()
                || e.downcast_ref::<rot_core::config::Invalid>().is_some()
            {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn global_flags_and_new_commands_parse() {
        for argv in [
            &["rot", "repair", "--dry-run", "pacman-lock"][..],
            &["rot", "--json", "boot"],
            &["rot", "boot", "set-default", "rot-linux.conf", "-y"],
            &["rot", "logs", "--since", "-1h", "--boot", "-1", "-p", "err"],
            &["rot", "snapshot", "diff", "3", "0", "--path", "/etc/fstab"],
            &["rot", "backup", "restore", "latest", "--target", "/tmp/x"],
            &["rot", "profile", "apply", "dir", "--yes"],
            &["rot", "uninstall", "--dry-run"],
        ] {
            Cli::try_parse_from(argv).unwrap_or_else(|e| panic!("{argv:?}: {e}"));
        }
        assert!(Cli::try_parse_from(["rot", "logs", "-p", "loud"]).is_err());
        assert!(Cli::try_parse_from(["rot", "logs", "--all-boots", "--boot", "1"]).is_err());
    }
}
