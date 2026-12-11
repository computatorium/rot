use std::path::Path;

use anyhow::Result;
use rot_sys::cancel::CancelToken;
use rot_sys::hw::{devices, system};
use serde::Serialize;

use crate::{hardware, pacman, service};

fn os_release() -> (String, String) {
    let text =
        rot_sys::fsutil::read_capped(Path::new("/etc/os-release"), 1 << 20).unwrap_or_default();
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

fn firmware() -> &'static str {
    if system::uefi_booted() {
        "UEFI"
    } else {
        "BIOS"
    }
}

#[derive(Serialize)]
pub struct Status {
    pub os: String,
    pub os_id: String,
    pub kernel: String,
    pub platform: Option<&'static str>,
    pub firmware: &'static str,
    pub machine: String,
    pub packages: usize,
    pub explicit: usize,
    pub foreign: usize,
    pub orphans: usize,
    pub failed_units: Vec<String>,
    pub pending_updates: Option<usize>,
    pub updates_checked: Option<u64>,
}

pub fn status(check_updates: bool) -> Result<Status> {
    let (os, os_id) = os_release();
    let machine = system::machine_info();
    let (_, known) = system::system_string();
    let mut s = Status {
        os,
        os_id,
        kernel: rot_sys::fsutil::read_capped(Path::new("/proc/sys/kernel/osrelease"), 1 << 20)
            .unwrap_or_default()
            .trim()
            .to_string(),
        platform: system::platform(known, &machine).map(|p| p.id()),
        firmware: firmware(),
        machine: machine.description(),
        packages: pacman::installed()?.len(),
        explicit: pacman::explicit()?.len(),
        foreign: pacman::foreign()?.len(),
        orphans: pacman::orphans()?.len(),
        failed_units: service::failed(service::Manager::System),
        pending_updates: None,
        updates_checked: None,
    };
    if check_updates {
        s.pending_updates = Some(pacman::pending_updates()?.len());
    } else if let Ok(Some(r)) = pacman::Recorded::load(Path::new(pacman::UPDATES_STATE)) {
        s.pending_updates = Some(r.updates.len());
        s.updates_checked = Some(r.checked);
    }
    Ok(s)
}

#[derive(Serialize)]
pub struct Hardware {
    pub machine: String,
    pub chassis: Option<&'static str>,
    pub platform: Option<&'static str>,
    pub firmware: &'static str,
    pub cpu: String,
    pub threads: usize,
    pub virtualization: Option<&'static str>,
    pub gpus: Vec<GpuRow>,
    pub displays: Vec<String>,
    pub network: Vec<String>,
    pub batteries: Vec<String>,
    pub bluetooth: Vec<String>,
    pub soc: Option<hardware::Soc>,
    pub recommended: hardware::Recommendation,
}

#[derive(Serialize)]
pub struct GpuRow {
    pub name: String,
    pub driver: Option<String>,
    pub class: Option<String>,
}

pub fn hardware() -> Result<Hardware> {
    let m = system::machine_info();
    let (_, known) = system::system_string();
    let cpu = system::cpu_info(&m);
    let rules = hardware::Rules::system()?;
    let found = devices::gpus(&CancelToken::new());
    let detected = hardware::Detected {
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
    let rec = rules.recommend(&detected, pacman::multilib_enabled());
    Ok(Hardware {
        machine: m.description(),
        chassis: m.chassis_name(),
        platform: system::platform(known, &m).map(|p| p.name()),
        firmware: firmware(),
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
    })
}
