//! Rot Monitor: processes, resources, systemd services and the journal.
//!
//! Application preferences live in `monitor.toml` (see "Settings
//! placement" in docs/ARCHITECTURE.md); nothing here changes the system
//! except what the user asks for: signals to their own processes and
//! systemd unit actions (polkit decides).

mod app;
mod config;
mod fmt;
mod journal;
mod meter;
mod proc;
mod procview;
mod res;
mod telemetry;
mod units;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

const USAGE: &str = "\
Usage: rot-monitor [TAB]

Processes, resources, systemd services and the journal.

  TAB             Open this tab: processes, resources, services, logs.
  -h, --help      Show this help.

Keys: Ctrl+1..4 tabs, Ctrl+F filter, Ctrl+C copy, F5 refresh, Ctrl+Q quit
(rebindable in monitor.toml).";

fn main() {
    let mut tab = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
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
    if let Err(e) = run(tab) {
        eprintln!("rot-monitor: {e:#}");
        std::process::exit(1);
    }
}

fn run(tab: Option<String>) -> Result<()> {
    let mut cfg = config::load()?;
    if let Some(t) = tab {
        cfg.monitor.tab = t;
    }
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let mut ui = Ui::new(&tokens);
    let app = app::Monitor::build(&mut ui, cfg);
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Monitor", "org.rot.Monitor", 1000, 640),
        ui,
        app,
    )?;
    Ok(())
}
