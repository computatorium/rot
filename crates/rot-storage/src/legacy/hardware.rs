use crate::install::catalog::{Catalog, Machine};
use crate::install::origin::Suggested;
use crate::install::probe::nvidia::{self, Family, NVIDIA_VENDOR};
use crate::install::probe::{InputKind, Platform, Probe};
use crate::install::settings;
use crate::install::state::InstallState;
use crate::install::storage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nvidia {
    None,
    Open,
    Proprietary,
}

impl Nvidia {
    pub fn id(self) -> &'static str {
        match self {
            Nvidia::None => "none",
            Nvidia::Open => "open",
            Nvidia::Proprietary => "proprietary",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Nvidia::None => "Upstream default (nouveau)",
            Nvidia::Open => "NVIDIA open kernel modules",
            Nvidia::Proprietary => "NVIDIA proprietary driver",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NvidiaOffer {
    pub choices: Vec<Nvidia>,
    pub pick: Suggested<Nvidia>,
    pub details: String,
}

#[derive(Clone, Debug)]
pub struct Recommendations {
    pub machine: Suggested<Option<String>>,
    pub laptop: Suggested<bool>,
    pub nvidia: NvidiaOffer,
    pub bluetooth: Suggested<bool>,
    pub display: Suggested<Option<(String, f64)>>,
    pub storage: storage::Suggestion,
    pub timezone: Suggested<String>,
    pub limitations: Vec<String>,
}

/// Overrides of the recommendations; `None` follows them.
#[derive(Clone, Debug, Default)]
pub struct HardwareChoices {
    pub machine: Option<Option<String>>,
    pub laptop: Option<bool>,
    pub nvidia: Option<Nvidia>,
    pub bluetooth: Option<bool>,
    pub display_scale: Option<Option<f64>>,
}

pub const SCALES: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5];

/// Logical density that built-in panels are scaled towards.
const TARGET_PPI: f64 = 110.0;

fn machine_matches(m: &Machine, probe: &Probe) -> bool {
    if let Some(c) = &m.matcher.compatible {
        return probe.machine.dt_compatible.iter().any(|x| x == c);
    }
    if let Some(p) = &m.matcher.product_name {
        return probe.machine.product_name.as_deref() == Some(p.as_str());
    }
    false
}

pub fn recommend(
    catalog: &Catalog,
    probe: &Probe,
    prior: Option<&InstallState>,
) -> Recommendations {
    let platform = probe.platform;
    let platform_id = platform.map(Platform::id).unwrap_or("");
    let mut limitations = Vec::new();

    let exact = catalog
        .machines
        .iter()
        .find(|m| m.platform == platform_id && machine_matches(m, probe));
    let generic = catalog
        .machines
        .iter()
        .find(|m| m.platform == platform_id && m.matcher.is_empty());
    let machine = match (exact, generic) {
        (Some(m), _) => {
            let why = match (&m.matcher.compatible, &m.matcher.product_name) {
                (Some(c), _) => format!("the device tree identifies {c}"),
                (_, Some(p)) => format!("the firmware reports \"{p}\""),
                _ => String::new(),
            };
            Suggested::detected(Some(m.id.clone()), format!("{}: {why}", m.name))
        }
        (None, Some(m)) => Suggested::default(
            Some(m.id.clone()),
            format!(
                "no specific profile matches {}; {} applies",
                probe.machine.description(),
                m.name
            ),
        ),
        (None, None) => {
            if platform == Some(Platform::AppleSilicon) {
                limitations.push(format!(
                    "{} has no Rot machine profile. Platform support from nixos-apple-silicon still applies; devices that need model-specific setup may not work.",
                    probe.machine.description()
                ));
            }
            Suggested::default(None, "no Rot machine profile matches this computer")
        }
    };
    let profile = machine.value.as_deref().and_then(|id| catalog.machine(id));

    let mut laptop_why = Vec::new();
    if !probe.batteries.is_empty() {
        laptop_why.push(format!("battery {}", probe.batteries.join(", ")));
    }
    if probe.lid {
        laptop_why.push("lid switch".to_string());
    }
    if probe.machine.chassis_is_portable() {
        laptop_why.push(format!(
            "{} chassis",
            probe.machine.chassis_name().unwrap_or("portable")
        ));
    }
    if let Some(p) = profile.filter(|p| p.laptop) {
        laptop_why.push(format!("{} profile", p.name));
    }
    let laptop = if laptop_why.is_empty() {
        Suggested::default(false, "no battery, lid switch or portable chassis found")
    } else {
        Suggested::detected(true, laptop_why.join(", "))
    };

    let bluetooth = if probe.bluetooth.is_empty() {
        Suggested::default(false, "no Bluetooth controller found")
    } else {
        Suggested::detected(
            true,
            format!("Bluetooth controller {}", probe.bluetooth.join(", ")),
        )
    };

    let display = match profile.and_then(|p| p.internal_display.as_ref().map(|d| (p, d))) {
        Some((p, d)) => Suggested::detected(
            Some((d.name.clone(), d.scale)),
            format!("the {} profile sets {} to {}", p.name, d.name, d.scale),
        ),
        None => match probe.connected_displays().find(|d| d.internal) {
            Some(d) => match d.ppi_hint().map(|ppi| (ppi, scale_for(ppi))) {
                Some((ppi, s)) if s > 1.0 => Suggested::detected(
                    Some((d.connector.clone(), s)),
                    format!("{} has about {ppi:.0} pixels per inch", d.connector),
                ),
                Some((ppi, _)) => Suggested::default(
                    None,
                    format!(
                        "{} has about {ppi:.0} pixels per inch; no scaling needed",
                        d.connector
                    ),
                ),
                None => Suggested::default(
                    None,
                    format!(
                        "{} reports no physical size; the session decides",
                        d.connector
                    ),
                ),
            },
            None => Suggested::default(None, "no built-in panel found"),
        },
    };

    let nvidia_count = probe
        .gpus
        .iter()
        .filter(|g| g.vendor_id == NVIDIA_VENDOR)
        .count();
    if nvidia_count > 0 && probe.gpus.len() > 1 {
        limitations.push(
            "This computer has more than one GPU. Rot does not configure NVIDIA PRIME offloading; add hardware.nvidia.prime settings to configuration.nix if needed."
                .to_string(),
        );
    }
    if probe.gpus.is_empty() && probe.apple_gpu.is_none() {
        limitations.push("No GPU was identified; the generic framebuffer is used.".to_string());
    }

    Recommendations {
        nvidia: nvidia_offer(probe),
        storage: storage::suggest(probe, laptop.value, prior),
        timezone: settings::detect_timezone(),
        machine,
        laptop,
        bluetooth,
        display,
        limitations,
    }
}

pub fn scale_for(ppi: f64) -> f64 {
    let want = ppi / TARGET_PPI;
    SCALES
        .iter()
        .copied()
        .min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()))
        .unwrap_or(1.0)
}

fn nvidia_offer(probe: &Probe) -> NvidiaOffer {
    let nv: Vec<_> = probe
        .gpus
        .iter()
        .filter(|g| g.vendor_id == NVIDIA_VENDOR)
        .collect();
    if nv.is_empty() || probe.platform != Some(Platform::Pc) {
        return NvidiaOffer {
            choices: vec![Nvidia::None],
            pick: Suggested::default(Nvidia::None, "no NVIDIA GPU found"),
            details: String::new(),
        };
    }
    let families: Vec<Option<Family>> = nv.iter().map(|g| nvidia::family(g.device_id)).collect();
    let known: Vec<Family> = families.iter().flatten().copied().collect();
    let all_known = known.len() == families.len();
    let mut choices = vec![Nvidia::None];
    if all_known && known.iter().all(|f| f.allows_open()) {
        choices.push(Nvidia::Open);
    }
    if all_known && known.iter().all(|f| f.allows_proprietary()) {
        choices.push(Nvidia::Proprietary);
    }
    let gpu = format!("NVIDIA {}", nv[0].short_name());
    let family = families[0]
        .map(Family::name)
        .unwrap_or("unknown generation");
    let hybrid = probe.gpus.len() > 1;
    let pick = if choices.len() == 1 {
        Suggested::default(
            Nvidia::None,
            format!("{gpu}: the device ID is not in Rot's table, so nouveau stays"),
        )
    } else if hybrid {
        Suggested::default(
            Nvidia::None,
            format!(
                "{gpu} ({family}) is one of several GPUs; nouveau avoids an unconfigured PRIME setup"
            ),
        )
    } else if choices.contains(&Nvidia::Open) {
        Suggested::detected(
            Nvidia::Open,
            format!("{gpu} ({family}) supports the open kernel modules"),
        )
    } else {
        Suggested::detected(
            Nvidia::Proprietary,
            format!("{gpu} ({family}) needs the proprietary driver"),
        )
    };
    let details = nv
        .iter()
        .zip(&families)
        .map(|(g, f)| match f {
            Some(f) => format!("{} (device ID suggests {})", g.label(), f.name()),
            None => format!("{} (device ID not in Rot's table)", g.label()),
        })
        .collect::<Vec<_>>()
        .join("\n");
    NvidiaOffer {
        choices,
        pick,
        details,
    }
}

#[derive(Clone, Debug)]
pub struct Effective {
    pub machine: Option<String>,
    pub laptop: bool,
    pub nvidia: Nvidia,
    pub bluetooth: bool,
    pub display: Option<(String, f64)>,
}

impl HardwareChoices {
    pub fn effective(&self, rec: &Recommendations, catalog: &Catalog, probe: &Probe) -> Effective {
        let machine = self
            .machine
            .clone()
            .unwrap_or_else(|| rec.machine.value.clone());
        let nvidia = self
            .nvidia
            .filter(|n| rec.nvidia.choices.contains(n))
            .unwrap_or(rec.nvidia.pick.value);
        let display = match self.display_scale {
            None => rec.display.value.clone(),
            Some(None) => None,
            Some(Some(scale)) => {
                internal_connector(catalog, machine.as_deref(), probe).map(|name| (name, scale))
            }
        };
        Effective {
            laptop: self.laptop.unwrap_or(rec.laptop.value),
            bluetooth: self.bluetooth.unwrap_or(rec.bluetooth.value),
            machine,
            nvidia,
            display,
        }
    }

    pub fn reconcile(&mut self, rec: &Recommendations) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some(n) = self.nvidia
            && !rec.nvidia.choices.contains(&n)
        {
            notes.push(format!(
                "Your NVIDIA choice \"{}\" no longer applies to the detected GPUs and was reset.",
                n.label()
            ));
            self.nvidia = None;
        }
        notes
    }
}

pub fn profile_display(catalog: &Catalog, machine: Option<&str>) -> Option<(String, f64)> {
    machine
        .and_then(|id| catalog.machine(id))
        .and_then(|m| m.internal_display.as_ref())
        .map(|d| (d.name.clone(), d.scale))
}

pub fn internal_connector(
    catalog: &Catalog,
    machine: Option<&str>,
    probe: &Probe,
) -> Option<String> {
    profile_display(catalog, machine)
        .map(|(name, _)| name)
        .or_else(|| {
            probe
                .displays
                .iter()
                .find(|d| d.internal && d.connected)
                .map(|d| d.connector.clone())
        })
}

pub fn detected_lines(probe: &Probe) -> Vec<(String, String)> {
    let mut v = Vec::new();
    v.push((
        "Platform".to_string(),
        match probe.platform {
            Some(p) => format!("{} ({})", p.name(), probe.system),
            None => format!("unsupported ({})", probe.system),
        },
    ));
    v.push((
        "Boot mode".to_string(),
        if probe.uefi {
            "UEFI".to_string()
        } else {
            "legacy BIOS".to_string()
        },
    ));
    v.push(("Machine".to_string(), probe.machine.description()));
    v.push((
        "CPU".to_string(),
        format!("{} ({} threads)", probe.cpu.model, probe.cpu.threads),
    ));
    if let Some(g) = &probe.apple_gpu {
        v.push(("GPU".to_string(), g.clone()));
    }
    for g in &probe.gpus {
        let driver = g
            .driver
            .as_deref()
            .map(|d| format!(", driver {d}"))
            .unwrap_or_default();
        v.push(("GPU".to_string(), format!("{}{driver}", g.label())));
    }
    for d in probe.connected_displays() {
        let mut s = d.connector.clone();
        if let Some(m) = &d.preferred_mode {
            s.push_str(&format!(" {m}"));
        }
        if let Some((w, h)) = d.size_mm {
            s.push_str(&format!(", {w}x{h} mm (EDID hint)"));
        }
        if d.internal {
            s.push_str(", built-in");
        }
        v.push(("Display".to_string(), s));
    }
    for n in &probe.net {
        let kind = if n.wireless { "Wi-Fi" } else { "Ethernet" };
        let mut s = format!("{} ({kind}", n.name);
        if let Some(d) = &n.driver {
            s.push_str(&format!(", driver {d}"));
        }
        if let Some(st) = &n.state {
            s.push_str(&format!(", {st}"));
        }
        s.push(')');
        v.push(("Network".to_string(), s));
    }
    let count = |k: InputKind| probe.inputs.iter().filter(|i| i.kind == k).count();
    let mut inputs = Vec::new();
    for (k, name) in [
        (InputKind::Keyboard, "keyboard"),
        (InputKind::Pointer, "pointer"),
        (InputKind::Touchpad, "touchpad"),
        (InputKind::Touchscreen, "touchscreen"),
    ] {
        let n = count(k);
        if n > 0 {
            inputs.push(format!("{n} {name}{}", if n > 1 { "s" } else { "" }));
        }
    }
    if !inputs.is_empty() {
        v.push(("Input".to_string(), inputs.join(", ")));
    }
    if !probe.batteries.is_empty() {
        v.push(("Battery".to_string(), probe.batteries.join(", ")));
    }
    if probe.lid {
        v.push(("Lid".to_string(), "lid switch present".to_string()));
    }
    if !probe.bluetooth.is_empty() {
        v.push(("Bluetooth".to_string(), probe.bluetooth.join(", ")));
    }
    for p in &probe.printers {
        v.push(("Printer".to_string(), p.clone()));
    }
    for s in &probe.scanners {
        v.push(("Imaging".to_string(), s.clone()));
    }
    v.push((
        "Virtualization".to_string(),
        if probe.kvm {
            "available".to_string()
        } else {
            "not detected".to_string()
        },
    ));
    let disks = probe.storage.disks.len();
    v.push((
        "Storage".to_string(),
        format!("{disks} disk{}", if disks == 1 { "" } else { "s" }),
    ));
    v
}
