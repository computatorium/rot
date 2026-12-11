use rot_core::fmt;
use rot_install::config::StorageChoice;
use rot_storage::inspect::system_partition;
use rot_storage::lsblk::Disk;
use rot_storage::{EspChoice, Ids, Mode, Snapshot, alongside};
use rot_sys::hw::system::Platform;

use crate::engine::offer;

const UNREADABLE: &str = "The disks could not be read.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Erase,
    Alongside,
    Prepared,
    AppleFree,
}

pub struct Planned {
    pub summary: String,
    pub warnings: Vec<String>,
    pub detail: Vec<String>,
}

pub struct Target {
    pub kind: Kind,
    pub disk: String,
    pub title: String,
    pub body: String,
    pub path: String,
    pub usage: Vec<(f32, f32)>,
    pub max_bytes: Option<u64>,
    pub note: Option<String>,
    pub choice: StorageChoice,
    pub plan: Result<Planned, String>,
}

impl Target {
    pub fn enabled(&self) -> bool {
        self.plan.is_ok()
    }

    pub fn refusal(&self) -> Option<&str> {
        self.plan.as_ref().err().map(String::as_str)
    }

    pub fn card_body(&self) -> String {
        match self.refusal() {
            Some(why) => format!("{}  ·  Not available: {why}", self.body),
            None => self.body.clone(),
        }
    }

    pub fn row(&self) -> String {
        format!("{}  ·  {}", self.title, self.card_body())
    }

    pub fn lines(&self) -> Vec<String> {
        match &self.plan {
            Ok(p) => {
                let mut v = vec![p.summary.clone()];
                v.extend(p.warnings.iter().map(|w| format!("Warning: {w}")));
                v
            }
            Err(why) => vec![format!("Not available: {why}")],
        }
    }
}

pub struct Group {
    pub title: &'static str,
    pub body: &'static str,
    pub reason: String,
    pub quiet: bool,
    pub targets: Vec<Target>,
}

impl Group {
    pub fn enabled(&self) -> bool {
        self.targets.iter().any(Target::enabled)
    }

    pub fn note(&self) -> &str {
        if self.enabled() {
            self.body
        } else {
            &self.reason
        }
    }

    pub fn row(&self) -> String {
        format!("{}  ·  {}", self.title, self.note())
    }
}

#[derive(Default)]
pub struct Choices {
    pub groups: Vec<Group>,
    pub kind: Option<usize>,
    pub disk: Option<usize>,
}

impl Choices {
    pub fn new(groups: Vec<Group>, kind: Option<usize>) -> Choices {
        let mut c = Choices {
            groups,
            kind: None,
            disk: None,
        };
        let first = c.groups.iter().position(Group::enabled);
        let keep = kind.filter(|k| c.groups.get(*k).is_some_and(Group::enabled));
        c.pick_kind(keep.or(first));
        c
    }

    pub fn pick_kind(&mut self, i: Option<usize>) {
        self.kind = i.filter(|i| self.groups.get(*i).is_some_and(Group::enabled));
        self.disk = self.group().and_then(|g| {
            let mut usable = g.targets.iter().enumerate().filter(|(_, t)| t.enabled());
            match (usable.next(), usable.next()) {
                (Some((i, _)), None) => Some(i),
                _ => None,
            }
        });
    }

    pub fn pick_disk(&mut self, i: usize) {
        if self
            .group()
            .and_then(|g| g.targets.get(i))
            .is_some_and(Target::enabled)
        {
            self.disk = Some(i);
        }
    }

    pub fn group(&self) -> Option<&Group> {
        self.groups.get(self.kind?)
    }

    pub fn target(&self) -> Option<&Target> {
        self.group()?
            .targets
            .get(self.disk?)
            .filter(|t| t.enabled())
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
    fn target(&self, kind: Kind, disk: &Disk, body: String, mut choice: StorageChoice) -> Target {
        let plan = offer(&mut choice, self.ids, self.snap).map(|p| Planned {
            summary: p.summary(),
            warnings: p
                .warnings
                .iter()
                .cloned()
                .chain(
                    p.risks
                        .iter()
                        .map(|r| format!("{} You confirm this on the review page.", r.describe())),
                )
                .collect(),
            detail: p.describe(),
        });
        Target {
            kind,
            disk: disk.dev.path.clone(),
            title: disk.name(),
            body,
            path: disk.dev.path.clone(),
            usage: usage(disk),
            max_bytes: None,
            note: None,
            choice,
            plan,
        }
    }
}

pub fn options(snap: &Snapshot, ids: &Ids) -> Vec<Target> {
    let site = Site { snap, ids };
    let disks: Vec<&Disk> = snap
        .storage
        .disks
        .iter()
        .filter(|d| d.installable())
        .collect();
    let mut out = Vec::new();
    if snap.platform == Platform::AppleSilicon {
        for d in &disks {
            let Ok(regions) = rot_storage::plan::apple_regions(d) else {
                continue;
            };
            for r in regions {
                let bytes = r.sectors() * d.log_sec();
                let choice = StorageChoice::new(Mode::AppleFree {
                    region_start: Some(r.start),
                });
                let mut t = site.target(
                    Kind::AppleFree,
                    d,
                    format!("{} free", fmt::bytes(bytes)),
                    choice,
                );
                t.max_bytes = Some(bytes);
                t.note = Some("space prepared by the Asahi installer".into());
                out.push(t);
            }
        }
        return out;
    }
    for d in &disks {
        let choice = StorageChoice::new(Mode::Erase {
            disk: d.stable_id(),
        });
        out.push(site.target(Kind::Erase, d, fmt::bytes(d.dev.size), choice));
    }
    for s in alongside::spaces(snap).spaces {
        let Some(d) = snap.storage.disk(&s.disk) else {
            continue;
        };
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
        let mut t = site.target(Kind::Alongside, d, body, choice);
        t.max_bytes = Some(s.max);
        t.note = Some(s.reason.clone());
        out.push(t);
    }
    let parts: Vec<(&Disk, _)> = disks
        .iter()
        .flat_map(|d| d.parts.iter().map(move |p| (*d, p)))
        .collect();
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
            let mut t = site.target(Kind::Prepared, d, fmt::bytes(root.size), choice);
            if t.enabled() {
                t.title = root.display_label();
                t.path = format!("{} with {}", root.path, esp.path);
                out.push(t);
            }
        }
    }
    out
}

fn refusals(targets: &[Target], fallback: &str) -> String {
    let why: Vec<String> = targets
        .iter()
        .filter_map(|t| t.refusal().map(|r| format!("{}: {r}", t.path)))
        .collect();
    if why.is_empty() {
        fallback.to_string()
    } else {
        why.join("\n")
    }
}

fn group(
    quiet: bool,
    title: &'static str,
    body: &'static str,
    reason: &str,
    targets: Vec<Target>,
) -> Group {
    Group {
        title,
        body,
        reason: refusals(&targets, reason),
        quiet,
        targets,
    }
}

pub fn groups(snap: Option<&Snapshot>, ids: &Ids) -> Vec<Group> {
    let Some(snap) = snap else {
        return vec![
            group(false, ERASE.0, ERASE.1, UNREADABLE, Vec::new()),
            group(false, ALONGSIDE.0, ALONGSIDE.1, UNREADABLE, Vec::new()),
            group(true, PREPARED.0, PREPARED.1, UNREADABLE, Vec::new()),
        ];
    };
    let mut all = options(snap, ids);
    let mut take = |k: Kind| -> Vec<Target> {
        let (these, rest) = std::mem::take(&mut all)
            .into_iter()
            .partition(|t| t.kind == k);
        all = rest;
        these
    };
    if snap.platform == Platform::AppleSilicon {
        return vec![group(
            false,
            "Use space prepared by the Asahi installer",
            "Installs Rot in the free space you set aside earlier.",
            "No space prepared by the Asahi installer was found.",
            take(Kind::AppleFree),
        )];
    }
    let unusable: Vec<String> = alongside::spaces(snap)
        .unusable
        .iter()
        .map(|u| format!("{}: {}", u.name, u.why))
        .collect();
    let mut beside = group(
        false,
        ALONGSIDE.0,
        ALONGSIDE.1,
        "There is no free space and no partition that can be shrunk.",
        take(Kind::Alongside),
    );
    if !beside.enabled() && !unusable.is_empty() {
        beside.reason = unusable.join("\n");
    }
    vec![
        group(
            false,
            ERASE.0,
            ERASE.1,
            "No disk is connected that Rot can install on (at least 1 GiB, writable).",
            take(Kind::Erase),
        ),
        beside,
        group(
            true,
            PREPARED.0,
            PREPARED.1,
            "Needs a boot partition and a separate partition prepared in advance.",
            take(Kind::Prepared),
        ),
    ]
}

const ERASE: (&str, &str) = (
    "Erase disk and install Rot",
    "Deletes everything on the chosen disk.",
);

const ALONGSIDE: (&str, &str) = (
    "Install alongside another system",
    "Keeps your existing systems. Uses free space, or shrinks a Windows or Linux partition to make room.",
);

const PREPARED: (&str, &str) = (
    "Use prepared partitions",
    "For advanced users. Installs into a partition you created beforehand.",
);
