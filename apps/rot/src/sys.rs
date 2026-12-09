//! status, hardware, logs and config.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::config;
use rot_sys::cancel::CancelToken;
use rot_sys::hw::{devices, system};
use rot_sys::process::Cmd;
use serde::Serialize;

use crate::emit;

/// Validates `[appearance]` with rot-theme's schema.
pub fn appearance_check(t: &toml::Table) -> Vec<(String, String)> {
    match rot_theme::Overrides::deserialize(toml::Value::Table(t.clone())) {
        Ok(_) => vec![],
        // serde reports the offending field in the message itself.
        Err(e) => vec![("*".to_string(), e.message().to_string())],
    }
}

use serde::Deserialize as _;

pub fn load_config() -> Result<config::Config> {
    config::load(Some(&appearance_check))
}

fn os_release() -> (String, String) {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(|v| v.trim_matches('"').to_string())
    };
    (
        get("PRETTY_NAME").unwrap_or_else(|| "unknown".into()),
        get("ID").unwrap_or_default(),
    )
}

fn capture(cmd: Result<Cmd>) -> Option<String> {
    let f = cmd.ok()?.capture(&CancelToken::new()).ok()?;
    Some(f.stdout_str())
}

#[derive(Serialize)]
struct Status {
    os: String,
    os_id: String,
    kernel: String,
    platform: Option<&'static str>,
    firmware: &'static str,
    machine: String,
    packages: usize,
    explicit: usize,
    foreign: usize,
    orphans: usize,
    failed_units: Vec<String>,
    pending_updates: Option<usize>,
    /// Unix seconds of the recorded background check, if any.
    updates_checked: Option<u64>,
}

pub fn failed_units() -> Vec<String> {
    capture(
        Cmd::tool("systemctl")
            .map(|c| c.args(["--failed", "--plain", "--no-legend", "--no-pager"])),
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| l.split_whitespace().next().map(String::from))
    .collect()
}

pub fn status(json: bool, updates: bool) -> Result<()> {
    use rot_core::pacman;
    let (os, os_id) = os_release();
    let machine = system::machine_info();
    let (_, known) = system::system_string();
    let mut s = Status {
        os,
        os_id,
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .to_string(),
        platform: system::platform(known, &machine).map(|p| p.id()),
        firmware: if system::uefi_booted() {
            "UEFI"
        } else {
            "BIOS"
        },
        machine: machine.description(),
        packages: pacman::installed()?.len(),
        explicit: pacman::explicit()?.len(),
        foreign: pacman::foreign()?.len(),
        orphans: pacman::orphans()?.len(),
        failed_units: failed_units(),
        pending_updates: None,
        updates_checked: None,
    };
    if updates {
        s.pending_updates = Some(pacman::pending_updates()?.len());
    } else if let Ok(text) = std::fs::read(crate::pkg::UPDATES_STATE)
        && let Ok(r) = serde_json::from_slice::<crate::pkg::Recorded>(&text)
    {
        s.pending_updates = Some(r.updates.len());
        s.updates_checked = Some(r.checked);
    }
    emit(json, &s, |s| {
        println!("System    {}", s.os);
        println!("Kernel    {}", s.kernel);
        println!(
            "Machine   {} ({}, {})",
            s.machine,
            s.platform.unwrap_or("unsupported"),
            s.firmware
        );
        println!(
            "Packages  {} installed, {} explicit, {} foreign, {} orphaned",
            s.packages, s.explicit, s.foreign, s.orphans
        );
        if let Some(n) = s.pending_updates {
            let when = s.updates_checked.map(|t| {
                let age = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs().saturating_sub(t));
                format!(" (checked {} min ago)", age / 60)
            });
            println!("Updates   {n} pending{}", when.unwrap_or_default());
        }
        if s.failed_units.is_empty() {
            println!("Services  no failed units");
        } else {
            println!("Services  failed: {}", s.failed_units.join(" "));
        }
    })
}

#[derive(Serialize)]
struct Hardware {
    machine: String,
    chassis: Option<&'static str>,
    platform: Option<&'static str>,
    firmware: &'static str,
    cpu: String,
    threads: usize,
    virtualization: Option<&'static str>,
    gpus: Vec<GpuRow>,
    displays: Vec<String>,
    network: Vec<String>,
    batteries: Vec<String>,
    bluetooth: Vec<String>,
    soc: Option<rot_core::hardware::Soc>,
    recommended: rot_core::hardware::Recommendation,
}

#[derive(Serialize)]
struct GpuRow {
    name: String,
    driver: Option<String>,
    class: Option<String>,
}

pub fn hardware(json: bool) -> Result<()> {
    let m = system::machine_info();
    let (_, known) = system::system_string();
    let cpu = system::cpu_info(&m);
    let rules = rot_core::hardware::Rules::system()?;
    let found = devices::gpus(&CancelToken::new());
    let detected = rot_core::hardware::Detected {
        gpus: found.iter().map(|g| (g.vendor_id, g.device_id)).collect(),
        dt_compatible: m.dt_compatible.clone(),
        chassis_type: m.chassis_type,
        has_battery: !devices::batteries().is_empty(),
    };
    let mut gpus: Vec<GpuRow> = found
        .into_iter()
        .map(|g| GpuRow {
            name: g.label(),
            class: rules
                .gpu_rule(g.vendor_id, g.device_id)
                .map(|r| r.name.clone()),
            driver: g.driver,
        })
        .collect();
    if let Some(a) = devices::apple_gpu() {
        gpus.push(GpuRow {
            name: a,
            driver: Some("asahi".into()),
            class: None,
        });
    }
    let rec = rules.recommend(&detected, crate::pkg::multilib_enabled());
    let h = Hardware {
        machine: m.description(),
        chassis: m.chassis_name(),
        platform: system::platform(known, &m).map(|p| p.name()),
        firmware: if system::uefi_booted() {
            "UEFI"
        } else {
            "BIOS"
        },
        cpu: cpu.model,
        threads: cpu.threads,
        virtualization: cpu.virt_flag,
        gpus,
        displays: devices::displays()
            .into_iter()
            .filter(|d| d.connected)
            .map(|d| {
                let mode = d.preferred_mode.clone().unwrap_or_default();
                let ppi = d
                    .ppi_hint()
                    .map(|p| format!(", {p:.0} ppi"))
                    .unwrap_or_default();
                format!(
                    "{} {mode}{ppi}{}",
                    d.connector,
                    if d.internal { " (internal)" } else { "" }
                )
            })
            .collect(),
        network: devices::network()
            .into_iter()
            .map(|n| {
                let kind = if n.wireless { "wireless" } else { "wired" };
                format!(
                    "{} ({kind}, {})",
                    n.name,
                    n.driver.unwrap_or_else(|| "no driver".into())
                )
            })
            .collect(),
        batteries: devices::batteries(),
        bluetooth: devices::bluetooth(),
        soc: rec.soc.clone(),
        recommended: rec,
    };
    emit(json, &h, |h| {
        println!(
            "Machine     {}{}",
            h.machine,
            h.chassis.map(|c| format!(" ({c})")).unwrap_or_default()
        );
        println!(
            "Platform    {} ({})",
            h.platform.unwrap_or("unsupported"),
            h.firmware
        );
        println!(
            "CPU         {} ({} threads{})",
            h.cpu,
            h.threads,
            h.virtualization
                .map(|v| format!(", {v}"))
                .unwrap_or_default()
        );
        for g in &h.gpus {
            let fam = g
                .class
                .as_ref()
                .map(|f| format!(", {f}"))
                .unwrap_or_default();
            println!(
                "GPU         {} [{}{fam}]",
                g.name,
                g.driver.as_deref().unwrap_or("no driver")
            );
        }
        if let Some(s) = &h.soc {
            let st = if s.supported {
                "supported by Asahi Linux"
            } else {
                "NOT yet supported by Asahi Linux"
            };
            println!("SoC         {} ({st})", s.name);
        }
        for (label, list) in [
            ("Display", &h.displays),
            ("Network", &h.network),
            ("Battery", &h.batteries),
            ("Bluetooth", &h.bluetooth),
        ] {
            for x in list {
                println!("{label:<11} {x}");
            }
        }
        let r = &h.recommended;
        if !r.groups.is_empty() {
            println!(
                "\nRecommended groups: {}",
                r.groups.iter().cloned().collect::<Vec<_>>().join(" ")
            );
        }
        if !r.aur.is_empty() {
            println!(
                "Optional AUR packages: {}",
                r.aur.iter().cloned().collect::<Vec<_>>().join(" ")
            );
        }
        for n in &r.notes {
            println!("  {n}");
        }
    })
}

pub fn logs(unit: Option<String>, priority: &str, follow: bool) -> Result<()> {
    let mut c = Cmd::tool("journalctl")?.args(["-b", "-p", priority, "--no-hostname"]);
    if let Some(u) = unit {
        c = c.args(["-u", &u]);
    }
    if follow {
        c = c.arg("-f");
    }
    c.interactive().run_attached(&CancelToken::new())?;
    Ok(())
}

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// Print the user and machine configuration file paths.
    Path,
    /// Print the effective value of a key (or the whole configuration).
    Get { key: Option<String> },
    /// Set a key in the user file (validated before it is written).
    Set {
        key: String,
        value: String,
        /// Write the machine file (/etc/rot/rot.toml) instead; needs root.
        #[arg(long)]
        system: bool,
    },
    /// Remove a key from the user file, restoring the default.
    Reset {
        key: String,
        #[arg(long)]
        system: bool,
    },
    /// Validate both configuration layers.
    Check,
}

fn target(system: bool) -> Result<PathBuf> {
    if system {
        Ok(PathBuf::from(config::MACHINE_PATH))
    } else {
        config::user_path()
    }
}

pub fn config(json: bool, cmd: ConfigCmd) -> Result<()> {
    match cmd {
        ConfigCmd::Path => {
            println!("{}", config::user_path()?.display());
            println!("{}", config::MACHINE_PATH);
            Ok(())
        }
        ConfigCmd::Get { key } => {
            let c = load_config()?;
            let v = match &key {
                Some(k) => config::get_key(&c, k)?
                    .with_context(|| format!("{k} is not set and has no default"))?,
                None => toml::Value::try_from(&c)?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if let toml::Value::Table(t) = &v {
                print!("{}", toml::to_string_pretty(t)?);
            } else {
                println!("{v}");
            }
            Ok(())
        }
        ConfigCmd::Set { key, value, system } => {
            let f = target(system)?;
            config::set_key(
                &f,
                &key,
                &value,
                &config::rot_toml_validator(Some(&appearance_check)),
            )?;
            eprintln!("{key} set in {}", f.display());
            if key.starts_with("appearance.") {
                eprintln!("Run `rot theme apply` to regenerate application themes.");
            }
            Ok(())
        }
        ConfigCmd::Reset { key, system } => {
            let f = target(system)?;
            // Removing a key cannot make the file invalid, and a file that
            // is already broken elsewhere must stay repairable key by key:
            // only require that the result still parses as TOML.
            let parses = |text: &str| {
                toml::from_str::<toml::Table>(text)
                    .map(|_| ())
                    .map_err(|e| {
                        config::Invalid(vec![config::Diagnostic {
                            file: Some(f.clone()),
                            key: String::new(),
                            message: e.message().to_string(),
                        }])
                    })
            };
            if config::unset_key(&f, &key, &parses)? {
                eprintln!("{key} reset to its default");
            } else {
                eprintln!("{key} was not set in {}", f.display());
            }
            Ok(())
        }
        ConfigCmd::Check => {
            load_config()?;
            println!("Configuration is valid.");
            Ok(())
        }
    }
}
