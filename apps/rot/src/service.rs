use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::service::{self, Manager};
use rot_core::{fmt, usage};
use serde::Serialize;

#[derive(Subcommand)]
pub enum ServiceCmd {
    #[command(
        about = "List the services that failed",
        long_about = "List the units systemd reports as failed. `rot logs -u UNIT` shows why."
    )]
    Failed {
        #[arg(long, help = "Your user services instead of the system's")]
        user: bool,
    },

    #[command(about = "Show whether a service is running and starts at boot")]
    Status {
        #[arg(help = "Unit name, e.g. NetworkManager.service")]
        unit: String,
        #[arg(long, help = "A user service")]
        user: bool,
    },

    #[command(
        about = "Start a service now and at every boot",
        long_about = "Enable and start a unit. System units need administrator rights; run with sudo."
    )]
    Enable {
        #[arg(help = "Unit name")]
        unit: String,
        #[arg(long, help = "A user service")]
        user: bool,
    },

    #[command(
        about = "Stop a service now and at every boot",
        long_about = "Disable and stop a unit. System units need administrator rights; run with sudo."
    )]
    Disable {
        #[arg(help = "Unit name")]
        unit: String,
        #[arg(long, help = "A user service")]
        user: bool,
    },

    #[command(about = "Restart a service")]
    Restart {
        #[arg(help = "Unit name")]
        unit: String,
        #[arg(long, help = "A user service")]
        user: bool,
    },
}

impl ServiceCmd {
    pub fn reports(&self) -> bool {
        matches!(self, ServiceCmd::Failed { .. } | ServiceCmd::Status { .. })
    }
}

fn manager(user: bool) -> Manager {
    if user { Manager::User } else { Manager::System }
}

fn privileged(user: bool) -> Result<Manager> {
    if !user && !rot_sys::tools::is_root() {
        usage!(
            "changing a system service needs administrator rights; run it with sudo, or add --user for your own services"
        );
    }
    Ok(manager(user))
}

#[derive(Serialize)]
struct Unit {
    unit: String,
    active: String,
    enabled: String,
}

pub fn run(json: bool, cmd: ServiceCmd) -> Result<()> {
    let set = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        ServiceCmd::Failed { user } => {
            let list = service::failed(manager(user));
            emit(json, &list, |l| {
                if l.is_empty() {
                    println!("No failed services.");
                }
                l.iter().for_each(|u| println!("{u}"));
            })
        }
        ServiceCmd::Status { unit, user } => {
            let m = manager(user);
            let row = Unit {
                active: service::active_state(m, &unit).unwrap_or_else(|| "unknown".into()),
                enabled: service::enabled_state(m, &unit).unwrap_or_else(|| "unknown".into()),
                unit,
            };
            emit(json, &row, |r| {
                print!(
                    "{}",
                    fmt::kv(&[
                        ("Unit", r.unit.clone()),
                        ("Active", r.active.clone()),
                        ("Enabled", r.enabled.clone()),
                    ])
                );
            })
        }
        ServiceCmd::Enable { unit, user } => {
            set(service::set_enabled(privileged(user)?, &unit, true))
        }
        ServiceCmd::Disable { unit, user } => {
            set(service::set_enabled(privileged(user)?, &unit, false))
        }
        ServiceCmd::Restart { unit, user } => set(service::restart(privileged(user)?, &unit)),
    }
}
