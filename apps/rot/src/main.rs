mod backup;
mod boot;
mod care;
mod doctor;
mod pkg;
mod privacy;
mod profile;
mod secureboot;
mod snapshot;
mod sys;
mod theme;
mod ui;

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
    #[arg(long, global = true)]
    json: bool,

    #[arg(short = 'y', long, global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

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
    Status {
        #[arg(long)]
        updates: bool,
    },

    Doctor {
        #[arg(long)]
        offline: bool,
    },

    Repair {
        #[arg(value_name = "CHECK")]
        checks: Vec<String>,

        #[arg(long)]
        dry_run: bool,

        #[arg(long)]
        offline: bool,
    },

    Hardware,

    Care {
        #[command(subcommand)]
        cmd: Option<care::CareCmd>,
    },

    Logs {
        #[arg(short, long)]
        unit: Option<String>,

        #[arg(short, long, value_enum, default_value = "warning")]
        priority: Priority,

        #[arg(short = 'S', long, allow_hyphen_values = true)]
        since: Option<String>,

        #[arg(short = 'U', long, allow_hyphen_values = true)]
        until: Option<String>,

        #[arg(short, long, default_value = "0", allow_hyphen_values = true)]
        boot: i32,

        #[arg(long, conflicts_with = "boot")]
        all_boots: bool,

        #[arg(short, long)]
        kernel: bool,

        #[arg(long)]
        user: bool,

        #[arg(short, long)]
        grep: Option<String>,

        #[arg(short = 'n', long)]
        lines: Option<u32>,

        #[arg(short, long)]
        follow: bool,
    },

    Boot {
        #[command(subcommand)]
        cmd: Option<boot::BootCmd>,
    },

    Search {
        terms: Vec<String>,
    },

    Add {
        #[arg(required = true)]
        packages: Vec<String>,
    },

    Remove {
        #[arg(required = true)]
        packages: Vec<String>,
    },

    List {
        #[arg(short, long)]
        explicit: bool,

        #[arg(short, long)]
        foreign: bool,
    },

    Info {
        package: String,
    },

    Update {
        #[arg(long)]
        check: bool,

        #[arg(long, requires = "check")]
        record: bool,

        #[arg(long)]
        no_news: bool,

        #[arg(long, conflicts_with_all = ["check", "no_news"])]
        extras: bool,
    },

    News {
        #[arg(long)]
        all: bool,
    },

    Clean {
        #[arg(short, long, default_value_t = 2)]
        keep: u32,
    },

    Orphans {
        #[arg(long)]
        remove: bool,
    },

    Snapshot {
        #[command(subcommand)]
        cmd: Option<snapshot::SnapshotCmd>,
    },

    Backup {
        #[command(subcommand)]
        cmd: Option<backup::BackupCmd>,
    },

    Group {
        #[command(subcommand)]
        cmd: pkg::GroupCmd,
    },

    Catalog {
        #[command(subcommand)]
        cmd: pkg::CatalogCmd,
    },

    Desktop {
        #[command(subcommand)]
        cmd: pkg::DesktopCmd,
    },

    Config {
        #[arg(long)]
        component: Option<String>,
        #[command(subcommand)]
        cmd: sys::ConfigCmd,
    },

    Profile {
        #[command(subcommand)]
        cmd: profile::ProfileCmd,
    },

    Privacy {
        #[command(subcommand)]
        cmd: privacy::PrivacyCmd,
    },

    Secureboot {
        #[command(subcommand)]
        cmd: secureboot::SecureBootCmd,
    },

    Theme {
        #[command(subcommand)]
        cmd: theme::ThemeCmd,
    },

    Uninstall {
        #[arg(long)]
        dry_run: bool,
    },

    Completions {
        shell: clap_complete::Shell,
    },

    #[command(hide = true)]
    Manpage,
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
        Cmd::Care { cmd } => care::run(cmd),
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
            extras,
        } => pkg::update(json, yes, check, record, no_news, extras),
        Cmd::News { all } => pkg::news(json, all),
        Cmd::Clean { keep } => pkg::clean(keep, yes),
        Cmd::Orphans { remove } => pkg::orphans(json, yes, remove),
        Cmd::Snapshot { cmd } => snapshot::run(json, yes, cmd),
        Cmd::Backup { cmd } => backup::run(json, yes, cmd),
        Cmd::Group { cmd } => pkg::group(json, yes, cmd),
        Cmd::Catalog { cmd } => pkg::catalog(json, cmd),
        Cmd::Desktop { cmd } => pkg::desktop(json, yes, cmd),
        Cmd::Config { component, cmd } => sys::config(json, component, cmd),
        Cmd::Profile { cmd } => profile::run(json, yes, cmd),
        Cmd::Privacy { cmd } => privacy::run(json, cmd),
        Cmd::Secureboot { cmd } => secureboot::run(json, yes, cmd),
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
    rot_sys::signal::default_sigpipe();
    rot_core::cli::finish("rot", run(Cli::parse()))
}
