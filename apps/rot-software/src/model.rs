//! Pure parts of Rot Software: parsing pacman's output, previews, argument
//! vectors and the install state of catalog groups. Nothing here runs a
//! command, so all of it is tested on fixtures.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use rot_core::catalog::{Group, Source};
use rot_core::pacman::{Transaction, Update};
use rot_sys::process::shell_quote;
use serde::Deserialize;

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
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() != 4 {
                return None;
            }
            let kind = if remove {
                Kind::Remove
            } else if installed.contains(p[0]) {
                Kind::Upgrade
            } else {
                Kind::Install
            };
            Some(Change {
                kind,
                name: p[0].into(),
                version: p[1].into(),
                repo: p[2].into(),
                size: p[3].parse().unwrap_or(0),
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

pub fn size_text(b: u64) -> String {
    const U: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", U[i])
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
        s.push_str(&format!("; download {}", size_text(dl)));
    }
    if freed > 0 {
        s.push_str(&format!("; frees {}", size_text(freed)));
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

/// `foot -e paru -S -- names`: paru shows each PKGBUILD for review.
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
    let mut a: Vec<String> = ["foot", "-e", "paru", "-S", "--"]
        .iter()
        .map(|s| s.to_string())
        .collect();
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

// ── updates ─────────────────────────────────────────────────────────────

/// `/var/lib/rot/updates.json`, written by `rot update --check --record`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pending {
    pub checked: u64,
    pub updates: Vec<Update>,
}

pub fn parse_pending(text: &str) -> Result<Pending> {
    Ok(serde_json::from_str(text)?)
}

/// `YYYY-MM-DD` for Unix seconds.
pub fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn updates_pending(p: Option<&Pending>) -> bool {
    p.is_some_and(|p| !p.updates.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rot_core::catalog::Catalog;

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn preview_lines() {
        let out = "glibc 2.42-1 core 11000000\nvim 9.1-1 extra 1800000\nvim-runtime 9.1-1 extra 7000000\nwarning: junk\n";
        let rows = parse_preview(out, false, &set(&["glibc"]));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, Kind::Upgrade);
        assert_eq!(rows[1].kind, Kind::Install);
        assert_eq!(rows[2].size, 7_000_000);
        assert_eq!(
            summary(&rows),
            "2 to install, 1 to upgrade; download 18.9 MiB"
        );
        let rm = parse_preview("nano 9.3-1 local 2980106\n", true, &set(&["nano"]));
        assert_eq!(rm[0].kind, Kind::Remove);
        assert!(summary(&rm).contains("frees 2.8 MiB"));
    }

    #[test]
    fn fresh_updates_override_stale_preview() {
        let rows = parse_preview("vim 9.0-1 extra 1\n", false, &set(&["vim"]));
        let fresh = [
            Update {
                name: "vim".into(),
                from: "9.0-1".into(),
                to: "9.1-1".into(),
            },
            Update {
                name: "foo".into(),
                from: "1".into(),
                to: "2".into(),
            },
        ];
        let m = merge_upgrades(rows, &fresh);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].version, "9.1-1");
        assert_eq!(m[1].name, "foo");
    }

    const QI: &str = "Name            : bash\nVersion         : 5.3.20-1\nDescription     : The GNU Bourne Again shell\nURL             : https://www.gnu.org/software/bash/bash.html\nLicenses        : GPL-3.0-or-later\nDepends On      : readline  glibc\nOptional Deps   : bash-completion: for tab completion\n                  other: more\nRequired By     : base  pacman\nInstalled Size  : 9.59 MiB\nInstall Date    : Fri 25 Sep 2026 10:52:30 AM CDT\nInstall Reason  : Installed as a dependency for another package\n\nName            : zsh\nVersion         : 5.9-1\nDescription     : shell\n";
    const SI: &str = "Repository      : extra\nName            : htop\nVersion         : 3.4-1\nDescription     : Interactive process viewer\nURL             : https://htop.dev\nLicenses        : GPL-2.0-or-later\nDepends On      : ncurses\nDownload Size   : 180.00 KiB\nInstalled Size  : 450.00 KiB\n";

    #[test]
    fn details() {
        let b = parse_info(QI);
        assert_eq!(b.len(), 2);
        assert_eq!(field(&b[0], "Version"), "5.3.20-1");
        assert!(field(&b[0], "Optional Deps").contains("other: more"));
        let rows = detail_rows(&b[0]);
        assert!(rows.contains(&("Licence".into(), "GPL-3.0-or-later".into())));
        assert!(rows.contains(&("Required by".into(), "base  pacman".into())));
        assert_eq!(names_of(&b), ["bash", "zsh"]);
        let s = parse_info(SI);
        assert_eq!(field(&s[0], "Repository"), "extra");
        assert_eq!(detail_rows(&s[0])[0], ("Name".into(), "htop".into()));
    }

    #[test]
    fn privileged_argv_rules() {
        let t = install_transaction(vec!["vim".into(), "htop".into()], false);
        assert_eq!(
            privileged_argv(&t).unwrap(),
            [
                "pkexec",
                "pacman",
                "-S",
                "--needed",
                "--noconfirm",
                "--noprogressbar",
                "--",
                "vim",
                "htop"
            ]
        );
        let u = install_transaction(vec!["vim".into()], true);
        let a = privileged_argv(&u).unwrap();
        assert_eq!(&a[..4], ["pkexec", "pacman", "-Syu", "--noconfirm"]);
        assert_eq!(a[a.len() - 2], "--");
        assert!(!a.iter().any(|s| s == "-Sy"));
        let full = privileged_argv(&Transaction::Upgrade { install: vec![] }).unwrap();
        assert_eq!(
            full,
            ["pkexec", "pacman", "-Syu", "--noconfirm", "--noprogressbar"]
        );
        assert!(privileged_argv(&Transaction::Install(vec!["--root=/x".into()])).is_err());
        assert!(privileged_argv(&Transaction::Remove(vec![])).is_err());
        assert_eq!(
            manual_command(&Transaction::Remove(vec!["vim".into()])).unwrap(),
            "sudo pacman -Rs -- vim"
        );
    }

    #[test]
    fn paru_is_refused_for_bad_names() {
        assert_eq!(
            paru_argv(&["yay-bin".into()]).unwrap(),
            ["foot", "-e", "paru", "-S", "--", "yay-bin"]
        );
        assert!(paru_argv(&["-Syu".into()]).is_err());
        assert!(paru_argv(&[]).is_err());
    }

    #[test]
    fn group_states() {
        let c = Catalog::parse(rot_core::catalog::BUILTIN).unwrap();
        let g = c
            .groups
            .iter()
            .find(|g| g.repo_packages().count() >= 2)
            .unwrap();
        let all: BTreeSet<String> = group_packages(g, "pc")
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(group_state(g, "pc", &BTreeSet::new()).2, State::None);
        assert_eq!(group_state(g, "pc", &all).2, State::Installed);
        let one: BTreeSet<String> = all.iter().take(1).cloned().collect();
        let (n, t, st) = group_state(g, "pc", &one);
        assert_eq!((n, st), (1, State::Partial));
        assert_eq!(t, all.len());
    }

    #[test]
    fn updates_json_and_news() {
        let p = parse_pending(
            r#"{"checked":1760000000,"updates":[{"name":"linux","from":"6.1-1","to":"6.2-1"}]}"#,
        )
        .unwrap();
        assert!(updates_pending(Some(&p)));
        assert!(!updates_pending(None));
        assert!(parse_pending("{").is_err());
        assert_eq!(date(1_761_994_800), "2025-11-01");
        let feed = "<rss><channel><item><title>Manual intervention</title><link>https://archlinux.org/news/x/</link><pubDate>Sat, 01 Nov 2025 12:00:00 +0000</pubDate></item></channel></rss>";
        let items = rot_core::news::parse_feed(feed);
        let log = "[2025-10-01T10:00:00+0000] [PACMAN] starting full system upgrade\n";
        let unread = rot_core::news::filter_unread(items, log);
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].link, "https://archlinux.org/news/x/");
    }
}
