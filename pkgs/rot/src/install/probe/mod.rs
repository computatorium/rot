pub mod amd;
pub mod devices;
pub mod inspect;
pub mod nvidia;
pub mod storage;
pub mod system;

use std::collections::BTreeMap;
use std::path::Path;

use crate::common::cancel::CancelToken;

pub use devices::{DisplayOut, InputDev, InputKind, NetDev, PciDevice};
pub use storage::{BlockDev, Disk, Storage};
pub use system::{CpuInfo, MachineInfo, Platform, Virt};

/// USB IDs of the fingerprint readers libfprint supports (modules/hardware/fingerprint.nix).
const FINGERPRINT_READERS: &str = "/etc/rot/fingerprint-readers";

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
    pub virt: Option<Virt>,
    pub uefi: bool,
    pub machine: MachineInfo,
    pub cpu: CpuInfo,
    pub gpus: Vec<PciDevice>,
    pub unclaimed_net: Vec<PciDevice>,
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
    /// Supported fingerprint readers; `None` when the list of supported readers is missing.
    pub fingerprint: Option<Vec<String>>,
    pub kvm: bool,
    pub asahi_esp: Option<String>,
    pub inspect: inspect::Inspection,
    pub problems: Vec<String>,
}

impl Probe {
    pub fn run(cancel: &CancelToken, run_mode: RunMode) -> Probe {
        let (system, nix_system) = system::system_string();
        let machine = system::machine_info();
        let virt = system::virtualization(cancel);
        let platform = system::platform(nix_system, &machine, virt.as_ref());
        let cpu = system::cpu_info(&machine);
        let mut problems = Vec::new();

        let storage = match storage::lsblk(None, cancel) {
            Ok(all) => storage::assemble(all),
            Err(e) => {
                problems.push(format!("Storage discovery failed: {e:#}"));
                Storage::default()
            }
        };
        let usb = devices::usb_devices();
        let imaging = devices::usb_imaging(&usb);
        let (gpus, unclaimed_net) = devices::pci(cancel);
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
            gpus,
            unclaimed_net,
            apple_gpu: if apple { devices::apple_gpu() } else { None },
            net: devices::network(),
            batteries: devices::batteries(),
            bluetooth: devices::bluetooth(),
            displays: devices::displays(),
            printers: imaging.printers,
            scanners: imaging.scanners,
            fingerprint: devices::fingerprint_readers(&usb, Path::new(FINGERPRINT_READERS)),
            kvm: system::kvm_available() || (virt.is_none() && cpu.virt_flag.is_some()),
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
            virt,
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
                "This computer's architecture ({}) is not supported. Rot supports x86-64 UEFI PCs, Apple Silicon Macs and x86-64 or ARM64 virtual machines.",
                self.system
            ));
        }
        match self.platform {
            None => Some(
                "This ARM64 machine is neither an Apple Silicon Mac nor a virtual machine. Rot supports ARM64 on Apple Silicon through the Asahi boot chain and in virtual machines."
                    .to_string(),
            ),
            Some(Platform::Vm) if !self.uefi => Some(
                "This virtual machine was started with BIOS firmware. Rot installs only on UEFI: switch the virtual machine's firmware to UEFI (virt-manager: Overview, Firmware, UEFI before the first start; VirtualBox: System, Enable EFI; UTM and GNOME Boxes use UEFI for new machines), then start the installer again."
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
