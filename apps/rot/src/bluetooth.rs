use crate::ui::Switch;
use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::bluez::{self, BtDevice, BtState};
use serde::Serialize;

#[derive(Subcommand)]
pub enum BluetoothCmd {
    #[command(
        about = "Show the adapter and its devices",
        long_about = "Show whether Bluetooth is on and list the known devices with their state and battery. Needs bluez."
    )]
    Status,

    #[command(
        about = "Show or change whether Bluetooth is on",
        long_about = "Without an argument, show whether the adapter is on. With on or off, switch it."
    )]
    Power {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },

    #[command(
        about = "Show or change whether other devices can find this computer",
        long_about = "Without an argument, show whether the adapter is visible to other devices. With on or off, change it."
    )]
    Discoverable {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },

    #[command(
        about = "Connect a paired device",
        long_about = "Connect a paired device by name or address (see `rot bluetooth status`). Pair new devices in Settings, which can show the confirmation code."
    )]
    Connect {
        #[arg(help = "Device name or address")]
        device: String,
    },

    #[command(about = "Disconnect a device")]
    Disconnect {
        #[arg(help = "Device name or address")]
        device: String,
    },

    #[command(about = "Trust a device so it may reconnect by itself")]
    Trust {
        #[arg(help = "Device name or address")]
        device: String,
    },

    #[command(about = "Stop trusting a device")]
    Untrust {
        #[arg(help = "Device name or address")]
        device: String,
    },

    #[command(about = "Forget a device")]
    Forget {
        #[arg(help = "Device name or address")]
        device: String,
    },
}

impl BluetoothCmd {
    pub fn reports(&self) -> bool {
        match self {
            BluetoothCmd::Status => true,
            BluetoothCmd::Power { state } | BluetoothCmd::Discoverable { state } => state.is_none(),
            _ => false,
        }
    }
}

#[derive(Serialize)]
struct Device {
    name: String,
    address: String,
    kind: &'static str,
    paired: bool,
    connected: bool,
    trusted: bool,
    battery: Option<u8>,
}

#[derive(Serialize)]
struct Status {
    adapter: Option<String>,
    powered: bool,
    devices: Vec<Device>,
}

fn state() -> Result<BtState> {
    block_on_bus(true, bluez::read)
        .map_err(|e| anyhow!("{e}; bluetoothd must be running (`systemctl start bluetooth`)"))
}

fn find<'a>(state: &'a BtState, query: &str) -> Result<&'a BtDevice> {
    let q = query.to_lowercase();
    let hit = state
        .devices
        .iter()
        .find(|d| d.address.to_lowercase() == q || d.name.to_lowercase() == q);
    match hit {
        Some(d) => Ok(d),
        None => {
            let names: Vec<&str> = state.devices.iter().map(|d| d.name.as_str()).collect();
            usage!("no Bluetooth device {query:?}; known: {}", names.join(", "))
        }
    }
}

pub fn run(json: bool, cmd: BluetoothCmd) -> Result<()> {
    let s = state()?;
    let adapter = s.adapter.as_ref().map(|a| a.path.clone());
    let need = || {
        adapter
            .clone()
            .ok_or_else(|| anyhow!("this computer has no Bluetooth adapter"))
    };
    let done = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        BluetoothCmd::Status => {
            let out = Status {
                adapter: s.adapter.as_ref().map(|a| a.name.clone()),
                powered: s.adapter.as_ref().is_some_and(|a| a.powered),
                devices: s
                    .devices
                    .iter()
                    .map(|d| Device {
                        name: d.name.clone(),
                        address: d.address.clone(),
                        kind: d.category(),
                        paired: d.paired,
                        connected: d.connected,
                        trusted: d.trusted,
                        battery: d.battery,
                    })
                    .collect(),
            };
            emit(json, &out, |o| {
                match &o.adapter {
                    Some(a) => println!("{a}: {}.", if o.powered { "on" } else { "off" }),
                    None => println!("No Bluetooth adapter."),
                }
                let mut t = fmt::Table::new(&["Device", "Address", "Kind", "State", "Battery"]);
                for d in &o.devices {
                    let state = if d.connected {
                        "connected"
                    } else if d.paired {
                        "paired"
                    } else {
                        "seen"
                    };
                    t.row([
                        d.name.clone(),
                        d.address.clone(),
                        d.kind.to_string(),
                        state.to_string(),
                        d.battery.map_or_else(String::new, |b| format!("{b}%")),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        BluetoothCmd::Power { state: None } => {
            let on = s.adapter.as_ref().is_some_and(|a| a.powered);
            need()?;
            emit(json, &on, |on| {
                println!("{}", if *on { "on" } else { "off" })
            })
        }
        BluetoothCmd::Power { state: Some(state) } => {
            let path = need()?;
            done(block_on_bus(true, async |c| {
                bluez::set_power(c, &path, state.on()).await
            }))
        }
        BluetoothCmd::Discoverable { state: None } => {
            let on = s.adapter.as_ref().is_some_and(|a| a.discoverable);
            need()?;
            emit(json, &on, |on| {
                println!("{}", if *on { "on" } else { "off" })
            })
        }
        BluetoothCmd::Discoverable { state: Some(state) } => {
            let path = need()?;
            done(block_on_bus(true, async |c| {
                bluez::set_discoverable(c, &path, state.on()).await
            }))
        }
        BluetoothCmd::Connect { device } => {
            let path = find(&s, &device)?.path.clone();
            done(block_on_bus(true, async |c| bluez::connect(c, &path).await))
        }
        BluetoothCmd::Disconnect { device } => {
            let path = find(&s, &device)?.path.clone();
            done(block_on_bus(true, async |c| {
                bluez::disconnect(c, &path).await
            }))
        }
        BluetoothCmd::Trust { device } => {
            let path = find(&s, &device)?.path.clone();
            done(block_on_bus(true, async |c| {
                bluez::set_trusted(c, &path, true).await
            }))
        }
        BluetoothCmd::Untrust { device } => {
            let path = find(&s, &device)?.path.clone();
            done(block_on_bus(true, async |c| {
                bluez::set_trusted(c, &path, false).await
            }))
        }
        BluetoothCmd::Forget { device } => {
            let path = find(&s, &device)?.path.clone();
            let adapter = need()?;
            done(block_on_bus(true, async |c| {
                bluez::remove(c, &adapter, &path).await
            }))
        }
    }
}
