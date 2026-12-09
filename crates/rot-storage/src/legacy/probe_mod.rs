pub mod devices;
pub mod inspect;
pub mod nvidia;
pub mod storage;
pub mod system;

use std::collections::BTreeMap;

use crate::common::cancel::CancelToken;

pub use devices::{DisplayOut, Gpu, InputDev, InputKind, NetDev};
pub use storage::{BlockDev, Disk, Storage};
pub use system::{CpuInfo, MachineInfo, Platform};

/// Where the installer runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunMode {
    /// From the installer image.
    #[default]
    Live,
    /// From the installer's tools on an existing Linux system, next to it.
    InPlace,
    /// On the first start of a preinstalled image: settings only, no storage.
    FirstBoot,
}

#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub run_mode: RunMode,
    pub system: String,
    pub nix_system: Option<&'static str>,
    pub platform: Option<Platform>,
    pub uefi: bool,
    pub machine: MachineInfo,
    pub cpu: CpuInfo,
    pub gpus: Vec<Gpu>,
    pub apple_gpu: Option<String>,
    pub storage: Storage,
    pub net: Vec<NetDev>,
    pub inputs: Vec<InputDev>,
    pub batteries: Vec<String>,
    pub lid: bool,
    pub bluetooth: Vec<String>,
    pub displays: Vec<DisplayOut>,
    pub printers: Vec<String>,
    pub scanners: Vec<String>,
    pub kvm: bool,
    pub asahi_esp: Option<String>,
    pub inspect: inspect::Inspection,
    pub problems: Vec<String>,
}

impl Probe {
    pub fn run(cancel: &CancelToken, run_mode: RunMode) -> Probe {
        let (system, nix_system) = system::system_string();
        let machine = system::machine_info();
        let platform = system::platform(nix_system, &machine);
        let cpu = system::cpu_info(&machine);
        let mut problems = Vec::new();

        let storage = match storage::lsblk(None, cancel) {
            Ok(all) => storage::assemble(all),
            Err(e) => {
                problems.push(format!("Storage discovery failed: {e:#}"));
                Storage::default()
            }
        };
        let usb = devices::usb_imaging();
        let inputs = devices::inputs();
        let lid = devices::acpi_lid() || inputs.iter().any(|i| i.kind == InputKind::LidSwitch);
        let apple = platform == Some(Platform::AppleSilicon);
        let inspect = if run_mode != RunMode::FirstBoot && !apple {
            inspect::run(&storage, cancel)
        } else {
            inspect::Inspection::default()
        };

        Probe {
            run_mode,
            uefi: system::uefi_booted(),
            gpus: devices::gpus(cancel),
            apple_gpu: if apple { devices::apple_gpu() } else { None },
            net: devices::network(),
            batteries: devices::batteries(),
            bluetooth: devices::bluetooth(),
            displays: devices::displays(),
            printers: usb.printers,
            scanners: usb.scanners,
            kvm: system::kvm_available() || cpu.virt_flag.is_some(),
            asahi_esp: if apple {
                system::asahi_esp_partuuid()
            } else {
                None
            },
            lid,
            inputs,
            inspect,
            storage,
            system,
            nix_system,
            platform,
            machine,
            cpu,
            problems,
        }
    }

    pub fn is_apple(&self) -> bool {
        self.platform == Some(Platform::AppleSilicon)
    }

    pub fn hardware_keys(&self) -> BTreeMap<&'static str, String> {
        let mut keys = BTreeMap::new();
        if !self.printers.is_empty() {
            keys.insert(
                "printer",
                format!("Printer detected: {}", self.printers.join(", ")),
            );
        }
        if !self.scanners.is_empty() {
            keys.insert(
                "scanner",
                format!(
                    "Scanner or imaging device detected: {}",
                    self.scanners.join(", ")
                ),
            );
        }
        if self.kvm {
            let why = match self.cpu.virt_flag {
                Some("vmx") => "Intel VT-x is available",
                Some("svm") => "AMD-V is available",
                _ => "/dev/kvm is available",
            };
            keys.insert("virtualization", format!("Hardware virtualization: {why}"));
        }
        keys
    }

    pub fn connected_displays(&self) -> impl Iterator<Item = &DisplayOut> {
        self.displays.iter().filter(|d| d.connected)
    }

    pub fn blocking_problem(&self) -> Option<String> {
        if self.nix_system.is_none() {
            return Some(format!(
                "This computer's architecture ({}) is not supported. Rot supports x86-64 UEFI PCs and Apple Silicon Macs.",
                self.system
            ));
        }
        match self.platform {
            None => Some(
                "This ARM64 machine is not an Apple Silicon Mac. Rot supports ARM64 only on Apple Silicon through the Asahi boot chain."
                    .to_string(),
            ),
            Some(Platform::Pc) if !self.uefi => Some(
                "This PC was started in legacy BIOS mode. Rot installs only on UEFI systems: enable UEFI boot in the firmware settings (and disable CSM/legacy boot), then start the installer again."
                    .to_string(),
            ),
            Some(Platform::AppleSilicon)
                if self.asahi_esp.is_none() && self.run_mode != RunMode::FirstBoot =>
            {
                Some(
                "The Asahi boot chain did not report an EFI system partition (asahi,efi-system-partition is missing from the device tree). Run the Asahi Linux installer from macOS and choose the UEFI environment only option, then boot this installer through it."
                    .to_string(),
                )
            }
            _ => None,
        }
    }
}
