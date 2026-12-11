use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::power::{self, Overview, profile_label};

#[derive(Subcommand)]
pub enum PowerCmd {
    #[command(
        about = "Show the power profile and the battery",
        long_about = "Show the active power profile, the profiles this computer offers and the state of the battery. `rot battery limit` sets how far the battery charges."
    )]
    Status,

    #[command(
        about = "Show or choose the power profile",
        long_about = "Without NAME show the active profile; with NAME switch to it. Needs power-profiles-daemon.",
        after_help = "Examples:\n  rot power profile\n  rot power profile power-saver"
    )]
    Profile {
        #[arg(help = "performance, balanced or power-saver")]
        name: Option<String>,
    },
}

impl PowerCmd {
    pub fn reports(&self) -> bool {
        matches!(self, PowerCmd::Status | PowerCmd::Profile { name: None })
    }
}

fn overview() -> Result<Overview> {
    power::overview().map_err(|e| anyhow!("{e}"))
}

fn profiles() -> Result<power::Profiles> {
    let o = overview()?;
    o.profiles.ok_or_else(|| {
        anyhow!(
            "{}; install and start power-profiles-daemon",
            o.profiles_error
                .unwrap_or_else(|| "no power profiles".into())
        )
    })
}

pub fn run(json: bool, cmd: PowerCmd) -> Result<()> {
    match cmd {
        PowerCmd::Status => emit(json, &overview()?, |o| {
            let mut facts: Vec<(&str, String)> = Vec::new();
            match (&o.profiles, &o.profiles_error) {
                (Some(p), _) => {
                    facts.push(("Profile", profile_label(&p.active)));
                    if let Some(why) = &p.degraded {
                        facts.push(("Performance limited", why.clone()));
                    }
                    let all: Vec<String> = p.available.iter().map(|n| profile_label(n)).collect();
                    facts.push(("Available", all.join(", ")));
                }
                (None, e) => facts.push((
                    "Profile",
                    e.clone().unwrap_or_else(|| "not available".to_string()),
                )),
            }
            facts.push((
                "Battery",
                o.battery
                    .as_ref()
                    .map_or_else(|| "none".to_string(), |b| b.text.clone()),
            ));
            print!("{}", fmt::kv(&facts));
        }),
        PowerCmd::Profile { name: None } => {
            let p = profiles()?;
            emit(json, &p, |p| println!("{}", p.active))
        }
        PowerCmd::Profile { name: Some(name) } => {
            let p = profiles()?;
            if !p.available.contains(&name) {
                usage!(
                    "no power profile {name:?}; this computer offers {}",
                    p.available.join(", ")
                );
            }
            power::set_profile_now(&name).map_err(|e| anyhow!(e))
        }
    }
}
