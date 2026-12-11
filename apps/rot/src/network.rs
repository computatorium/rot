use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::nm::{self, NetState, VpnState};
use serde::Serialize;

#[derive(Subcommand)]
pub enum NetworkCmd {
    #[command(
        about = "Show network devices and connections",
        long_about = "Show every network device with its state, address and connection, and whether Wi-Fi is on. Needs NetworkManager."
    )]
    Status,

    #[command(
        about = "List Wi-Fi networks in range",
        long_about = "List the Wi-Fi networks the adapter sees with signal strength and security; the connected one comes first."
    )]
    Wifi,

    #[command(
        about = "List, connect and disconnect VPNs",
        long_about = "Manage the VPN and WireGuard connections NetworkManager knows. Without a subcommand they are listed."
    )]
    Vpn {
        #[command(subcommand)]
        cmd: Option<VpnCmd>,
    },
}

#[derive(Subcommand)]
pub enum VpnCmd {
    #[command(about = "List the VPN connections")]
    List,

    #[command(about = "Connect a VPN")]
    Up {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },

    #[command(about = "Disconnect a VPN")]
    Down {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },
}

impl NetworkCmd {
    pub fn reports(&self) -> bool {
        match self {
            NetworkCmd::Status | NetworkCmd::Wifi => true,
            NetworkCmd::Vpn { cmd } => cmd.as_ref().is_none_or(|c| matches!(c, VpnCmd::List)),
        }
    }
}

fn state() -> Result<NetState> {
    block_on_bus(true, async |c| nm::read(c).await.map_err(|e| e.to_string())).map_err(|e| {
        anyhow!("{e}; NetworkManager must be running (`systemctl start NetworkManager`)")
    })
}

#[derive(Serialize)]
struct Device {
    interface: String,
    kind: &'static str,
    state: &'static str,
    address: Option<String>,
    connection: Option<String>,
}

#[derive(Serialize)]
struct Status {
    wifi: bool,
    airplane: bool,
    devices: Vec<Device>,
}

#[derive(Serialize)]
struct Network {
    ssid: String,
    signal: u8,
    security: &'static str,
    connected: bool,
    saved: bool,
}

#[derive(Serialize)]
struct Vpn {
    name: String,
    kind: &'static str,
    state: &'static str,
}

fn vpns(s: &NetState) -> Vec<Vpn> {
    s.vpns
        .iter()
        .map(|v| Vpn {
            name: v.name.clone(),
            kind: v.kind(),
            state: match v.state {
                VpnState::On => "connected",
                VpnState::Connecting => "connecting",
                VpnState::Off => "off",
            },
        })
        .collect()
}

fn vpn_uuid(s: &NetState, name: &str) -> Result<String> {
    match s.vpns.iter().find(|v| v.name == name) {
        Some(v) => Ok(v.uuid.clone()),
        None => {
            let names: Vec<&str> = s.vpns.iter().map(|v| v.name.as_str()).collect();
            usage!("no VPN named {name:?}; known: {}", names.join(", "))
        }
    }
}

pub fn run(json: bool, cmd: NetworkCmd) -> Result<()> {
    let s = state()?;
    match cmd {
        NetworkCmd::Status => {
            let out = Status {
                wifi: s.wifi_enabled,
                airplane: s.airplane(),
                devices: s
                    .devices
                    .iter()
                    .map(|d| Device {
                        interface: d.iface.clone(),
                        kind: d.kind.label(),
                        state: d.state.label(),
                        address: d.ip4.clone(),
                        connection: d.connection.clone(),
                    })
                    .collect(),
            };
            emit(json, &out, |o| {
                println!(
                    "Wi-Fi is {}{}.",
                    if o.wifi { "on" } else { "off" },
                    if o.airplane { " (airplane mode)" } else { "" }
                );
                let mut t = fmt::Table::new(&["Device", "Kind", "State", "Address", "Connection"]);
                for d in &o.devices {
                    t.row([
                        d.interface.clone(),
                        d.kind.to_string(),
                        d.state.to_string(),
                        d.address.clone().unwrap_or_default(),
                        d.connection.clone().unwrap_or_default(),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        NetworkCmd::Wifi => {
            let rows: Vec<Network> = s
                .aps
                .iter()
                .map(|a| Network {
                    ssid: a.ssid.clone(),
                    signal: a.strength,
                    security: a.security.label(),
                    connected: a.active,
                    saved: a.known,
                })
                .collect();
            emit(json, &rows, |rows| {
                let mut t = fmt::Table::new(&["", "Network", "Signal", "Security", "Saved"]);
                for r in rows {
                    t.row([
                        if r.connected { "*" } else { "" }.to_string(),
                        r.ssid.clone(),
                        format!("{}%", r.signal),
                        r.security.to_string(),
                        if r.saved { "yes" } else { "" }.to_string(),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        NetworkCmd::Vpn {
            cmd: None | Some(VpnCmd::List),
        } => emit(json, &vpns(&s), |rows| {
            let mut t = fmt::Table::new(&["Name", "Kind", "State"]);
            for r in rows {
                t.row([r.name.clone(), r.kind.to_string(), r.state.to_string()]);
            }
            crate::ui::print_table(&t);
        }),
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Up { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            block_on_bus(true, async |c| nm::vpn_connect(c, &uuid).await).map_err(|e| anyhow!(e))
        }
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Down { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            block_on_bus(true, async |c| nm::vpn_disconnect(c, &uuid).await).map_err(|e| anyhow!(e))
        }
    }
}
