use std::path::Path;

use crate::fsutil::read_attr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Pc,

    Arm64,

    AppleSilicon,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Pc, Platform::Arm64, Platform::AppleSilicon];

    pub fn from_id(id: &str) -> Option<Platform> {
        Platform::ALL.into_iter().find(|p| p.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Platform::Pc => "pc",
            Platform::Arm64 => "arm64",
            Platform::AppleSilicon => "apple-silicon",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Platform::Pc => "x86-64 PC",
            Platform::Arm64 => "ARM64 computer",
            Platform::AppleSilicon => "Apple Silicon Mac",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MachineInfo {
    pub sys_vendor: Option<String>,
    pub product_name: Option<String>,
    pub product_version: Option<String>,
    pub board_name: Option<String>,
    pub chassis_type: Option<u32>,
    pub dt_model: Option<String>,
    pub dt_compatible: Vec<String>,
}

impl MachineInfo {
    pub fn description(&self) -> String {
        if let Some(m) = &self.dt_model {
            return m.clone();
        }
        let mut parts = Vec::new();
        for p in [&self.sys_vendor, &self.product_name, &self.product_version] {
            if let Some(v) = p
                && !is_placeholder(v)
                && !parts.contains(v)
            {
                parts.push(v.clone());
            }
        }
        if parts.is_empty() {
            "unidentified machine".to_string()
        } else {
            parts.join(" ")
        }
    }

    pub fn chassis_is_portable(&self) -> bool {
        matches!(self.chassis_type, Some(8 | 9 | 10 | 11 | 14 | 30 | 31 | 32))
    }

    pub fn chassis_name(&self) -> Option<&'static str> {
        Some(match self.chassis_type? {
            3 => "desktop",
            4 => "low-profile desktop",
            6 => "mini tower",
            7 => "tower",
            8 => "portable",
            9 => "laptop",
            10 => "notebook",
            11 => "handheld",
            13 => "all-in-one",
            14 => "sub-notebook",
            17 => "server",
            23 => "rack server",
            30 => "tablet",
            31 => "convertible",
            32 => "detachable",
            35 => "mini PC",
            36 => "stick PC",
            _ => return None,
        })
    }
}

fn is_placeholder(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.is_empty()
        || l.contains("to be filled")
        || l.contains("default string")
        || l == "system product name"
        || l == "system version"
        || l == "not applicable"
        || l == "none"
}

#[derive(Clone, Debug, Default)]
pub struct CpuInfo {
    pub model: String,
    pub threads: usize,
    pub virt_flag: Option<&'static str>,
}

pub fn system_string() -> (String, Option<&'static str>) {
    let arch = std::env::consts::ARCH;
    let system = format!("{arch}-linux");
    let known = match arch {
        "x86_64" => Some("x86_64-linux"),
        "aarch64" => Some("aarch64-linux"),
        _ => None,
    };
    (system, known)
}

pub fn uefi_booted() -> bool {
    Path::new("/sys/firmware/efi").is_dir()
}

fn read_dt_strings(path: &str) -> Vec<String> {
    crate::fsutil::read_bytes_capped(Path::new(path), 1 << 16)
        .map(|b| {
            b.split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub fn machine_info() -> MachineInfo {
    let dmi = |f: &str| read_attr(format!("/sys/class/dmi/id/{f}")).filter(|v| !is_placeholder(v));
    MachineInfo {
        sys_vendor: dmi("sys_vendor"),
        product_name: dmi("product_name"),
        product_version: dmi("product_version"),
        board_name: dmi("board_name"),
        chassis_type: read_attr("/sys/class/dmi/id/chassis_type").and_then(|v| v.parse().ok()),
        dt_model: read_attr("/proc/device-tree/model").filter(|m| !m.is_empty()),
        dt_compatible: read_dt_strings("/proc/device-tree/compatible"),
    }
}

pub fn platform(known_system: Option<&str>, machine: &MachineInfo) -> Option<Platform> {
    match known_system? {
        "x86_64-linux" => Some(Platform::Pc),
        "aarch64-linux" => Some(
            if machine
                .dt_compatible
                .iter()
                .any(|c| c.starts_with("apple,"))
            {
                Platform::AppleSilicon
            } else {
                Platform::Arm64
            },
        ),
        _ => None,
    }
}

pub fn current_platform() -> Option<Platform> {
    platform(system_string().1, &machine_info())
}

fn arm_core_name(part: &str) -> Option<&'static str> {
    Some(match part {
        "0xd03" => "Arm Cortex-A53",
        "0xd04" => "Arm Cortex-A35",
        "0xd05" => "Arm Cortex-A55",
        "0xd07" => "Arm Cortex-A57",
        "0xd08" => "Arm Cortex-A72",
        "0xd09" => "Arm Cortex-A73",
        "0xd0a" => "Arm Cortex-A75",
        "0xd0b" => "Arm Cortex-A76",
        "0xd0c" => "Arm Neoverse N1",
        "0xd0d" => "Arm Cortex-A77",
        "0xd40" => "Arm Neoverse V1",
        "0xd41" => "Arm Cortex-A78",
        "0xd44" => "Arm Cortex-X1",
        "0xd46" => "Arm Cortex-A510",
        "0xd47" => "Arm Cortex-A710",
        "0xd48" => "Arm Cortex-X2",
        "0xd49" => "Arm Neoverse N2",
        "0xd4f" => "Arm Neoverse V2",
        _ => return None,
    })
}

pub fn cpu_info(machine: &MachineInfo) -> CpuInfo {
    let text = crate::fsutil::read_capped(Path::new("/proc/cpuinfo"), 1 << 20).unwrap_or_default();
    let mut model = None;
    let mut part = None;
    let mut threads = 0;
    let mut virt_flag = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "processor" => threads += 1,
            "model name" if model.is_none() => model = Some(v.to_string()),
            "CPU part" if part.is_none() => part = Some(v.to_ascii_lowercase()),
            "flags" if virt_flag.is_none() => {
                let flags: Vec<&str> = v.split_whitespace().collect();
                if flags.contains(&"vmx") {
                    virt_flag = Some("vmx");
                } else if flags.contains(&"svm") {
                    virt_flag = Some("svm");
                }
            }
            _ => {}
        }
    }
    let model = model
        .or_else(|| part.as_deref().and_then(arm_core_name).map(str::to_string))
        .or_else(|| machine.dt_model.clone())
        .unwrap_or_else(|| format!("{} processor", std::env::consts::ARCH));
    CpuInfo {
        model,
        threads: threads.max(1),
        virt_flag,
    }
}

pub fn virtual_machine() -> Option<String> {
    crate::process::run_tool("systemd-detect-virt", &["--vm"])
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && v != "none")
}

pub fn kvm_available() -> bool {
    Path::new("/dev/kvm").exists()
}

pub fn asahi_esp_partuuid() -> Option<String> {
    read_attr("/proc/device-tree/chosen/asahi,efi-system-partition")
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}
