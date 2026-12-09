//! About: `rot status --json` and `rot hardware --json` as compact
//! key/value groups, plus memory from `/proc/meminfo`.

use serde_json::Value;

use super::Data;
use crate::model::{Action, Group, Item, Kind, Page};

pub const ID: &str = "about";

/// Groups of (label, value), in display order.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct About {
    pub groups: Vec<(String, Vec<(String, String)>)>,
}

impl About {
    /// Plain text for the clipboard, one `Label: value` per line.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (title, rows) in &self.groups {
            out.push_str(&format!("{title}\n"));
            for (k, v) in rows {
                out.push_str(&format!("  {k}: {v}\n"));
            }
        }
        out
    }

    pub fn from_json(status: &Value, hw: &Value, meminfo: &str) -> About {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64);
        let list = |v: &Value, k: &str| -> Vec<String> {
            v.get(k)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut push = |title: &str, rows: Vec<(String, String)>| {
            if !rows.is_empty() {
                groups.push((title.to_string(), rows));
            }
        };
        let row = |k: &str, v: Option<String>| v.map(|v| (k.to_string(), v));

        push(
            "System",
            [
                row("Operating system", s(status, "os")),
                row("Kernel", s(status, "kernel")),
                row(
                    "Packages",
                    n(status, "packages").map(|p| {
                        format!(
                            "{p} installed, {} explicit, {} foreign, {} orphaned",
                            n(status, "explicit").unwrap_or(0),
                            n(status, "foreign").unwrap_or(0),
                            n(status, "orphans").unwrap_or(0)
                        )
                    }),
                ),
                row(
                    "Failed services",
                    Some(match list(status, "failed_units") {
                        f if f.is_empty() => "none".to_string(),
                        f => f.join(", "),
                    }),
                ),
            ]
            .into_iter()
            .flatten()
            .collect(),
        );

        let mut machine = vec![
            row("Model", s(hw, "machine")),
            row("Type", s(hw, "chassis")),
            row("Platform", s(hw, "platform")),
            row(
                "Firmware",
                s(hw, "firmware").or_else(|| s(status, "firmware")),
            ),
            row("Virtualization", s(hw, "virtualization")),
        ];
        if let Some(soc) = hw.get("soc").filter(|v| !v.is_null()) {
            machine.push(row("SoC", s(soc, "name").or_else(|| s(soc, "compatible"))));
        }
        push("Machine", machine.into_iter().flatten().collect());

        push(
            "Processor",
            [
                row("Model", s(hw, "cpu")),
                row("Threads", n(hw, "threads").map(|t| t.to_string())),
            ]
            .into_iter()
            .flatten()
            .collect(),
        );

        push(
            "Memory",
            memory(meminfo)
                .map(|m| ("Total".to_string(), m))
                .into_iter()
                .collect(),
        );

        let mut gfx = Vec::new();
        if let Some(gpus) = hw.get("gpus").and_then(Value::as_array) {
            for (i, g) in gpus.iter().enumerate() {
                let mut detail: Vec<String> = Vec::new();
                if let Some(d) = s(g, "driver") {
                    detail.push(format!("driver {d}"));
                }
                if let Some(c) = s(g, "class") {
                    detail.push(c);
                }
                let name = s(g, "name").unwrap_or_else(|| "unknown".into());
                let label = if gpus.len() > 1 {
                    format!("GPU {}", i + 1)
                } else {
                    "GPU".to_string()
                };
                gfx.push((
                    label,
                    if detail.is_empty() {
                        name
                    } else {
                        format!("{name} ({})", detail.join(", "))
                    },
                ));
            }
        }
        if let Some(rec) = hw.get("recommended") {
            let groups_rec = list(rec, "groups");
            if !groups_rec.is_empty() {
                gfx.push(("Recommended driver groups".into(), groups_rec.join(", ")));
            }
            let aur = list(rec, "aur");
            if !aur.is_empty() {
                gfx.push(("Recommended from the AUR".into(), aur.join(", ")));
            }
            for note in list(rec, "notes") {
                gfx.push(("Note".into(), note));
            }
        }
        for d in list(hw, "displays") {
            gfx.push(("Display".into(), d));
        }
        push("Graphics", gfx);

        let mut other = Vec::new();
        for k in list(hw, "network") {
            other.push(("Network".to_string(), k));
        }
        for k in list(hw, "bluetooth") {
            other.push(("Bluetooth".to_string(), k));
        }
        for k in list(hw, "batteries") {
            other.push(("Battery".to_string(), k));
        }
        push("Devices", other);
        About { groups }
    }
}

/// "15.6 GiB" from the `MemTotal` line of `/proc/meminfo`.
pub fn memory(meminfo: &str) -> Option<String> {
    let kb: u64 = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(rot_core::fmt::kib(kb))
}

pub fn load() -> Result<About, String> {
    let status = crate::sys::rot_json(&["status"])?;
    let hw = crate::sys::rot_json(&["hardware"])?;
    let mem = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/meminfo"), 1 << 20)
        .unwrap_or_default();
    Ok(About::from_json(&status, &hw, &mem))
}

pub fn page(data: &Data) -> Page {
    let mut groups = Vec::new();
    match &data.about {
        None => groups.push(Group::new(
            "System",
            vec![Item::new(
                "about.loading",
                "Status",
                Kind::Value("Reading…".into()),
            )],
        )),
        Some(Err(e)) => groups.push(Group::new(
            "System",
            vec![Item::new("about.error", "Status", Kind::Value(e.clone()))],
        )),
        Some(Ok(a)) => {
            for (gi, (title, rows)) in a.groups.iter().enumerate() {
                groups.push(Group::new(
                    title.clone(),
                    rows.iter()
                        .enumerate()
                        .map(|(i, (k, v))| {
                            Item::new(format!("about.{gi}.{i}"), k.clone(), Kind::Value(v.clone()))
                                .keywords([v.clone()])
                        })
                        .collect(),
                ));
            }
        }
    }
    groups.push(Group::new(
        "Report",
        vec![
            Item::new(
                "about.copy",
                "Copy system information",
                Kind::Action {
                    action: Action::CopyAbout,
                    button: "Copy".into(),
                },
            )
            .describe("Puts this page on the clipboard as text, for bug reports.")
            .keywords(["clipboard", "bug report", "version", "specs"]),
        ],
    ));
    Page {
        id: ID,
        title: "About",
        keywords: &[
            "system", "hardware", "kernel", "cpu", "gpu", "memory", "version",
        ],
        groups,
    }
}

