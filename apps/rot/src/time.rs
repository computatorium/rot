use crate::ui::Switch;
use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::fmt;
use rot_desktop::datetime;

#[derive(Subcommand)]
pub enum TimeCmd {
    #[command(
        about = "Show the time, time zone and clock synchronisation",
        long_about = "Show the local time, the time zone and whether the clock is kept right over the network."
    )]
    Status,

    #[command(about = "List the time zone names")]
    Zones,

    #[command(
        about = "Show or choose the time zone",
        long_about = "Without a name, show the time zone. With a name (see `rot time zones`), set it; that asks for administrator authorization.",
        after_help = "Example:\n  rot time zone Europe/Berlin"
    )]
    Zone {
        #[arg(help = "Zone name such as Europe/Berlin; omit to show the current one")]
        name: Option<String>,
    },

    #[command(
        about = "Show or change automatic time",
        long_about = "Without an argument, show whether the clock is kept right by a network time service. With on or off, turn that on or off."
    )]
    Auto {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },
}

impl TimeCmd {
    pub fn reports(&self) -> bool {
        match self {
            TimeCmd::Status | TimeCmd::Zones => true,
            TimeCmd::Zone { name } => name.is_none(),
            TimeCmd::Auto { state } => state.is_none(),
        }
    }
}

pub fn run(json: bool, cmd: TimeCmd) -> Result<()> {
    let set = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        TimeCmd::Status => {
            let s = datetime::state().map_err(|e| anyhow!(e))?;
            emit(json, &s, |s| {
                let yes = |b: bool| if b { "yes" } else { "no" };
                print!(
                    "{}",
                    fmt::kv(&[
                        ("Local time", s.local.clone()),
                        ("Time zone", s.timezone.clone()),
                        ("Automatic", yes(s.ntp).to_string()),
                        ("Synchronised", yes(s.synchronized).to_string()),
                    ])
                );
            })
        }
        TimeCmd::Zones => {
            let z = datetime::zones().map_err(|e| anyhow!(e))?;
            emit(json, &z, |z| z.iter().for_each(|n| println!("{n}")))
        }
        TimeCmd::Zone { name: Some(name) } => set(datetime::set_timezone(&name)),
        TimeCmd::Zone { name: None } => {
            let s = datetime::state().map_err(|e| anyhow!(e))?;
            emit(json, &s.timezone, |z| println!("{z}"))
        }
        TimeCmd::Auto { state: Some(state) } => set(datetime::set_ntp(state.on())),
        TimeCmd::Auto { state: None } => {
            let s = datetime::state().map_err(|e| anyhow!(e))?;
            emit(json, &s.ntp, |on| {
                println!("{}", if *on { "on" } else { "off" })
            })
        }
    }
}
