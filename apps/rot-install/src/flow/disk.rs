use rot_core::fmt;
use rot_install::config::StorageChoice;
use rot_storage::inspect::system_partition;
use rot_storage::lsblk::Disk;
use rot_storage::{EspChoice, Ids, Mode, Snapshot, alongside};
use rot_sys::hw::system::Platform;

use crate::engine::plan_choice;

const UNREADABLE: &str = "The disks could not be read.";

pub struct Target {
    pub title: String,
    pub body: String,
    pub path: String,
    pub usage: Vec<(f32, f32)>,
    pub summary: String,
    pub warnings: Vec<String>,
    pub detail: Vec<String>,
    pub choice: StorageChoice,
}

pub struct Group {
    pub title: &'static str,
    pub body: &'static str,
    pub reason: &'static str,
    pub quiet: bool,
    pub targets: Vec<Target>,
}

impl Group {
    pub fn enabled(&self) -> bool {
        !self.targets.is_empty()
    }

    pub fn note(&self) -> &'static str {
        if self.enabled() {
            self.body
        } else {
            self.reason
        }
    }

    pub fn row(&self) -> String {
        format!("{}  ·  {}", self.title, self.note())
    }
}

impl Target {
    pub fn row(&self) -> String {
        format!("{}  ·  {}", self.title, self.body)
    }

    pub fn lines(&self) -> Vec<String> {
        let mut v = vec![self.summary.clone()];
        v.extend(self.warnings.iter().map(|w| format!("Warning: {w}")));
        v
    }
}

#[derive(Default)]
pub struct Choices {
    pub groups: Vec<Group>,
    pub kind: Option<usize>,
    pub disk: Option<usize>,
}

impl Choices {
    pub fn new(groups: Vec<Group>) -> Choices {
        let mut c = Choices {
            groups,
            kind: None,
            disk: None,
        };
        c.pick_kind(c.groups.iter().position(Group::enabled));
        c
    }

    pub fn pick_kind(&mut self, i: Option<usize>) {
        self.kind = i.filter(|i| self.groups.get(*i).is_some_and(Group::enabled));
        self.disk = self.group().filter(|g| g.targets.len() == 1).map(|_| 0);
    }

    pub fn pick_disk(&mut self, i: usize) {
        if self.group().is_some_and(|g| i < g.targets.len()) {
            self.disk = Some(i);
        }
    }

    pub fn group(&self) -> Option<&Group> {
        self.groups.get(self.kind?)
    }

    pub fn target(&self) -> Option<&Target> {
        self.group()?.targets.get(self.disk?)
    }
}

fn usage(d: &Disk) -> Vec<(f32, f32)> {
    let ls = d.log_sec();
    let total = (d.dev.size / ls).max(1) as f64;
    d.parts
        .iter()
        .filter_map(|p| p.sector_range(ls))
        .map(|(a, b)| {
            (
                (a as f64 / total) as f32,
                ((b + 1).saturating_sub(a) as f64 / total) as f32,
            )
        })
        .collect()
}

struct Site<'a> {
    snap: &'a Snapshot,
    ids: &'a Ids,
}

impl Site<'_> {
    fn target(
        &self,
        disk: &Disk,
        body: String,
        path: String,
        choice: StorageChoice,
    ) -> Option<Target> {
        let plan = plan_choice(&choice, self.ids, self.snap).ok()?;
        Some(Target {
            title: disk.name(),
            body,
            path,
            usage: usage(disk),
            summary: plan.summary(),
            warnings: plan.warnings.clone(),
            detail: plan.describe(),
            choice,
        })
    }
}

fn group(
    quiet: bool,
    title: &'static str,
    body: &'static str,
    reason: &'static str,
    targets: Vec<Target>,
) -> Group {
    Group {
        title,
        body,
        reason,
        quiet,
        targets,
    }
}

pub fn groups(snap: Option<&Snapshot>, ids: &Ids) -> Vec<Group> {
    let Some(snap) = snap else {
        let mut unreadable = layout(Vec::new(), Vec::new(), Vec::new());
        for g in &mut unreadable {
            g.reason = UNREADABLE;
        }
        return unreadable;
    };
    let site = Site { snap, ids };
    let disks: Vec<&Disk> = snap
        .storage
        .disks
        .iter()
        .filter(|d| d.installable())
        .collect();
    if snap.platform == Platform::AppleSilicon {
        let mut targets = Vec::new();
        for d in &disks {
            let Ok(regions) = rot_storage::plan::apple_regions(d) else {
                continue;
            };
            for r in regions {
                let choice = StorageChoice::new(Mode::AppleFree {
                    region_start: Some(r.start),
                });
                let body = format!("{} free", fmt::bytes(r.sectors() * d.log_sec()));
                targets.extend(site.target(d, body, d.dev.path.clone(), choice));
            }
        }
        return vec![group(
            false,
            "Use space prepared by the Asahi installer",
            "Installs Rot in the free space you set aside earlier.",
            "No space prepared by the Asahi installer was found.",
            targets,
        )];
    }
    let erase = disks
        .iter()
        .filter_map(|d| {
            let choice = StorageChoice::new(Mode::Erase {
                disk: d.stable_id(),
            });
            site.target(d, fmt::bytes(d.dev.size), d.dev.path.clone(), choice)
        })
        .collect();
    let sp = alongside::spaces(snap);
    let beside = sp
        .spaces
        .iter()
        .filter_map(|s| {
            let d = snap.storage.disk(&s.disk)?;
            let how = match &s.shrink {
                Some(k) if !k.label.is_empty() => format!(" by shrinking {}", k.label),
                Some(_) => " by shrinking a partition".into(),
                None => String::new(),
            };
            let body = format!(
                "{}  ·  {} available{how}",
                fmt::bytes(d.dev.size),
                fmt::bytes(s.max)
            );
            let choice = StorageChoice::new(Mode::Alongside {
                disk: s.disk_id.clone(),
                target: s.target.clone(),
            });
            site.target(d, body, s.disk.clone(), choice)
        })
        .collect();
    let parts: Vec<(&Disk, _)> = disks
        .iter()
        .flat_map(|d| d.parts.iter().map(move |p| (*d, p)))
        .collect();
    let mut prepared = Vec::new();
    for (_, esp) in parts.iter().filter(|(_, p)| p.is_esp_type()) {
        for (d, root) in parts
            .iter()
            .filter(|(_, p)| !p.is_esp_type() && !system_partition(p))
        {
            let (Some(ru), Some(eu)) = (&root.partuuid, &esp.partuuid) else {
                continue;
            };
            let mut choice = StorageChoice::new(Mode::Manual { root: ru.clone() });
            choice.esp = EspChoice::Reuse {
                partuuid: eu.clone(),
            };
            let Some(mut t) = site.target(
                d,
                fmt::bytes(root.size),
                format!("{} with {}", root.path, esp.path),
                choice,
            ) else {
                continue;
            };
            t.title = root.display_label();
            prepared.push(t);
        }
    }
    layout(erase, beside, prepared)
}

fn layout(erase: Vec<Target>, beside: Vec<Target>, prepared: Vec<Target>) -> Vec<Group> {
    vec![
        group(
            false,
            "Erase disk and install Rot",
            "Deletes everything on the chosen disk.",
            "No disk is available for installation.",
            erase,
        ),
        group(
            false,
            "Install alongside another system",
            "Keeps your existing systems. Uses free space, or shrinks a Windows or Linux partition to make room.",
            "There is no free space and no partition that can be shrunk.",
            beside,
        ),
        group(
            true,
            "Use prepared partitions",
            "For advanced users. Installs into a partition you created beforehand.",
            "Needs a boot partition and a separate partition prepared in advance.",
            prepared,
        ),
    ]
}
