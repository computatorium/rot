use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use rot_core::cli::emit;
use rot_core::fmt;
use rot_desktop::datetime;

#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum TimeCmd {
    #[command(
        about = "Show the time, time zone and clock synchronisation",
        long_about = "Show the local time, the time zone and whether the clock is kept right over the network."
    )]
    Show,

    #[command(about = "List the time zone names")]
    Zones,

    #[command(
        about = "Choose the time zone",
        long_about = "Set the time zone by name (see `rot time zones`). Asks for administrator authorization.",
        after_help = "Example:\n  rot time zone Europe/Berlin"
    )]
    Zone {
        #[arg(help = "Zone name such as Europe/Berlin")]
        name: String,
    },

    #[command(
        about = "Turn automatic time on or off",
        long_about = "Keep the clock right with a network time service, or stop doing so."
    )]
    Auto {
        #[arg(value_enum)]
        state: Switch,
    },
}

impl TimeCmd {
    pub fn reports(&self) -> bool {
        matches!(self, TimeCmd::Show | TimeCmd::Zones)
    }
}

pub fn run(json: bool, cmd: TimeCmd) -> Result<()> {
    let set = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        TimeCmd::Show => {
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
        TimeCmd::Zone { name } => set(datetime::set_timezone(&name)),
        TimeCmd::Auto { state } => set(datetime::set_ntp(matches!(state, Switch::On))),
    }
}
