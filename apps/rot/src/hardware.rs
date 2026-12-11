use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use rot_core::cli::emit;
use rot_core::{charge, fingerprint, helper};
use serde::Serialize;

#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    On,
    Off,
    Status,
}

#[derive(Subcommand)]
pub enum BatteryCmd {
    #[command(
        about = "Show or set the charge limit",
        long_about = "Show how far the battery charges, or stop charging at PERCENT (20 to 100) to make the battery last longer. The limit is machine-wide, is kept in /etc/rot/charge-limit and is applied at every boot. Needs a laptop whose firmware supports it and administrator authorization.",
        after_help = "Examples:\n  rot battery limit\n  rot battery limit 80\n  rot battery limit 100"
    )]
    Limit { percent: Option<u8> },
}

#[derive(Subcommand)]
pub enum FingerprintCmd {
    #[command(
        about = "Unlock the lock screen with a fingerprint",
        long_about = "Let the lock screen (swaylock) accept an enrolled finger after you press Enter on an empty password. Needs fprintd and administrator authorization. Enroll fingers with `fprintd-enroll`.",
        after_help = "Examples:\n  rot fingerprint lock on\n  rot fingerprint lock status"
    )]
    Lock {
        #[arg(value_enum)]
        state: Switch,
    },
}

#[derive(Serialize)]
struct Limit {
    limit: Option<u8>,
}

impl BatteryCmd {
    pub fn reports(&self) -> bool {
        matches!(self, BatteryCmd::Limit { percent: None })
    }
}

impl FingerprintCmd {
    pub fn reports(&self) -> bool {
        matches!(
            self,
            FingerprintCmd::Lock {
                state: Switch::Status
            }
        )
    }
}

pub fn battery(json: bool, cmd: BatteryCmd) -> Result<()> {
    let BatteryCmd::Limit { percent } = cmd;
    match percent {
        None => emit(
            json,
            &Limit {
                limit: charge::current(),
            },
            |l| match l.limit {
                Some(now) => println!("The battery charges up to {now}%."),
                None => println!("This computer's battery does not support a charge limit."),
            },
        )?,
        Some(p) => {
            charge::request(p).map_err(|e| anyhow!(e))?;
            println!("The battery will charge up to {p}%.");
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Lock {
    enabled: bool,
}

pub fn fingerprint(json: bool, cmd: FingerprintCmd) -> Result<()> {
    let FingerprintCmd::Lock { state } = cmd;
    match state {
        Switch::Status => emit(
            json,
            &Lock {
                enabled: fingerprint::lock_enabled(),
            },
            |l| {
                println!(
                    "Fingerprint unlock of the lock screen is {}.",
                    if l.enabled { "on" } else { "off" }
                )
            },
        )?,
        Switch::On | Switch::Off => {
            let verb = if matches!(state, Switch::On) {
                "enable"
            } else {
                "disable"
            };
            helper::run(&["fingerprint-lock", verb], None).map_err(|e| anyhow!(e))?;
        }
    }
    Ok(())
}
