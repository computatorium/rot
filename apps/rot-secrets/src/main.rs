mod app;
mod askpass;
mod cli;
mod clip;
mod config;
mod dialogs;
mod gen_dialog;
mod import;
mod kdbx;
mod keypage;
mod keys;
mod model;
mod service;

use std::process::ExitCode;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-secrets [--page passwords|keys]

Browse and edit passwords in your Secret Service keyrings (gnome-keyring or
KeePassXC), generate passwords, and manage SSH and OpenPGP keys.

  --page PAGE     Open this page: passwords or keys.
  --version       Show the version.
  -h, --help      Show this help.

Keys: Ctrl+N new item, Ctrl+Shift+C copy secret, Ctrl+L lock all, Ctrl+1 and
Ctrl+2 pages, Ctrl+Q quit.
Configuration: ~/.config/rot/secrets.toml (see rot-secrets --preferences).";

fn main() -> ExitCode {
    rot_sys::secret::harden_process();
    if askpass::requested() {
        return askpass::run();
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if cli::is_cli(args.first().map(std::ffi::OsString::as_os_str)) {
        return cli::run(args);
    }
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut page: Option<String> = None;
    let mut args = argv.text().into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--page" => match args.next() {
                Some(p) if p == "passwords" || p == "keys" => page = Some(p),
                _ => {
                    eprintln!("rot-secrets: --page needs passwords or keys\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("rot-secrets: unknown argument {other:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    match run(page, argv.preferences) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-secrets: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(page: Option<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, mut loaded, component| {
        if let Some(p) = page {
            loaded.value.secrets.page = p;
        }
        (
            WindowSpec::toplevel("Secrets", "org.rot.Secrets", 1100, 700),
            app::Secrets::build(ui, loaded, component, preferences),
        )
    })?;
    Ok(())
}
