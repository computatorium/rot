use crate::ui::Switch;
use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::dns;
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::nm::{self, NetState, VpnState};
use rot_desktop::store::{Layers, Scope, Target};
use serde::Serialize;

#[derive(Subcommand)]
pub enum NetworkCmd {
    #[command(
        about = "Show network devices and connections",
        long_about = "Show every network device with its state, address and connection, and whether Wi-Fi is on. Needs NetworkManager."
    )]
    Status,

    #[command(
        about = "List Wi-Fi networks, switch Wi-Fi, disconnect or forget",
        long_about = "Without a subcommand, list the Wi-Fi networks the adapter sees with signal strength and security; the connected one comes first. `on` and `off` switch the radio, `disconnect` leaves the current network and `forget` deletes a saved one."
    )]
    Wifi {
        #[command(subcommand)]
        cmd: Option<WifiCmd>,
    },

    #[command(
        about = "Show or change airplane mode",
        long_about = "Without an argument, show whether airplane mode (all radios off) is on. With on or off, switch it."
    )]
    Airplane {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },

    #[command(
        name = "dns-over-tls",
        about = "Show or change encrypted DNS lookups",
        long_about = "Without an argument, show the DNS over TLS mode. With one, save it as network.dns_over_tls and apply it at once through rot-helper, which writes a systemd-resolved drop-in and restarts systemd-resolved (administrator authorization). off sends lookups in the clear, opportunistic (the default) encrypts when the server can, strict refuses servers that cannot.",
        after_help = "Examples:\n  rot network dns-over-tls\n  rot network dns-over-tls strict"
    )]
    DnsOverTls {
        #[arg(value_parser = ["off", "opportunistic", "strict"], help = "off, opportunistic or strict; omit to show the current mode")]
        mode: Option<String>,
    },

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
pub enum WifiCmd {
    #[command(about = "List the Wi-Fi networks in range")]
    List,

    #[command(about = "Turn the Wi-Fi radio on")]
    On,

    #[command(about = "Turn the Wi-Fi radio off")]
    Off,

    #[command(about = "Leave the Wi-Fi network you are connected to")]
    Disconnect,

    #[command(about = "Delete a saved Wi-Fi network")]
    Forget {
        #[arg(help = "Network name from `rot network wifi`")]
        ssid: String,
    },
}

#[derive(Subcommand)]
pub enum VpnCmd {
    #[command(about = "List the VPN connections")]
    List,

    #[command(
        about = "Import an OpenVPN or WireGuard file",
        long_about = "Add a VPN connection from an OpenVPN .ovpn or WireGuard .conf file (full path)."
    )]
    Import {
        #[arg(help = "Full path to the .ovpn or .conf file")]
        file: String,
    },

    #[command(about = "Delete a VPN connection")]
    Remove {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },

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
            NetworkCmd::Status => true,
            NetworkCmd::Wifi { cmd } => cmd.as_ref().is_none_or(|c| matches!(c, WifiCmd::List)),
            NetworkCmd::Airplane { state } => state.is_none(),
            NetworkCmd::DnsOverTls { mode } => mode.is_none(),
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

fn dns_over_tls(json: bool, mode: Option<String>) -> Result<()> {
    let env = crate::store::env()?;
    let key = "network.dns_over_tls";
    match mode {
        None => {
            let layers = Layers::load(&env, Target::ROT).map_err(|e| anyhow!(e))?;
            let current = layers
                .effective(key)
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_else(|| dns::Mode::default().name().to_string());
            emit(json, &current, |m| println!("{m}"))
        }
        Some(m) => {
            let saved =
                crate::store::write(&env, Scope::User, Target::ROT, key, &toml::Value::String(m))?;
            crate::store::report(&env, Scope::User, Target::ROT, key, &saved);
            Ok(())
        }
    }
}

pub fn run(json: bool, cmd: NetworkCmd) -> Result<()> {
    if let NetworkCmd::DnsOverTls { mode } = cmd {
        return dns_over_tls(json, mode);
    }
    let s = state()?;
    let done = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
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
        NetworkCmd::DnsOverTls { .. } => Ok(()),
        NetworkCmd::Airplane { state: None } => emit(json, &s.airplane(), |on| {
            println!("{}", if *on { "on" } else { "off" })
        }),
        NetworkCmd::Airplane { state: Some(state) } => done(block_on_bus(true, async |c| {
            nm::set_airplane(c, state.on()).await
        })),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::On),
        } => done(block_on_bus(true, async |c| nm::set_wifi(c, true).await)),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Off),
        } => done(block_on_bus(true, async |c| nm::set_wifi(c, false).await)),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Disconnect),
        } => {
            let Some(dev) = s
                .devices
                .iter()
                .find(|d| d.kind == nm::DevKind::Wifi && d.connection.is_some())
            else {
                usage!("Wi-Fi is not connected to a network");
            };
            let path = dev.path.clone();
            done(block_on_bus(true, async |c| {
                nm::wifi_disconnect(c, &path).await
            }))
        }
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Forget { ssid }),
        } => done(block_on_bus(true, async |c| {
            nm::wifi_forget(c, &ssid).await
        })),
        NetworkCmd::Wifi { .. } => {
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
            cmd: Some(VpnCmd::Import { file }),
        } => done(nm::vpn_import(&file)),
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Remove { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            done(block_on_bus(true, async |c| nm::vpn_delete(c, &uuid).await))
        }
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
