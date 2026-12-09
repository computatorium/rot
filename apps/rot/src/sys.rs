//! status, hardware, logs and config.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::config;
use rot_core::fmt;
use rot_sys::cancel::CancelToken;
use rot_sys::hw::{devices, system};
use rot_sys::process::Cmd;
use serde::Serialize;

use rot_core::cli::emit;
use rot_core::usage;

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
        failed_units: rot_core::service::failed(rot_core::service::Manager::System),
        pending_updates: None,
        updates_checked: None,
    };
    if updates {
        s.pending_updates = Some(pacman::pending_updates()?.len());
    } else if let Ok(Some(r)) = pacman::Recorded::load(std::path::Path::new(pacman::UPDATES_STATE))
    {
        s.pending_updates = Some(r.updates.len());
        s.updates_checked = Some(r.checked);
    }
    emit(json, &s, |s| {
        let mut facts: Vec<(&str, String)> = vec![
            ("System", s.os.clone()),
            ("Kernel", s.kernel.clone()),
            (
                "Machine",
                format!(
                    "{} ({}, {})",
                    s.machine,
                    s.platform.unwrap_or("unsupported"),
                    s.firmware
                ),
            ),
            (
                "Packages",
                format!(
                    "{} installed, {} explicit, {} foreign, {} orphaned",
                    s.packages, s.explicit, s.foreign, s.orphans
                ),
            ),
        ];
        if let Some(n) = s.pending_updates {
            let when = s.updates_checked.map(|t| {
                format!(
                    " (checked {})",
                    rot_core::fmt::ago(t as i64, rot_core::fmt::now())
                )
            });
            facts.push(("Updates", format!("{n} pending{}", when.unwrap_or_default())));
        }
        facts.push((
            "Services",
            if s.failed_units.is_empty() {
                "no failed units".to_string()
            } else {
                format!("failed: {}", s.failed_units.join(" "))
            },
        ));
        print!("{}", fmt::kv(&facts));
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
    let rec = rules.recommend(&detected, rot_core::pacman::multilib_enabled());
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
        let mut facts: Vec<(&str, String)> = vec![
            (
                "Machine",
                format!(
                    "{}{}",
                    h.machine,
                    h.chassis.map(|c| format!(" ({c})")).unwrap_or_default()
                ),
            ),
            (
                "Platform",
                format!("{} ({})", h.platform.unwrap_or("unsupported"), h.firmware),
            ),
            (
                "CPU",
                format!(
                    "{} ({} threads{})",
                    h.cpu,
                    h.threads,
                    h.virtualization
                        .map(|v| format!(", {v}"))
                        .unwrap_or_default()
                ),
            ),
        ];
        for g in &h.gpus {
            let fam = g
                .class
                .as_ref()
                .map(|f| format!(", {f}"))
                .unwrap_or_default();
            facts.push((
                "GPU",
                format!(
                    "{} [{}{fam}]",
                    g.name,
                    g.driver.as_deref().unwrap_or("no driver")
                ),
            ));
        }
        if let Some(s) = &h.soc {
            let st = if s.supported {
                "supported by Asahi Linux"
            } else {
                "NOT yet supported by Asahi Linux"
            };
            facts.push(("SoC", format!("{} ({st})", s.name)));
        }
        for (label, list) in [
            ("Display", &h.displays),
            ("Network", &h.network),
            ("Battery", &h.batteries),
            ("Bluetooth", &h.bluetooth),
        ] {
            facts.extend(list.iter().map(|x| (label, x.clone())));
        }
        print!("{}", fmt::kv(&facts));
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

/// A `rot logs` query; becomes a journalctl argument vector.
pub struct LogQuery {
    pub json: bool,
    pub unit: Option<String>,
    pub priority: crate::Priority,
    pub since: Option<String>,
    pub until: Option<String>,
    /// `None`: all boots.
    pub boot: Option<i32>,
    pub kernel: bool,
    pub user: bool,
    pub grep: Option<String>,
    pub lines: Option<u32>,
    pub follow: bool,
}

impl LogQuery {
    /// journalctl arguments; values travel in `--opt=value` form so none
    /// can be read as an option.
    pub fn argv(&self) -> Result<Vec<String>> {
        let p = match self.priority {
            crate::Priority::Emerg => "emerg",
            crate::Priority::Alert => "alert",
            crate::Priority::Crit => "crit",
            crate::Priority::Err => "err",
            crate::Priority::Warning => "warning",
            crate::Priority::Notice => "notice",
            crate::Priority::Info => "info",
            crate::Priority::Debug => "debug",
        };
        let mut a = vec![
            "--no-hostname".to_string(),
            "--no-pager".into(),
            format!("--priority={p}"),
        ];
        if let Some(b) = self.boot {
            a.push(format!("--boot={b}"));
        }
        if self.user {
            a.push("--user".into());
        }
        if self.kernel {
            a.push("--dmesg".into());
        }
        for (opt, v) in [
            ("unit", &self.unit),
            ("since", &self.since),
            ("until", &self.until),
            ("grep", &self.grep),
        ] {
            if let Some(v) = v {
                if v.is_empty() || v.chars().any(char::is_control) {
                    usage!("--{opt} needs a one-line value");
                }
                if opt == "unit" {
                    a.push(format!(
                        "--{}={v}",
                        if self.user { "user-unit" } else { "unit" }
                    ));
                } else {
                    a.push(format!("--{opt}={v}"));
                }
            }
        }
        if self.grep.is_some() {
            a.push("--case-sensitive=false".into());
        }
        if let Some(n) = self.lines {
            a.push(format!("--lines={n}"));
        }
        if self.follow {
            a.push("--follow".into());
        }
        if self.json {
            a.push("--output=json".into());
        }
        Ok(a)
    }
}

pub fn logs(q: &LogQuery) -> Result<()> {
    let status = Cmd::tool("journalctl")?
        .args(q.argv()?)
        .interactive()
        .run_attached(&CancelToken::new())?;
    match status.code() {
        Some(0) => Ok(()),
        // journalctl exits 1 for bad --since/--boot values and its message
        // is already on stderr.
        _ => usage!("journalctl failed ({status}); check the --since/--until/--boot values"),
    }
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
