use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::cancel::CancelToken;
use crate::fsutil::read_attr;
use crate::process::Cmd;

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub slot: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor_name: Option<String>,
    pub device_name: Option<String>,
    pub driver: Option<String>,
    pub boot_vga: bool,
}

impl Gpu {
    pub fn label(&self) -> String {
        let name = match (&self.vendor_name, &self.device_name) {
            (Some(v), Some(d)) => format!("{v} {d}"),
            (Some(v), None) => v.clone(),
            _ => "display controller".to_string(),
        };
        format!(
            "{name} [{:04x}:{:04x}] at {}",
            self.vendor_id, self.device_id, self.slot
        )
    }

    /// The marketing name lspci puts in brackets, else the device name.
    pub fn short_name(&self) -> String {
        match self.device_name.as_deref() {
            Some(d) => d
                .split_once('[')
                .and_then(|(_, rest)| rest.split_once(']'))
                .map(|(inner, _)| inner.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| d.to_string()),
            None => format!("device {:04x}", self.device_id),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NetDev {
    pub name: String,
    pub wireless: bool,
    pub driver: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Keyboard,
    Pointer,
    Touchpad,
    Touchscreen,
    LidSwitch,
    Other,
}

#[derive(Clone, Debug)]
pub struct InputDev {
    pub name: String,
    pub kind: InputKind,
}

#[derive(Clone, Debug, Default)]
pub struct DisplayOut {
    pub connector: String,
    pub connected: bool,
    pub internal: bool,
    pub preferred_mode: Option<String>,
    /// Physical image size from EDID in millimetres (a hint only).
    pub size_mm: Option<(u32, u32)>,
}

impl DisplayOut {
    pub fn ppi_hint(&self) -> Option<f64> {
        let (w_mm, _) = self.size_mm?;
        let mode = self.preferred_mode.as_deref()?;
        let w_px: f64 = mode.split('x').next()?.trim().parse().ok()?;
        (w_mm > 0).then(|| w_px / (w_mm as f64 / 25.4))
    }
}

#[derive(Clone, Debug, Default)]
pub struct UsbImaging {
    pub printers: Vec<String>,
    pub scanners: Vec<String>,
}

fn link_name(p: &Path) -> Option<String> {
    fs::read_link(p)
        .ok()
        .and_then(|t| t.file_name().map(|n| n.to_string_lossy().into_owned()))
}

fn hex16(s: Option<String>) -> Option<u16> {
    let s = s?;
    u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

fn sorted_dir(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Parse `lspci -mm -D` lines into slot -> (vendor, device) names.
fn lspci_names(cancel: &CancelToken) -> BTreeMap<String, (String, String)> {
    let mut map = BTreeMap::new();
    let Ok(cmd) = Cmd::tool("lspci") else {
        return map;
    };
    let Ok(out) = cmd.args(["-mm", "-D"]).capture(cancel) else {
        return map;
    };
    if !out.success() {
        return map;
    }
    for line in out.stdout_str().lines() {
        let fields = split_quoted(line);
        if let [a, _, c, d, ..] = fields.as_slice() {
            map.insert(a.clone(), (c.clone(), d.clone()));
        }
    }
    map
}

fn split_quoted(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut field = String::new();
        if c == '"' {
            chars.next();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                field.push(c);
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                field.push(c);
                chars.next();
            }
        }
        out.push(field);
    }
    out
}

pub fn gpus(cancel: &CancelToken) -> Vec<Gpu> {
    let mut gpus = Vec::new();
    for dev in sorted_dir("/sys/bus/pci/devices") {
        let class = read_attr(dev.join("class")).unwrap_or_default();
        // PCI base class 0x03: display controllers.
        if !class.trim_start_matches("0x").starts_with("03") {
            continue;
        }
        let slot = dev
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        gpus.push(Gpu {
            vendor_id: hex16(read_attr(dev.join("vendor"))).unwrap_or(0),
            device_id: hex16(read_attr(dev.join("device"))).unwrap_or(0),
            driver: link_name(&dev.join("driver")),
            boot_vga: read_attr(dev.join("boot_vga")).as_deref() == Some("1"),
            slot,
            ..Default::default()
        });
    }
    if !gpus.is_empty() {
        let names = lspci_names(cancel);
        for g in &mut gpus {
            if let Some((v, d)) = names.get(&g.slot) {
                g.vendor_name = Some(v.clone());
                g.device_name = Some(d.clone());
            }
        }
    }
    gpus
}

pub fn apple_gpu() -> Option<String> {
    for soc in sorted_dir("/proc/device-tree") {
        let Some(name) = soc.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if !name.starts_with("soc") {
            continue;
        }
        for node in sorted_dir(&soc.to_string_lossy()) {
            let n = node
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if n.starts_with("gpu@") {
                let compat = crate::fsutil::read_bytes_capped(&node.join("compatible"), 1 << 12)
                    .map(|b| {
                        b.split(|&c| c == 0)
                            .filter(|s| !s.is_empty())
                            .map(|s| String::from_utf8_lossy(s).into_owned())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                return Some(if compat.is_empty() {
                    "Apple GPU".to_string()
                } else {
                    format!("Apple GPU ({compat})")
                });
            }
        }
    }
    None
}

pub fn network() -> Vec<NetDev> {
    let mut out = Vec::new();
    for dev in sorted_dir("/sys/class/net") {
        let name = dev
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name == "lo" {
            continue;
        }
        if !dev.join("device").exists() {
            continue;
        }
        out.push(NetDev {
            wireless: dev.join("wireless").exists() || dev.join("phy80211").exists(),
            driver: link_name(&dev.join("device/driver")),
            state: read_attr(dev.join("operstate")),
            name,
        });
    }
    out
}

pub fn inputs() -> Vec<InputDev> {
    let text = crate::fsutil::read_capped(Path::new("/proc/bus/input/devices"), 1 << 20)
        .unwrap_or_default();
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut name = None;
        let mut handlers = String::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("N: Name=") {
                name = Some(rest.trim().trim_matches('"').to_string());
            } else if let Some(rest) = line.strip_prefix("H: Handlers=") {
                handlers = rest.to_string();
            }
        }
        let Some(name) = name else { continue };
        let lname = name.to_ascii_lowercase();
        let kind = if lname.contains("lid") {
            InputKind::LidSwitch
        } else if lname.contains("touchpad") || lname.contains("trackpad") {
            InputKind::Touchpad
        } else if lname.contains("touchscreen") {
            InputKind::Touchscreen
        } else if handlers.split_whitespace().any(|h| h.starts_with("mouse")) {
            InputKind::Pointer
        } else if handlers.split_whitespace().any(|h| h == "kbd")
            && !lname.contains("power button")
            && !lname.contains("sleep button")
            && !lname.contains("video bus")
            && !lname.contains("hotkey")
        {
            InputKind::Keyboard
        } else {
            InputKind::Other
        };
        out.push(InputDev { name, kind });
    }
    out
}

/// System batteries, not those of peripherals such as mice.
pub fn batteries() -> Vec<String> {
    sorted_dir("/sys/class/power_supply")
        .into_iter()
        .filter(|p| read_attr(p.join("type")).as_deref() == Some("Battery"))
        .filter(|p| read_attr(p.join("scope")).as_deref() != Some("Device"))
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

pub fn acpi_lid() -> bool {
    fs::read_dir("/proc/acpi/button/lid")
        .map(|mut rd| rd.next().is_some())
        .unwrap_or(false)
}

pub fn bluetooth() -> Vec<String> {
    sorted_dir("/sys/class/bluetooth")
        .into_iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| n.starts_with("hci") && !n.contains(':'))
        .collect()
}

pub fn displays() -> Vec<DisplayOut> {
    let mut out = Vec::new();
    for dev in sorted_dir("/sys/class/drm") {
        let name = dev
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some((card, connector)) = name.split_once('-') else {
            continue;
        };
        if !card.starts_with("card") || !dev.join("status").exists() {
            continue;
        }
        let connected = read_attr(dev.join("status")).as_deref() == Some("connected");
        let preferred_mode = crate::fsutil::read_capped(&dev.join("modes"), 1 << 16)
            .ok()
            .and_then(|m| m.lines().next().map(str::to_string));
        let size_mm = crate::fsutil::read_bytes_capped(&dev.join("edid"), 1 << 16)
            .ok()
            .and_then(|e| edid_size_mm(&e));
        let internal = ["eDP", "LVDS", "DSI"]
            .iter()
            .any(|p| connector.starts_with(p));
        out.push(DisplayOut {
            connector: connector.to_string(),
            connected,
            internal,
            preferred_mode,
            size_mm,
        });
    }
    out
}

/// Maximum image size from an EDID base block (bytes 21 and 22, in cm).
fn edid_size_mm(edid: &[u8]) -> Option<(u32, u32)> {
    if edid.len() < 128 || edid.get(0..8)? != [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
        return None;
    }
    let (w, h) = (*edid.get(21)? as u32, *edid.get(22)? as u32);
    (w > 0 && h > 0).then_some((w * 10, h * 10))
}

/// USB printers (interface class 07) and still-imaging devices (class 06).
pub fn usb_imaging() -> UsbImaging {
    let mut out = UsbImaging::default();
    for iface in sorted_dir("/sys/bus/usb/devices") {
        let Some(class) = read_attr(iface.join("bInterfaceClass")) else {
            continue;
        };
        let dev = iface.parent().map(Path::to_path_buf).unwrap_or_default();
        let dev = if dev.join("idVendor").exists() {
            dev
        } else {
            // Interfaces are links into their USB device's directory.
            fs::canonicalize(&iface)
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_default()
        };
        let product = read_attr(dev.join("product"))
            .or_else(|| {
                let v = read_attr(dev.join("idVendor"))?;
                let p = read_attr(dev.join("idProduct"))?;
                Some(format!("USB device {v}:{p}"))
            })
            .unwrap_or_else(|| "USB device".into());
        match class.as_str() {
            "07" => {
                if !out.printers.contains(&product) {
                    out.printers.push(product);
                }
            }
            "06" => {
                if !out.scanners.contains(&product) {
                    out.scanners.push(product);
                }
            }
            _ => {
                // Multifunction devices expose scanning on a vendor interface; only the name hints at it.
                let l = product.to_ascii_lowercase();
                if (l.contains("scan") || l.contains("mfp")) && !out.scanners.contains(&product) {
                    out.scanners.push(product);
                }
            }
        }
    }
    out
}
