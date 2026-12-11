use anyhow::{Result, anyhow};
use clap::{Subcommand, ValueEnum};
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::bluez::{self, BtDevice, BtState};
use serde::Serialize;

#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum BluetoothCmd {
    #[command(
        about = "Show the adapter and its devices",
        long_about = "Show whether Bluetooth is on and list the known devices with their state and battery. Needs bluez."
    )]
    Status,

    #[command(about = "Turn Bluetooth on or off")]
    Power {
        #[arg(value_enum)]
        state: Switch,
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
        #[arg(long, help = "Stop trusting it")]
        revoke: bool,
    },

    #[command(about = "Forget a device")]
    Forget {
        #[arg(help = "Device name or address")]
        device: String,
    },
}

impl BluetoothCmd {
    pub fn reports(&self) -> bool {
        matches!(self, BluetoothCmd::Status)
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
        BluetoothCmd::Power { state } => {
            let path = need()?;
            done(block_on_bus(true, async |c| {
                bluez::set_power(c, &path, matches!(state, Switch::On)).await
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
        BluetoothCmd::Trust { device, revoke } => {
            let path = find(&s, &device)?.path.clone();
            done(block_on_bus(true, async |c| {
                bluez::set_trusted(c, &path, !revoke).await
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
