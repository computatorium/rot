mod app;
mod config;
mod journal;
mod proc;
mod procview;
mod res;
mod telemetry;
mod units;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-monitor [TAB] [--preferences [KEY]]

Processes, resources, systemd services and the journal.

  TAB             Open this tab: processes, resources, services, logs.
  --preferences [KEY]  Open the preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

Keys: Ctrl+1..4 tabs, Ctrl+F filter, Ctrl+C copy, F5 refresh, Ctrl+Q quit
(rebindable in monitor.toml [keys]; see /usr/share/rot/monitor.toml).";

fn main() {
    let mut tab = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    for a in argv.text() {
        match a.as_str() {
            "-V" | "--version" => {
                println!("rot-monitor {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            t if config::TABS.contains(&t) && tab.is_none() => tab = Some(t.to_string()),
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
            WindowSpec::toplevel("Monitor", "org.rot.Monitor", 1000, 640),
            app::Monitor::build(ui, loaded, component, tab, preferences),
        )
    })?;
    Ok(())
}
