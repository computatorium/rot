use rot_core::sysinfo::{self, Hardware, Status};

use super::Data;
use crate::model::{Action, Group, Item, Kind, Page};

pub const ID: &str = "about";

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct About {
    pub groups: Vec<(String, Vec<(String, String)>)>,
}

impl About {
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

    pub fn from_info(status: &Status, hw: &Hardware, meminfo: &str) -> About {
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut push = |title: &str, rows: Vec<(&str, Option<String>)>| {
            let rows: Vec<(String, String)> = rows
                .into_iter()
                .filter_map(|(k, v)| Some((k.to_string(), v?)))
                .collect();
            if !rows.is_empty() {
                groups.push((title.to_string(), rows));
            }
        };
        let some = |s: &str| Some(s.to_string());
        let list = |l: &[String]| (!l.is_empty()).then(|| l.join(", "));

        push(
            "System",
            vec![
                ("Operating system", some(&status.os)),
                ("Kernel", some(&status.kernel)),
                (
                    "Packages",
                    Some(format!(
                        "{} installed, {} explicit, {} foreign, {} orphaned",
                        status.packages, status.explicit, status.foreign, status.orphans
                    )),
                ),
                (
                    "Failed services",
                    Some(list(&status.failed_units).unwrap_or_else(|| "none".into())),
                ),
            ],
        );
        push(
            "Machine",
            vec![
                ("Model", some(&hw.machine)),
                ("Type", hw.chassis.map(String::from)),
                ("Platform", hw.platform.map(String::from)),
                ("Firmware", some(hw.firmware)),
                ("Virtualization", hw.virtualization.map(String::from)),
                ("SoC", hw.soc.as_ref().map(|s| s.name.clone())),
            ],
        );
        push(
            "Processor",
            vec![
                ("Model", some(&hw.cpu)),
                ("Threads", Some(hw.threads.to_string())),
            ],
        );
        push("Memory", vec![("Total", memory(meminfo))]);

        let mut gfx: Vec<(String, String)> = Vec::new();
        for (i, g) in hw.gpus.iter().enumerate() {
            let detail: Vec<String> = g
                .driver
                .iter()
                .map(|d| format!("driver {d}"))
                .chain(g.class.clone())
                .collect();
            let label = if hw.gpus.len() > 1 {
                format!("GPU {}", i + 1)
            } else {
                "GPU".to_string()
            };
            let text = if detail.is_empty() {
                g.name.clone()
            } else {
                format!("{} ({})", g.name, detail.join(", "))
            };
            gfx.push((label, text));
        }
        let rec = &hw.recommended;
        let groups_rec: Vec<String> = rec.groups.iter().cloned().collect();
        let aur: Vec<String> = rec.aur.iter().cloned().collect();
        gfx.extend(list(&groups_rec).map(|v| ("Recommended driver groups".to_string(), v)));
        gfx.extend(list(&aur).map(|v| ("Recommended from the AUR".to_string(), v)));
        gfx.extend(rec.notes.iter().map(|n| ("Note".to_string(), n.clone())));
        gfx.extend(
            hw.displays
                .iter()
                .map(|d| ("Display".to_string(), d.clone())),
        );
        if !gfx.is_empty() {
            groups.push(("Graphics".to_string(), gfx));
        }

        let devices: Vec<(String, String)> = [
            ("Network", &hw.network),
            ("Bluetooth", &hw.bluetooth),
            ("Battery", &hw.batteries),
        ]
        .into_iter()
        .flat_map(|(k, l)| l.iter().map(move |v| (k.to_string(), v.clone())))
        .collect();
        if !devices.is_empty() {
            groups.push(("Devices".to_string(), devices));
        }
        About { groups }
    }
}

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
    let status = sysinfo::status(false).map_err(|e| format!("{e:#}"))?;
    let hw = sysinfo::hardware().map_err(|e| format!("{e:#}"))?;
    let mem = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/meminfo"), 1 << 20)
        .unwrap_or_default();
    Ok(About::from_info(&status, &hw, &mem))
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
