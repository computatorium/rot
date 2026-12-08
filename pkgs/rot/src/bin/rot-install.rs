//! `rot-install`: the Rot installer.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use rot::install::{self, Options, Outcome, RunMode};

/// Install Rot on this computer.
///
/// A keyboard-driven installer: it detects the hardware, asks for your
/// choices, shows the exact plan (devices, partitions, commands,
/// downloads) and writes nothing until you confirm.
///
/// Exit status: 0 when Rot was installed (or, with --firstboot, configured),
/// 2 when you left before anything was written, 1 on an error.
#[derive(Parser, Debug)]
#[command(name = "rot-install", version, about, long_about)]
struct Args {
    /// Plain interface: ASCII borders and no colour (also chosen for
    /// TERM=dumb or when NO_COLOR is set).
    #[arg(long)]
    plain: bool,

    /// Catalog of desktops, groups, themes and machines.
    #[arg(long, value_name = "PATH", default_value = install::catalog::CATALOG_JSON)]
    catalog: PathBuf,

    /// Palettes and accent colours offered on the appearance page.
    #[arg(long, value_name = "PATH", default_value = install::palettes::PALETTES_JSON)]
    palettes: PathBuf,

    /// Install next to the running Linux system, from the installer image's tools
    /// (started by the Rot install command): free space or a shrunk partition, the
    /// existing EFI system partition shared. Runs as root.
    #[arg(long, conflicts_with = "firstboot")]
    in_place: bool,

    /// First start of a preinstalled system: ask for the user and settings,
    /// write /etc/nixos and switch to it. No storage changes. Runs as root.
    #[arg(long)]
    firstboot: bool,

    /// Installation log (created with mode 0600).
    #[arg(
        long,
        value_name = "PATH",
        default_value = "/tmp/rot-install/install.log"
    )]
    log: PathBuf,

    /// Prepare and show the complete plan, then stop before writing anything.
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let opts = Options {
        plain: args.plain,
        catalog: args.catalog,
        palettes: args.palettes,
        log: args.log,
        dry_run: args.dry_run,
        run_mode: if args.in_place {
            RunMode::InPlace
        } else if args.firstboot {
            RunMode::FirstBoot
        } else {
            RunMode::Live
        },
    };
    match install::run(opts) {
        Ok(Outcome::Done) => ExitCode::SUCCESS,
        Ok(Outcome::Quit) => ExitCode::from(2),
        Err(e) => {
            eprintln!("rot-install: {e:#}");
            ExitCode::FAILURE
        }
    }
}
