mod app;
mod askpass;
mod cli;
mod clip;
mod config;
mod dialogs;
mod gen_dialog;

use std::process::ExitCode;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-secrets [--page vault|keyring|keys] [VAULT.kdbx]

Keep passwords in a KeePass vault, browse your Secret Service keyrings, and
manage SSH and OpenPGP keys. With a subcommand, rot-secrets works from the
terminal instead; see rot-secrets --help after the first argument.

  --page PAGE     Open this page: vault, keyring or keys.
  VAULT.kdbx      Open this vault.
  --version       Show the version.
  -h, --help      Show this help.

Keys: Ctrl+N new item, Enter copy password, Ctrl+E edit, Ctrl+T copy one-time
code, Ctrl+U open website, Ctrl+L lock, Ctrl+1, Ctrl+2 and Ctrl+3 pages,
Ctrl+Q quit.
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
    let mut args = argv.text().into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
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
    match run(page, vault, argv.preferences) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-secrets: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    page: Option<String>,
    vault: Option<std::path::PathBuf>,
    preferences: Option<Option<String>>,
) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, mut loaded, component| {
        if let Some(p) = page {
            loaded.value.view.start_page = p;
        }
        (
            WindowSpec::toplevel("Secrets", "org.rot.Secrets", 1100, 700),
            app::Secrets::build(ui, loaded, component, preferences, vault),
        )
    })?;
    Ok(())
}
