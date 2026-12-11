use rot_core::fmt;
use rot_storage::{Ids, Mode, Snapshot, alongside};
use serde::Serialize;

use crate::flow::disk::{self, Kind};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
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

pub struct Report {
    pub disks: Vec<Disk>,
    pub unusable: Vec<(String, String)>,
    pub platform: &'static str,
    pub firmware: &'static str,
}

pub fn report(snap: &Snapshot, ids: &Ids) -> Report {
    let options = disk::options(snap, ids);
    let disks = snap
        .storage
        .disks
        .iter()
        .filter(|d| d.installable())
        .map(|d| Disk {
            stable_id: d.stable_id(),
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
            targets: options
                .iter()
                .filter(|t| t.disk == d.dev.path && t.kind != Kind::Prepared)
                .map(|t| Target {
                    mode: t.choice.mode.clone(),
                    max_bytes: t.max_bytes,
                    note: t.note.clone(),
                    refused: t.refusal().map(str::to_string),
                })
                .collect(),
            identity: d.identity_line(),
        })
        .collect();
    Report {
        disks,
        unusable: alongside::spaces(snap)
            .unusable
            .iter()
            .map(|u| (u.what.clone(), u.why.to_string()))
            .collect(),
        platform: snap.platform.id(),
        firmware: snap.firmware.id(),
    }
}

fn inline(mode: &Mode) -> String {
    toml::Value::try_from(mode).map_or_else(|_| String::new(), |v| v.to_string())
}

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
            if let Some(why) = &t.refused {
                println!("        not possible now: {why}");
            }
        }
    }
    for (what, why) in &r.unusable {
        println!("\nNot usable: {what}: {why}");
    }
}
