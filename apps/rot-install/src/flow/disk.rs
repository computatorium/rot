use rot_core::fmt;
use rot_install::config::StorageChoice;
use rot_storage::inspect::system_partition;
use rot_storage::{EspChoice, Ids, Mode, Snapshot, alongside};
use rot_sys::hw::system::Platform;

use crate::engine::plan_choice;

pub struct Entry {
    pub label: String,
    pub heading: bool,
    pub detail: Vec<String>,
    pub choice: Option<StorageChoice>,
}

impl Entry {
    fn heading(t: &str) -> Entry {
        Entry {
            label: t.into(),
            heading: true,
            detail: Vec::new(),
            choice: None,
        }
    }

    fn refused(label: String, why: String) -> Entry {
        Entry {
            label,
            heading: false,
            detail: vec![why],
            choice: None,
        }
    }

    pub fn refusal(&self) -> String {
        format!(
            "Not possible: {}",
            self.detail.first().cloned().unwrap_or_default()
        )
    }
}

pub fn entries(snap: Option<&Snapshot>, error: Option<&str>, ids: &Ids) -> Vec<Entry> {
    let Some(snap) = snap else {
        return vec![Entry::refused(
            "The disks could not be read".into(),
            error.unwrap_or_default().to_string(),
        )];
    };
    let planned = |label: String, choice: StorageChoice| match plan_choice(&choice, ids, snap) {
        Ok(p) => Entry {
            label,
            heading: false,
            detail: p.describe(),
            choice: Some(choice),
        },
        Err(e) => Entry::refused(label, e),
    };
    let mut out = Vec::new();
    if snap.platform == Platform::AppleSilicon {
        out.push(Entry::heading("Space prepared by the Asahi installer"));
        for d in &snap.storage.disks {
            match rot_storage::plan::apple_regions(d) {
                Ok(rs) => {
                    for r in rs {
                        out.push(planned(
                            format!(
                                "{} free on {}",
                                fmt::bytes(r.sectors() * d.log_sec()),
                                d.dev.path
                            ),
                            StorageChoice::new(Mode::AppleFree {
                                region_start: Some(r.start),
                            }),
                        ));
                    }
                }
                Err(e) => out.push(Entry::refused(d.identity_line(), e.to_string())),
            }
        }
        return out;
    }
    out.push(Entry::heading("Erase a whole disk"));
    for d in &snap.storage.disks {
        out.push(planned(
            format!("Erase {}", d.identity_line()),
            StorageChoice::new(Mode::Erase {
                disk: d.stable_id(),
            }),
        ));
    }
    let sp = alongside::spaces(snap);
    out.push(Entry::heading("Next to the existing systems"));
    for s in &sp.spaces {
        out.push(planned(
            format!("{} on {}, up to {}", s.reason, s.disk, fmt::bytes(s.max)),
            StorageChoice::new(Mode::Alongside {
                disk: s.disk_id.clone(),
                target: s.target.clone(),
            }),
        ));
    }
    for u in &sp.unusable {
        out.push(Entry::refused(u.what.clone(), u.why.to_string()));
    }
    out.push(Entry::heading(
        "Prepared partitions (root is formatted, the ESP is reused)",
    ));
    let parts: Vec<_> = snap.storage.disks.iter().flat_map(|d| &d.parts).collect();
    for esp in parts.iter().filter(|p| p.is_esp_type()) {
        for root in parts
            .iter()
            .filter(|p| !p.is_esp_type() && !system_partition(p))
        {
            let (Some(ru), Some(eu)) = (&root.partuuid, &esp.partuuid) else {
                continue;
            };
            let mut c = StorageChoice::new(Mode::Manual { root: ru.clone() });
            c.esp = EspChoice::Reuse {
                partuuid: eu.clone(),
            };
            out.push(planned(
                format!("Root {} · ESP {}", root.describe(), esp.path),
                c,
            ));
        }
    }
    out
}
