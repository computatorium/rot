//! `rot-install --list-disks`: the disks with their stable ids and every
//! place Rot could go, as text or (`--json`) one array of disks.
//!
//! JSON, one object per disk (adding fields is compatible):
//! `stable_id`, `path`, `model`?, `serial`?, `size_bytes`, `boot_medium`,
//! `parts` (`path`, `size_bytes`, `partuuid`?, `fstype`?, `label`?,
//! `description`) and `targets`: each has `mode`, the exact value for
//! `[storage] mode` in the installer configuration, plus `max_bytes`? and
//! `note`?. Reasons a place cannot be used are in the text output only.

use rot_core::fmt;
use rot_storage::{Mode, Snapshot, alongside};
use rot_sys::hw::system::Platform;
use serde::Serialize;

#[derive(Serialize)]
pub struct Part {
    pub path: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partuuid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub description: String,
}

#[derive(Serialize)]
pub struct Target {
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Serialize)]
pub struct Disk {
    pub stable_id: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    pub size_bytes: u64,
    pub boot_medium: bool,
    pub parts: Vec<Part>,
    pub targets: Vec<Target>,
    #[serde(skip)]
    pub identity: String,
}

/// What the text output adds: places that cannot be used, and the platform.
pub struct Report {
    pub disks: Vec<Disk>,
    pub unusable: Vec<(String, String)>,
    pub platform: &'static str,
    pub firmware: &'static str,
}

pub fn report(snap: &Snapshot) -> Report {
    let spaces = alongside::spaces(snap);
    let disks = snap
        .storage
        .disks
        .iter()
        .map(|d| {
            let id = d.stable_id();
            let mut targets = vec![Target {
                mode: Mode::Erase { disk: id.clone() },
                max_bytes: None,
                note: None,
            }];
            for s in spaces.spaces.iter().filter(|s| s.disk_id == id) {
                targets.push(Target {
                    mode: Mode::Alongside {
                        disk: s.disk_id.clone(),
                        target: s.target.clone(),
                    },
                    max_bytes: Some(s.max),
                    note: Some(s.reason.to_string()),
                });
            }
            if snap.platform == Platform::AppleSilicon
                && let Ok(regions) = rot_storage::plan::apple_regions(d)
            {
                for r in regions {
                    targets.push(Target {
                        mode: Mode::AppleFree {
                            region_start: Some(r.start),
                        },
                        max_bytes: Some(r.sectors() * d.log_sec()),
                        note: Some("space prepared by the Asahi installer".into()),
                    });
                }
            }
            Disk {
                stable_id: id,
                path: d.dev.path.clone(),
                model: d.dev.model.clone(),
                serial: d.dev.serial.clone(),
                size_bytes: d.dev.size,
                boot_medium: snap.boot_disk.as_deref() == Some(d.dev.kname.as_str()),
                parts: d
                    .parts
                    .iter()
                    .map(|p| Part {
                        path: p.path.clone(),
                        size_bytes: p.size,
                        partuuid: p.partuuid.clone(),
                        fstype: p.fstype.clone(),
                        label: p.label.clone().or_else(|| p.partlabel.clone()),
                        description: p.describe(),
                    })
                    .collect(),
                targets,
                identity: d.identity_line(),
            }
        })
        .collect();
    Report {
        disks,
        unusable: spaces
            .unusable
            .iter()
            .map(|u| (u.what.clone(), u.why.to_string()))
            .collect(),
        platform: snap.platform.id(),
        firmware: snap.firmware.id(),
    }
}

/// `{ kind = "erase", disk = "…" }`, the form used in the configuration file.
fn inline(mode: &Mode) -> String {
    toml::Value::try_from(mode).map_or_else(|_| String::new(), |v| v.to_string())
}

/// The text output.
pub fn print(r: &Report, root: bool) {
    println!(
        "Platform {}, firmware {}{}.",
        r.platform,
        r.firmware,
        if root {
            ""
        } else {
            " (not root: partitions were not inspected, so next-to-existing modes are not offered)"
        }
    );
    for d in &r.disks {
        println!(
            "\n{}{}",
            d.identity,
            if d.boot_medium {
                "  (the installer's own medium)"
            } else {
                ""
            }
        );
        for p in &d.parts {
            println!(
                "  part  {}  PARTUUID {}",
                p.description,
                p.partuuid.as_deref().unwrap_or("-")
            );
        }
        for t in &d.targets {
            let what = match (&t.mode, t.max_bytes) {
                (Mode::Erase { .. }, _) => "erase".to_string(),
                (Mode::Alongside { .. }, Some(max)) => format!(
                    "next to existing systems: {} (up to {})",
                    t.note.as_deref().unwrap_or(""),
                    fmt::bytes(max)
                ),
                (_, Some(max)) => format!(
                    "{} ({})",
                    t.note.as_deref().unwrap_or("free space"),
                    fmt::bytes(max)
                ),
                _ => String::new(),
            };
            println!("  mode  {what}\n        mode = {}", inline(&t.mode));
        }
    }
    for (what, why) in &r.unusable {
        println!("\nNot usable: {what}: {why}");
    }
}

