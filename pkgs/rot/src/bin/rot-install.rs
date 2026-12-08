//! `rot-install`: the Rot installer.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use rot::install::{self, Options};

/// Install Rot on this computer.
///
/// A keyboard-driven installer: it detects the hardware, asks for your
/// choices, shows the exact plan (devices, partitions, commands,
/// downloads) and writes nothing until you confirm.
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
        log: args.log,
        dry_run: args.dry_run,
    };
    match install::run(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-install: {e:#}");
            ExitCode::FAILURE
        }
    }
}
