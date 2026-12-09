//! Rot Clock: world clocks, alarms, timers and a stopwatch.
//!
//! Alarms and timers fire with the window closed, through systemd user
//! units (`rot-clock --ring`, see `units.rs` and `ring.rs`); there is no
//! resident daemon. Preferences live in `clock.toml`; places, alarms and
//! timers are state in `~/.local/state/rot/clock/state.toml`.

mod app;
mod config;
mod moment;
mod pages;
mod prefs;
mod recur;
mod ring;
mod state;
mod stopwatch;
mod units;
mod zones;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-clock [PAGE]
       rot-clock --ring alarm|timer ID

World clocks, alarms, timers and a stopwatch.

  PAGE            Open this page: world, alarms, timers, stopwatch.
  --ring KIND ID  Ring an alarm or timer (what its systemd unit runs).
  -h, --help      Show this help.

Keys: Ctrl+1..4 pages, Ctrl+N new, Delete remove, Space start or stop,
L lap, Ctrl+R reset, Ctrl+E turn an alarm on or off, Alt+Up and Alt+Down
reorder places, Ctrl+, preferences, Ctrl+Q quit (rebindable in clock.toml
[keys]; see /usr/share/rot/clock.toml).

Alarms are user timers: ~/.config/systemd/user/rot-alarm-*. Clock owns and
removes them when an alarm is deleted.";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    Window(Option<String>),
    Ring(ring::Kind, String),
    Help,
}

fn parse(args: &[String]) -> Result<Request, String> {
    match args {
        [] => Ok(Request::Window(None)),
        [a] if a == "-h" || a == "--help" => Ok(Request::Help),
        [p] if config::PAGES.contains(&p.as_str()) => Ok(Request::Window(Some(p.clone()))),
        [r, kind, id] if r == "--ring" => ring::Kind::parse(kind)
            .map(|k| Request::Ring(k, id.clone()))
            .ok_or_else(|| format!("{kind:?} is neither alarm nor timer")),
        [o, ..] => Err(format!("unknown argument {o:?}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match parse(&args) {
        Ok(Request::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(Request::Window(page)) => run(page),
        Ok(Request::Ring(kind, id)) => ring::run(kind, &id),
        Err(e) => {
            eprintln!("rot-clock: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("rot-clock: {e:#}");
        std::process::exit(1);
    }
}

fn run(page: Option<String>) -> Result<()> {
    // An invalid clock.toml: start with the defaults and say why in the
    // status bar.
    let (mut cfg, problem) = rot_ui::load_config(config::load, None);
    if let Some(p) = page {
        cfg.clock.page = p;
    }
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let mut ui = Ui::new(&tokens);
    let app = app::Clock::build(&mut ui, cfg, problem);
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Clock", "org.rot.Clock", 800, 560),
        ui,
        app,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_command_line_is_a_page_or_a_ring() {
        assert_eq!(parse(&args(&[])), Ok(Request::Window(None)));
        assert_eq!(
            parse(&args(&["alarms"])),
            Ok(Request::Window(Some("alarms".into())))
        );
        assert_eq!(
            parse(&args(&["--ring", "timer", "0a"])),
            Ok(Request::Ring(ring::Kind::Timer, "0a".into()))
        );
        assert_eq!(parse(&args(&["--help"])), Ok(Request::Help));
        assert!(parse(&args(&["--ring", "snooze", "0a"])).is_err());
        assert!(parse(&args(&["--ring", "alarm"])).is_err());
        assert!(parse(&args(&["clocks"])).is_err());
    }
}
