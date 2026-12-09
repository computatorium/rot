use std::fs;
use std::path::Path;

use crate::fsutil::read_attr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// x86_64 PC, UEFI or legacy BIOS.
    Pc,
    /// Generic ARM64: UEFI or DeviceTree/U-Boot boards (Arch Linux ARM).
    Arm64,
    /// Apple Silicon Mac through the Asahi boot chain (m1n1, U-Boot).
    AppleSilicon,
}

impl Platform {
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

    /// DMI chassis types that are portable computers (SMBIOS 3.x table 17).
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
    fs::read(path)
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

pub fn apple_soc(compatible: &[String]) -> Option<&'static str> {
    compatible.iter().find_map(|c| {
        Some(match c.as_str() {
            "apple,t8103" => "Apple M1",
            "apple,t6000" => "Apple M1 Pro",
            "apple,t6001" => "Apple M1 Max",
            "apple,t6002" => "Apple M1 Ultra",
            "apple,t8112" => "Apple M2",
            "apple,t6020" => "Apple M2 Pro",
            "apple,t6021" => "Apple M2 Max",
            "apple,t6022" => "Apple M2 Ultra",
            _ => return None,
        })
    })
}

pub fn cpu_info(machine: &MachineInfo) -> CpuInfo {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut model = None;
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
        .or_else(|| apple_soc(&machine.dt_compatible).map(str::to_string))
        .unwrap_or_else(|| format!("{} processor", std::env::consts::ARCH));
    CpuInfo {
        model,
        threads: threads.max(1),
        virt_flag,
    }
}

pub fn kvm_available() -> bool {
    Path::new("/dev/kvm").exists()
}

/// PARTUUID of this installation's ESP, published by the Asahi boot chain in the device tree.
pub fn asahi_esp_partuuid() -> Option<String> {
    read_attr("/proc/device-tree/chosen/asahi,efi-system-partition")
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}
