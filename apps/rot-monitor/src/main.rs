#![forbid(unsafe_code)]
mod app;
mod cmd;
mod config;
mod journal;
mod proc;
mod procview;
mod res;
mod telemetry;
mod units;

use anyhow::Result;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-monitor [TAB] [--preferences [KEY]]

Processes, resources, systemd services and the journal.

  TAB             Open this tab: processes, resources, services, logs.
  --preferences [KEY]  Open the preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.";

fn main() {
    let mut tab = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    for a in argv.text() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            t if config::Tab::parse(t).is_some() && tab.is_none() => tab = Some(t.to_string()),
            o => {
                eprintln!("rot-monitor: unknown argument {o:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(tab, argv.preferences) {
        eprintln!("rot-monitor: {e:#}");
        std::process::exit(1);
    }
}

fn run(tab: Option<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Monitor", "org.rot.Monitor", WindowSize::Standard),
            app::Monitor::build(ui, loaded, component, tab, preferences),
        )
    })?;
    Ok(())
}
