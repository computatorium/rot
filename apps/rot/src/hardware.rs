use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use rot_core::{charge, fingerprint, helper};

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

pub fn battery(cmd: BatteryCmd) -> Result<()> {
    let BatteryCmd::Limit { percent } = cmd;
    match percent {
        None => match charge::current() {
            Some(now) => println!("The battery charges up to {now}%."),
            None => println!("This computer's battery does not support a charge limit."),
        },
        Some(p) => {
            charge::request(p).map_err(|e| anyhow!(e))?;
            println!("The battery will charge up to {p}%.");
        }
    }
    Ok(())
}

pub fn fingerprint(cmd: FingerprintCmd) -> Result<()> {
    let FingerprintCmd::Lock { state } = cmd;
    match state {
        Switch::Status => println!(
            "Fingerprint unlock of the lock screen is {}.",
            if fingerprint::lock_enabled() {
                "on"
            } else {
                "off"
            }
        ),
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
