//! The `rot` management command.
//!
//! Information commands read local state only. Mutations take
//! `/run/lock/rot.lock` and elevate only the steps that need root, through
//! `sudo` in the foreground so Ctrl-C reaches them.

mod autoupdate;
mod build;
mod clean;
mod doctor;
mod edit;
mod generations;
mod hostfile;
mod lockfile;
mod mcp;
mod nix;
mod option;
mod packages;
mod palettes;
mod pkg;
mod settings;
mod source;
mod status;
mod system;
mod theme;
mod update;
mod util;

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, anyhow};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use clap_complete::aot::{Shell, generate};

use crate::common::cancel::CancelToken;
use crate::common::release::ReleaseInfo;

use self::build::StageArgs;
use self::settings::ApplyArgs;
use self::util::{Cancelled, UsageError, short_rev, usage};

#[derive(Debug, Parser)]
#[command(
    name = "rot",
    version,
    about = "Manage this Rot system",
    long_about = None,
    after_help = "Your configuration is the host flake in /etc/nixos: rot.json holds what `rot \
                  install`, `rot set` and `rot group` change, the .nix files everything else. \
                  Changes are built first and become the default for the next boot; --now \
                  also switches to them at once, --dry-run only shows what would change.",
    propagate_version = true
)]
struct Cli {
    /// Host flake directory (default: from /etc/rot/release.json, normally /etc/nixos)
    #[arg(long, global = true, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    flake: Option<PathBuf>,

    /// Host attribute under nixosConfigurations (default: from /etc/rot/release.json)
    #[arg(long, global = true, value_name = "NAME")]
    host: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the release, the booted, active and next-boot systems, and pending changes
    Status,

    /// Install programs from Nixpkgs, e.g. `rot install ripgrep kdePackages.kate`
    Install {
        #[arg(value_name = "PACKAGE", required = true)]
        packages: Vec<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Remove programs installed with `rot install`
    Remove {
        #[arg(value_name = "PACKAGE", required = true)]
        packages: Vec<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Search this system's Nixpkgs for programs
    Search {
        #[arg(value_name = "TERM", required = true)]
        terms: Vec<String>,
    },

    /// Update Rot and Nixpkgs, build, and make the result the next-boot default
    #[command(
        after_help = "Shows the new Rot version, the Nixpkgs date, what the changelog says \
                      since the installed version and the package changes. Automatic updates \
                      (`rot set updates on|off`, \
                      /run/current-system/sw/share/doc/rot/updating.md) do the same in the \
                      background and only ever prepare the next boot."
    )]
    Update(update::UpdateArgs),

    /// Build your edits of /etc/nixos and make them the next-boot default
    Apply {
        #[command(flatten)]
        stage: StageArgs,
    },

    /// Return to an earlier generation
    Rollback {
        /// Generation number (default: the one before the next-boot default)
        #[arg(value_name = "GENERATION")]
        generation: Option<u64>,
        #[command(flatten)]
        stage: StageArgs,
    },

    /// List the system generations
    Generations,

    /// Delete old generations and unused packages to free disk space
    #[command(
        after_help = "Never deletes the booted, active or next-boot generation. Without \
                      options, generations older than 30 days go, except the one that was in \
                      use 30 days ago."
    )]
    Clean(clean::CleanArgs),

    /// Change a setting: desktop, theme, mode, updates, … (`rot get` lists them all)
    #[command(
        after_help = "Values: desktop and theme take ids from `rot list desktops|themes`, \
                      palette an id from `rot theme list`, accent palette, a named accent or \
                      #rrggbb, mode dark|light, font, mono-font, serif-font and emoji-font an id \
                      from `rot theme fonts`, font-size points, font-coverage auto|basic|full, \
                      splash and laptop on|off, machine an id from `rot list machines`, nvidia \
                      none|open|proprietary, updates on|off, update-schedule daily|weekly.\n\n\
                      `rot set mode` changes the system default (new sessions, login screen, \
                      boot splash); `rot theme dark|light|toggle` switches only your own \
                      session, at once."
    )]
    Set {
        #[arg(value_enum)]
        key: settings::Key,
        #[arg(value_name = "VALUE")]
        value: String,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Return a setting to its default
    Unset {
        #[arg(value_enum)]
        key: settings::Key,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Show the settings and their values in the running system
    Get {
        #[arg(value_enum)]
        key: Option<settings::Key>,
    },

    /// Application groups: list them, turn them on or off
    Group {
        #[command(subcommand)]
        command: settings::GroupCommand,
    },

    /// List desktops, themes, machine profiles or installed programs
    List {
        #[arg(value_enum)]
        what: settings::ListWhat,
    },

    /// Appearance: switch your session's mode at once, or choose palette, accent and fonts
    Theme {
        #[command(subcommand)]
        command: theme::ThemeCommand,
    },

    /// Open the configuration in your editor
    Edit {
        /// File inside the host flake: configuration (default), rot,
        /// hardware, flake, or a relative path such as modules/extra.nix
        #[arg(value_name = "FILE")]
        file: Option<String>,
    },

    /// Explain any NixOS option of this host: type, value, default, where it is set
    #[command(name = "option")]
    OptionInfo {
        /// Option name, e.g. services.openssh.enable or rot.desktop
        #[arg(value_name = "NAME")]
        name: String,
    },

    /// Build the system without activating it
    Build {
        /// Show package differences against the active system
        #[arg(long)]
        diff: bool,
    },

    /// Packages from other distributions (Arch and the AUR, Debian, Fedora, …)
    Pkg {
        #[command(subcommand)]
        command: pkg::PkgCommand,
    },

    /// Check the configuration and the running system for problems
    Doctor {
        /// Skip evaluating the host configuration
        #[arg(long)]
        quick: bool,

        /// Print the results as JSON
        #[arg(long)]
        json: bool,
    },

    /// Show how to remove Rot from this computer
    Uninstall,

    /// Serve the Model Context Protocol on standard input and output, for AI agents
    #[command(
        after_help = "AI coding agents start this themselves: configure the command \
                      `/run/current-system/sw/bin/rot mcp` (stdio transport) in the agent, or \
                      run `rot agents setup`. Changes are previewed unless the agent asks to \
                      write or apply; /etc/rot/agents/AGENTS.md and \
                      /run/current-system/sw/share/doc/rot/agents.md describe the tools."
    )]
    Mcp,

    /// Set up the AI coding agents and editors of the ai-tools and editors groups
    Agents {
        #[command(subcommand)]
        command: mcp::AgentsCommand,
    },

    /// Print a shell completion script
    Completions {
        #[arg(value_enum)]
        shell: CompletionShell,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

impl From<CompletionShell> for Shell {
    fn from(s: CompletionShell) -> Shell {
        match s {
            CompletionShell::Bash => Shell::Bash,
            CompletionShell::Zsh => Shell::Zsh,
            CompletionShell::Fish => Shell::Fish,
        }
    }
}

/// Everything a subcommand needs: release metadata, the host flake and the
/// cancellation token.
#[derive(Clone)]
pub struct Ctx {
    pub release: Option<ReleaseInfo>,
    release_error: Option<String>,
    flake_dir: Option<PathBuf>,
    host: Option<String>,
    /// Host flake input that follows the Rot release.
    pub input: String,
    pub cancel: CancelToken,
    /// Only Rot's own progress lines and Nix's progress bar, not every
    /// command line and build log.
    pub quiet: bool,
}

impl Ctx {
    fn new(flake: Option<PathBuf>, host: Option<String>, cancel: CancelToken) -> Result<Ctx> {
        let (release, release_error) = match ReleaseInfo::load() {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        let flake_dir = match flake {
            Some(p) => Some(
                std::path::absolute(&p)
                    .map_err(|e| usage(format!("--flake {}: {e}", p.display())))?,
            ),
            None => release.as_ref().map(|r| r.host.flake.clone()),
        };
        let host = host.or_else(|| release.as_ref().map(|r| r.host.name.clone()));
        let input = release
            .as_ref()
            .map(|r| r.host.input.clone())
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| "rot".to_string());
        Ok(Ctx {
            release,
            release_error,
            flake_dir,
            host,
            input,
            cancel,
            quiet: false,
        })
    }

    fn release_problem(&self) -> String {
        self.release_error
            .clone()
            .unwrap_or_else(|| "no release metadata".to_string())
    }

    /// The host flake directory; it must exist and contain flake.nix.
    pub fn flake_dir(&self) -> Result<&Path> {
        let dir = self.flake_dir.as_deref().ok_or_else(|| {
            anyhow!(
                "the host flake directory is unknown ({})\nhint: pass --flake <dir>",
                self.release_problem()
            )
        })?;
        if !dir.join("flake.nix").is_file() {
            return Err(anyhow!(
                "{} is not a host flake (no flake.nix)\nhint: pass --flake <dir> or restore the \
                 host configuration in /etc/nixos",
                dir.display()
            ));
        }
        Ok(dir)
    }

    /// The configured directory even if it is missing (for messages).
    pub fn flake_dir_unchecked(&self) -> Option<&Path> {
        self.flake_dir.as_deref()
    }

    /// The host attribute under nixosConfigurations, validated so that it
    /// can be quoted inside an installable.
    pub fn host(&self) -> Result<&str> {
        let host = self.host.as_deref().ok_or_else(|| {
            anyhow!(
                "the host attribute is unknown ({})\nhint: pass --host <name>",
                self.release_problem()
            )
        })?;
        if host.is_empty()
            || host
                .chars()
                .any(|c| c == '"' || c == '\\' || c.is_control())
        {
            return Err(usage(format!("invalid host attribute name {host:?}")));
        }
        Ok(host)
    }

    pub fn host_unchecked(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The same context with a fresh cancellation token, for clean-up steps
    /// that must run even after the user interrupted the operation.
    pub fn uncancellable(&self) -> Ctx {
        Ctx {
            cancel: CancelToken::new(),
            ..self.clone()
        }
    }

    pub fn with_quiet(&self, quiet: bool) -> Ctx {
        Ctx {
            quiet,
            ..self.clone()
        }
    }

    pub fn check_cancel(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }
}

/// `--version`: the Rot release version and revision of this system.
fn version_string() -> &'static str {
    let s = match ReleaseInfo::load() {
        Ok(r) => format!(
            "{} (rev {})",
            r.version,
            r.rev.as_deref().map_or("unknown", short_rev)
        ),
        Err(_) => format!(
            "{} (no release metadata in /etc/rot/release.json)",
            env!("CARGO_PKG_VERSION")
        ),
    };
    // clap keeps a &'static str; this runs once per process.
    Box::leak(s.into_boxed_str())
}

/// Entry point of the `rot` binary.
pub fn main() -> ExitCode {
    let matches = match Cli::command().version(version_string()).try_get_matches() {
        Ok(m) => m,
        Err(e) => e.exit(),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };

    if let Some(Command::Completions { shell }) = cli.command {
        let mut cmd = Cli::command();
        generate(Shell::from(shell), &mut cmd, "rot", &mut io::stdout());
        return ExitCode::SUCCESS;
    }

    let cancel = CancelToken::new();
    if let Err(e) = cancel.install_signal_handler() {
        util::warn(format_args!("could not install signal handlers: {e:#}"));
    }
    let result =
        Ctx::new(cli.flake, cli.host, cancel.clone()).and_then(|ctx| dispatch(&ctx, cli.command));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => report(&e, &cancel),
    }
}

fn dispatch(ctx: &Ctx, command: Option<Command>) -> Result<()> {
    let Some(command) = command else {
        return status::overview(ctx);
    };
    match command {
        Command::Status => status::run(ctx),
        Command::Install { packages, apply } => packages::install(ctx, &packages, apply),
        Command::Remove { packages, apply } => packages::remove(ctx, &packages, apply),
        Command::Search { terms } => packages::search(ctx, &terms),
        Command::Clean(args) => clean::run(ctx, args),
        Command::Edit { file } => edit::run(ctx, file.as_deref()),
        Command::Set { key, value, apply } => settings::set(ctx, key, &value, apply),
        Command::Unset { key, apply } => settings::unset(ctx, key, apply),
        Command::Get { key } => settings::get(ctx, key),
        Command::Group { command } => settings::group(ctx, command),
        Command::List { what } => settings::list(ctx, what),
        Command::OptionInfo { name } => option::option(ctx, &name),
        Command::Build { diff } => {
            let built = build::build(ctx, diff)?;
            println!("{}", built.path.display());
            Ok(())
        }
        Command::Apply { stage } => update::apply(ctx, stage),
        Command::Update(args) => update::update(ctx, args),
        Command::Generations => generations::list(ctx),
        Command::Rollback { generation, stage } => generations::rollback(ctx, generation, stage),
        Command::Theme { command } => theme::command(ctx, command),
        Command::Pkg { command } => pkg::run(ctx, command),
        Command::Doctor { quick, json } => doctor::run(ctx, quick, json),
        Command::Mcp => mcp::serve(ctx),
        Command::Agents { command } => mcp::agents(ctx, command),
        Command::Uninstall => {
            println!(
                "Rot cannot remove itself while it runs: start macOS (on a Mac) or the other \
                 system or a Linux live USB (on a PC), and run Rot's install command there with \
                 `sh -s -- --uninstall` in place of `sh`. Details: \
                 /run/current-system/sw/share/doc/rot/uninstall.md"
            );
            Ok(())
        }
        Command::Completions { .. } => Ok(()),
    }
}

fn report(err: &anyhow::Error, cancel: &CancelToken) -> ExitCode {
    if err.downcast_ref::<Cancelled>().is_some() || cancel.is_cancelled() {
        eprintln!("rot: cancelled");
        return ExitCode::from(130);
    }
    if let Some(u) = err.downcast_ref::<UsageError>() {
        eprintln!("rot: {u}");
        eprintln!("Try 'rot --help' for more information.");
        return ExitCode::from(2);
    }
    eprintln!("rot: error: {err}");
    for cause in err.chain().skip(1) {
        eprintln!("  caused by: {cause}");
    }
    ExitCode::FAILURE
}
