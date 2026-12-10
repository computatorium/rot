use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use rot_core::care::{self, Alert, Open, SmartEvent, State};
use rot_desktop::notify::{self, Notification, Urgency};

const APP: &str = "System";
const OPEN: &str = "open";
const WAIT: Duration = Duration::from_secs(600);

#[derive(Subcommand)]
pub enum CareCmd {
    #[command(hide = true)]
    Smart {
        #[arg(hide = true, num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
        smartd_arguments: Vec<String>,
    },
}

pub fn run(cmd: Option<CareCmd>) -> Result<()> {
    match cmd {
        Some(CareCmd::Smart { .. }) => smart(),
        None => check(),
    }
}

fn smart() -> Result<()> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    care::record_smart(SmartEvent {
        device: var("SMARTD_DEVICE"),
        message: var("SMARTD_MESSAGE"),
        at: rot_core::fmt::now(),
    })
}

fn program(open: Open) -> &'static [&'static str] {
    match open {
        Open::Software => &["rot-software", "updates"],
        Open::Files => &["rot-explorer"],
        Open::Backup => &["rot-settings", "backup"],
    }
}

fn present(a: &Alert) {
    let mut n = Notification::new(APP, &a.summary)
        .body(&a.body)
        .icon(a.icon)
        .urgency(if a.critical {
            Urgency::Critical
        } else {
            Urgency::Normal
        });
    if let Some((_, label)) = a.open {
        n = n.action(OPEN, label);
    }
    let answer = match notify::show_and_wait(&n, WAIT) {
        Ok((_, answer)) => answer,
        Err(e) => {
            eprintln!("rot care: {e:#}");
            return;
        }
    };
    if let (Some(OPEN), Some((open, _))) = (answer.as_deref(), a.open) {
        let argv: Vec<String> = program(open).iter().map(|s| (*s).to_owned()).collect();
        if let Err(e) = rot_desktop::launch::launch(&argv, None) {
            eprintln!("rot care: {e:#}");
        }
    }
}

fn check() -> Result<()> {
    let cfg = rot_core::appearance::load_config()
        .map(|c| c.care)
        .unwrap_or_else(|e| {
            eprintln!("rot care: {e:#}; using the defaults");
            care::CareConfig::default()
        });
    let now = rot_core::fmt::now();
    let alerts = care::collect(&cfg, now);
    let path = State::path()?;
    let mut state = State::load(&path);
    let due = state.due(&alerts, now);
    state.save(&path)?;
    std::thread::scope(|s| {
        for a in due {
            s.spawn(move || present(a));
        }
    });
    Ok(())
}
