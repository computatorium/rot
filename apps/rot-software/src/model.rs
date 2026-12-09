//! Pure parts of Rot Software: parsing pacman's output, previews, argument
//! vectors and the install state of catalog groups. Nothing here runs a
//! command, so all of it is tested on fixtures.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use rot_core::catalog::{Group, Source};
use rot_core::pacman::{Transaction, Update};
use rot_sys::process::shell_quote;

/// Shown wherever an AUR package is listed or offered.
pub const AUR_MARK: &str = "AUR \u{2014} user-maintained, unreviewed";

// ── previews ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Install,
    Upgrade,
    Remove,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Install => "install",
            Kind::Upgrade => "upgrade",
            Kind::Remove => "remove",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub repo: String,
    /// Download size for installs and upgrades, installed size for removals.
    pub size: u64,
}

/// Parse `pacman ... --print --print-format '%n %v %r %s'`. `installed`
/// tells upgrades from new installs; `remove` marks a removal preview.
pub fn parse_preview(out: &str, remove: bool, installed: &BTreeSet<String>) -> Vec<Change> {
    out.lines()
        .filter_map(|l| {
            let &[name, version, repo, size] =
                l.split_whitespace().collect::<Vec<&str>>().as_slice()
            else {
                return None;
            };
            let kind = if remove {
                Kind::Remove
            } else if installed.contains(name) {
                Kind::Upgrade
            } else {
                Kind::Install
            };
            Some(Change {
                kind,
                name: name.into(),
                version: version.into(),
                repo: repo.into(),
                size: size.parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Upgrades from `checkupdates` (a fresh private sync copy) win over the
/// preview, which reads the system's possibly older sync database.
pub fn merge_upgrades(mut rows: Vec<Change>, fresh: &[Update]) -> Vec<Change> {
    for u in fresh {
        match rows.iter_mut().find(|c| c.name == u.name) {
            Some(c) => {
                c.version = u.to.clone();
                c.kind = Kind::Upgrade;
            }
            None => rows.push(Change {
                kind: Kind::Upgrade,
                name: u.name.clone(),
                version: u.to.clone(),
                repo: "?".into(),
                size: 0,
            }),
        }
    }
    rows
}

pub fn count(rows: &[Change], k: Kind) -> usize {
    rows.iter().filter(|c| c.kind == k).count()
}

pub fn summary(rows: &[Change]) -> String {
    let dl: u64 = rows
        .iter()
        .filter(|c| c.kind != Kind::Remove)
        .map(|c| c.size)
        .sum();
    let freed: u64 = rows
        .iter()
        .filter(|c| c.kind == Kind::Remove)
        .map(|c| c.size)
        .sum();
    let mut parts = Vec::new();
    for k in [Kind::Install, Kind::Upgrade, Kind::Remove] {
        let n = count(rows, k);
        if n > 0 {
            parts.push(format!("{n} to {}", k.label()));
        }
    }
    let mut s = parts.join(", ");
    if dl > 0 {
        s.push_str(&format!("; download {}", rot_core::fmt::bytes(dl)));
    }
    if freed > 0 {
        s.push_str(&format!("; frees {}", rot_core::fmt::bytes(freed)));
    }
    s
}

// ── argument vectors ────────────────────────────────────────────────────

/// Install through pacman or, when updates are pending, together with a
/// full upgrade: Arch does not support installing against a stale database.
pub fn install_transaction(names: Vec<String>, updates_pending: bool) -> Transaction {
    if updates_pending {
        Transaction::Upgrade { install: names }
    } else {
        Transaction::Install(names)
    }
}

/// The privileged command: pkexec, pacman, non-interactive and without
/// progress bars (the log pane is not a terminal).
pub fn privileged_argv(t: &Transaction) -> Result<Vec<String>> {
    t.validate()?;
    let mut a = vec!["pkexec".to_string()];
    a.extend(t.argv_with(true, &["--noprogressbar"]));
    Ok(a)
}

/// What to run by hand when pkexec is missing.
pub fn manual_command(t: &Transaction) -> Result<String> {
    t.validate()?;
    let a = t.argv(false);
    Ok(format!(
        "sudo {}",
        a.iter()
            .map(|s| shell_quote(s))
            .collect::<Vec<_>>()
            .join(" ")
    ))
}

/// `paru -S -- names` (run in the user's terminal): paru shows each
/// PKGBUILD for review.
pub fn paru_argv(names: &[String]) -> Result<Vec<String>> {
    if names.is_empty() {
        bail!("no packages given");
    }
    if let Some(n) = names
        .iter()
        .find(|n| !rot_core::catalog::valid_package_name(n))
    {
        bail!("invalid package name {n:?}");
    }
    let mut a: Vec<String> = ["paru", "-S", "--"].iter().map(|s| s.to_string()).collect();
    a.extend(names.iter().cloned());
    Ok(a)
}

// ── package information ─────────────────────────────────────────────────

pub type Fields = Vec<(String, String)>;

/// Parse `pacman -Si`/`-Qi` output (several blocks separated by blank
/// lines; continuation lines are indented).
pub fn parse_info(text: &str) -> Vec<Fields> {
    let mut blocks: Vec<Fields> = Vec::new();
    let mut cur: Fields = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        } else if line.starts_with(char::is_whitespace) {
            if let Some((_, v)) = cur.last_mut() {
                v.push_str("  ");
                v.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(" : ").or_else(|| line.split_once(": ")) {
            cur.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    blocks
}

pub fn field<'a>(f: &'a Fields, key: &str) -> &'a str {
    f.iter()
        .find(|(k, _)| k == key)
        .map_or("", |(_, v)| v.as_str())
}

/// The fields the details pane shows, with their display labels.
pub fn detail_rows(f: &Fields) -> Fields {
    const SHOWN: [(&str, &str); 14] = [
        ("Name", "Name"),
        ("Version", "Version"),
        ("Description", "Description"),
        ("Repository", "Repository"),
        ("URL", "URL"),
        ("Licenses", "Licence"),
        ("Depends On", "Depends on"),
        ("Optional Deps", "Optional"),
        ("Required By", "Required by"),
        ("Installed Size", "Installed size"),
        ("Download Size", "Download size"),
        ("Install Date", "Installed on"),
        ("Install Reason", "Install reason"),
        ("Packager", "Packager"),
    ];
    SHOWN
        .iter()
        .filter_map(|(k, label)| {
            f.iter()
                .find(|(fk, _)| fk == k)
                .map(|(_, v)| (label.to_string(), v.clone()))
        })
        .collect()
}

/// Package names of parsed info blocks.
pub fn names_of(blocks: &[Fields]) -> Vec<String> {
    blocks
        .iter()
        .map(|b| field(b, "Name").to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

// ── groups ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupPkg {
    pub name: String,
    pub source: Source,
}

/// The packages of `g` built for `platform`, in catalog order.
pub fn group_packages(g: &Group, platform: &str) -> Vec<GroupPkg> {
    g.all_packages()
        .filter(|(p, _)| g.package_on(p, platform))
        .map(|(p, s)| GroupPkg {
            name: p.to_string(),
            source: s,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    None,
    Partial,
    Installed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::None => "not installed",
            State::Partial => "partly installed",
            State::Installed => "installed",
        }
    }
}

/// Installed and total package counts of a group on this platform.
pub fn group_state(
    g: &Group,
    platform: &str,
    installed: &BTreeSet<String>,
) -> (usize, usize, State) {
    let pk = group_packages(g, platform);
    let n = pk.iter().filter(|p| installed.contains(&p.name)).count();
    let st = match (n, pk.len()) {
        (0, _) => State::None,
        (n, t) if n == t => State::Installed,
        _ => State::Partial,
    };
    (n, pk.len(), st)
}

