#![forbid(unsafe_code)]
mod app;
mod askpass;
mod cli;
mod clip;
mod cmd;
mod config;
mod dialogs;
mod gen_dialog;
mod resident;
mod service;
mod worker;

use std::process::ExitCode;

use anyhow::Result;
use rot_ui::standard;

use crate::resident::{Resident, Show};

pub const USAGE: &str = "\
Usage: rot-secrets [--page vault|keyring|keys] [VAULT.kdbx]
       rot-secrets --background

Keep passwords in a KeePass vault, browse your Secret Service keyrings, and
manage SSH and OpenPGP keys. One rot-secrets runs per session: it serves the
unlocked vault to apps as the Secret Service, the SSH agent and the browser
extension, and opens its window on demand. With a subcommand, rot-secrets works
from the terminal instead; see rot-secrets --help after the first argument.

  --page PAGE     Open this page: vault, keyring or keys.
  VAULT.kdbx      Open this vault.
  --background    Start serving without opening the window.
  --version       Show the version.
  -h, --help      Show this help.

Configuration: ~/.config/rot/secrets.toml (see rot-secrets --preferences).";

fn main() -> ExitCode {
    rot_sys::secret::harden_process();
    if askpass::requested() {
        return askpass::run();
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if cli::is_cli(args.first().map(std::ffi::OsString::as_os_str)) {
        rot_sys::signal::default_sigpipe();
        return cli::run(args);
    }
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut page: Option<String> = None;
    let mut vault: Option<std::path::PathBuf> = None;
    let mut background = false;
    let mut args = argv.text().into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--background" => background = true,
            "--page" => match args.next() {
                Some(p) if p == "vault" || p == "keyring" || p == "keys" => page = Some(p),
                _ => {
                    eprintln!("rot-secrets: --page needs vault, keyring or keys\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            other if !other.starts_with('-') && vault.is_none() => {
                vault = Some(std::path::PathBuf::from(other));
            }
            other => {
                eprintln!("rot-secrets: unknown argument {other:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let show = Show {
        page,
        vault,
        preferences: argv.preferences,
    };
    let first = if background {
        if resident::running() {
            return ExitCode::SUCCESS;
        }
        None
    } else {
        if resident::forward(&show) {
            return ExitCode::SUCCESS;
        }
        Some(show)
    };
    match run(first) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-secrets: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(first: Option<Show>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let boot = tokens.clone();
    rot_ui::run_multi(
        "Secrets",
        "org.rot.Secrets",
        &tokens,
        read,
        move |loaded, component| Resident::new(loaded, component, boot, first),
    )
}
