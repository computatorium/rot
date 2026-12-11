use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::common::cancel::CancelToken;
use crate::common::fsutil::read_attr;
use crate::common::process::Cmd;

#[derive(Clone, Debug, Default)]
pub struct PciDevice {
    pub slot: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor_name: Option<String>,
    pub device_name: Option<String>,
    pub driver: Option<String>,
    pub boot_vga: bool,
}

impl PciDevice {
    pub fn label(&self) -> String {
        let name = match (&self.vendor_name, &self.device_name) {
            (Some(v), Some(d)) => format!("{v} {d}"),
            (Some(v), None) => v.clone(),
            _ => "PCI device".to_string(),
        };
        format!(
            "{name} [{:04x}:{:04x}] at {}",
            self.vendor_id, self.device_id, self.slot
        )
    }

    /// The NixOS/X.Org bus ID (`PCI:<bus>@<domain>:<device>:<function>`, decimal)
    /// of a sysfs slot `dddd:bb:dd.f`.
    pub fn bus_id(&self) -> Option<String> {
        let (domain, rest) = self.slot.split_once(':')?;
        let (bus, rest) = rest.split_once(':')?;
        let (device, function) = rest.split_once('.')?;
        let n = |s: &str| u32::from_str_radix(s, 16).ok();
        Some(format!(
            "PCI:{}@{}:{}:{}",
            n(bus)?,
            n(domain)?,
            n(device)?,
            n(function)?
        ))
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
        if fields.len() >= 4 {
            map.insert(fields[0].clone(), (fields[2].clone(), fields[3].clone()));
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

/// Display controllers (PCI base class 0x03) and network controllers
/// (class 0x02) that no kernel driver claimed.
pub fn pci(cancel: &CancelToken) -> (Vec<PciDevice>, Vec<PciDevice>) {
    let mut gpus = Vec::new();
    let mut unclaimed_net = Vec::new();
    for dev in sorted_dir("/sys/bus/pci/devices") {
        let class = read_attr(dev.join("class"))
            .and_then(|c| u32::from_str_radix(c.trim_start_matches("0x"), 16).ok())
            .unwrap_or(0);
        let driver = link_name(&dev.join("driver"));
        let target = match class >> 16 {
            0x03 => &mut gpus,
            0x02 if driver.is_none() => &mut unclaimed_net,
            _ => continue,
        };
        target.push(PciDevice {
            slot: dev
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            vendor_id: hex16(read_attr(dev.join("vendor"))).unwrap_or(0),
            device_id: hex16(read_attr(dev.join("device"))).unwrap_or(0),
            boot_vga: read_attr(dev.join("boot_vga")).as_deref() == Some("1"),
            driver,
            ..Default::default()
        });
    }
    if !gpus.is_empty() || !unclaimed_net.is_empty() {
        let names = lspci_names(cancel);
        for g in gpus.iter_mut().chain(unclaimed_net.iter_mut()) {
            if let Some((v, d)) = names.get(&g.slot) {
                g.vendor_name = Some(v.clone());
                g.device_name = Some(d.clone());
            }
        }
    }
    (gpus, unclaimed_net)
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
                let compat = fs::read(node.join("compatible"))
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
    let text = fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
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
        let preferred_mode = fs::read_to_string(dev.join("modes"))
            .ok()
            .and_then(|m| m.lines().next().map(str::to_string));
        let size_mm = fs::read(dev.join("edid"))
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
    if edid.len() < 128 || edid[0..8] != [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
        return None;
    }
    let (w, h) = (edid[21] as u32, edid[22] as u32);
    (w > 0 && h > 0).then_some((w * 10, h * 10))
}

/// One USB device with the classes of its interfaces.
pub struct UsbDev {
    pub id: String,
    pub name: String,
    pub classes: Vec<String>,
}

pub fn usb_devices() -> Vec<UsbDev> {
    let mut out = Vec::new();
    for dev in sorted_dir("/sys/bus/usb/devices") {
        let (Some(v), Some(p)) = (
            read_attr(dev.join("idVendor")),
            read_attr(dev.join("idProduct")),
        ) else {
            continue;
        };
        let id = format!("{}:{}", v.to_ascii_lowercase(), p.to_ascii_lowercase());
        let prefix = dev
            .file_name()
            .map(|n| format!("{}:", n.to_string_lossy()))
            .unwrap_or_default();
        let classes = sorted_dir(&dev.to_string_lossy())
            .into_iter()
            .filter(|i| {
                i.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
            })
            .filter_map(|i| read_attr(i.join("bInterfaceClass")))
            .collect();
        let name = read_attr(dev.join("product")).unwrap_or_else(|| format!("USB device {id}"));
        out.push(UsbDev { id, name, classes });
    }
    out
}

/// USB printers (interface class 07) and still-imaging devices (class 06).
pub fn usb_imaging(usb: &[UsbDev]) -> UsbImaging {
    let mut out = UsbImaging::default();
    for d in usb {
        let lname = d.name.to_ascii_lowercase();
        let list = if d.classes.iter().any(|c| c == "07") {
            &mut out.printers
        } else if d.classes.iter().any(|c| c == "06")
            // Multifunction devices expose scanning on a vendor interface; only the name hints at it.
            || lname.contains("scan")
            || lname.contains("mfp")
        {
            &mut out.scanners
        } else {
            continue;
        };
        if !list.contains(&d.name) {
            list.push(d.name.clone());
        }
    }
    out
}

/// Fingerprint readers that libfprint supports, from the ID list Rot installs at `list`.
/// `None` when the list is not available.
pub fn fingerprint_readers(usb: &[UsbDev], list: &Path) -> Option<Vec<String>> {
    let supported = fs::read_to_string(list).ok()?;
    let ids: Vec<&str> = supported.lines().map(str::trim).collect();
    Some(
        usb.iter()
            .filter(|d| ids.contains(&d.id.as_str()))
            .map(|d| format!("{} [{}]", d.name, d.id))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::PciDevice;

    #[test]
    fn bus_id_is_decimal() {
        let d = PciDevice {
            slot: "0000:0a:1f.3".to_string(),
            ..Default::default()
        };
        assert_eq!(d.bus_id().as_deref(), Some("PCI:10@0:31:3"));
    }
}
