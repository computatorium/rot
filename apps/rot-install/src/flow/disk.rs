use rot_core::fmt;
use rot_install::config::StorageChoice;
use rot_storage::inspect::system_partition;
use rot_storage::{EspChoice, Ids, Mode, Snapshot, alongside};
use rot_sys::hw::system::Platform;

use crate::engine::plan_choice;

const ERASE: &str = "Erase and install";
const ALONGSIDE: &str = "Install alongside";
const PREPARED: &str = "Use prepared partitions";
const ASAHI: &str = "Use space prepared by the Asahi installer";

pub struct Entry {
    pub heading: bool,
    pub title: String,
    pub sub: String,
    pub summary: String,
    pub warnings: Vec<String>,
    pub detail: Vec<String>,
    pub reason: Option<String>,
    pub choice: Option<StorageChoice>,
}

fn brief(why: &str) -> String {
    why.split(". ")
        .next()
        .unwrap_or(why)
        .trim_end_matches('.')
        .to_string()
}

impl Entry {
    fn heading(t: &str) -> Entry {
        Entry {
            heading: true,
            title: t.into(),
            sub: String::new(),
            summary: String::new(),
            warnings: Vec::new(),
            detail: Vec::new(),
            reason: None,
            choice: None,
        }
    }

    fn refused(title: String, action: &str, why: &str) -> Entry {
        Entry {
            heading: false,
            sub: format!("{action}  ·  {}", brief(why)),
            title,
            summary: String::new(),
            warnings: Vec::new(),
            detail: Vec::new(),
            reason: Some(why.to_string()),
            choice: None,
        }
    }

    pub fn label(&self) -> String {
        if self.heading {
            self.title.clone()
        } else {
            format!("{}  ·  {}", self.title, self.sub)
        }
    }

    pub fn refusal(&self) -> String {
        format!("Not possible: {}", self.reason.clone().unwrap_or_default())
    }

    pub fn lines(&self) -> Vec<String> {
        if let Some(r) = &self.reason {
            return vec![r.clone()];
        }
        let mut v = vec![self.summary.clone()];
        v.extend(self.warnings.iter().map(|w| format!("Warning: {w}")));
        v
    }
}

pub fn entries(snap: Option<&Snapshot>, error: Option<&str>, ids: &Ids) -> Vec<Entry> {
    let Some(snap) = snap else {
        return vec![Entry::refused(
            "The disks could not be read".into(),
            "Check the log",
            error.unwrap_or_default(),
        )];
    };
    let planned =
        |title: String, action: &str, place: String, choice: StorageChoice| match plan_choice(
            &choice, ids, snap,
        ) {
            Ok(p) => Entry {
                heading: false,
                title,
                sub: format!("{action}  ·  {place}"),
                summary: p.summary(),
                warnings: p.warnings.clone(),
                detail: p.describe(),
                reason: None,
                choice: Some(choice),
            },
            Err(e) => Entry::refused(title, action, &e),
        };
    let disks: Vec<_> = snap
        .storage
        .disks
        .iter()
        .filter(|d| d.installable())
        .collect();
    let mut out = Vec::new();
    if snap.platform == Platform::AppleSilicon {
        out.push(Entry::heading(ASAHI));
        for d in &disks {
            match rot_storage::plan::apple_regions(d) {
                Ok(rs) => {
                    for r in rs {
                        out.push(planned(
                            format!("{} free", fmt::bytes(r.sectors() * d.log_sec())),
                            ASAHI,
                            d.dev.path.clone(),
                            StorageChoice::new(Mode::AppleFree {
                                region_start: Some(r.start),
                            }),
                        ));
                    }
                }
                Err(e) => out.push(Entry::refused(
                    format!("{} ({})", d.name(), fmt::bytes(d.dev.size)),
                    ASAHI,
                    &e.to_string(),
                )),
            }
        }
        return out;
    }
    out.push(Entry::heading(ERASE));
    for d in &disks {
        out.push(planned(
            format!("{} ({})", d.name(), fmt::bytes(d.dev.size)),
            ERASE,
            d.dev.path.clone(),
            StorageChoice::new(Mode::Erase {
                disk: d.stable_id(),
            }),
        ));
    }
    let sp = alongside::spaces(snap);
    out.push(Entry::heading(ALONGSIDE));
    for s in &sp.spaces {
        let name = snap
            .storage
            .disk(&s.disk)
            .map_or_else(|| s.disk.clone(), |d| d.name());
        out.push(planned(
            format!("{name} ({} available)", fmt::bytes(s.max)),
            ALONGSIDE,
            format!("{}  ·  {}", s.disk, s.reason),
            StorageChoice::new(Mode::Alongside {
                disk: s.disk_id.clone(),
                target: s.target.clone(),
            }),
        ));
    }
    for u in &sp.unusable {
        out.push(Entry::refused(
            u.name.clone(),
            ALONGSIDE,
            &u.why.to_string(),
        ));
    }
    out.push(Entry::heading(PREPARED));
    let parts: Vec<_> = disks.iter().flat_map(|d| &d.parts).collect();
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
                format!("{} ({})", root.display_label(), fmt::bytes(root.size)),
                PREPARED,
                format!("{} with {}", root.path, esp.path),
                c,
            ));
        }
    }
    out
}
