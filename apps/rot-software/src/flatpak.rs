use std::collections::BTreeSet;

use anyhow::{Result, bail};
use rot_core::pacman::Package;
use rot_sys::process::run_tool;

pub const REPO: &str = "flatpak";
pub const MARK: &str = "Flatpak \u{2014} sandboxed application from a Flatpak remote";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Install,
    Remove,
    Update,
}

pub fn available() -> bool {
    rot_sys::tools::find("flatpak").is_some()
}

fn valid_id(id: &str) -> bool {
    id.contains('.')
        && !id.starts_with(['-', '.'])
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn installed_ids() -> BTreeSet<String> {
    run_tool("flatpak", &["list", "--app", "--columns=application"])
        .map(|out| {
            out.lines()
                .map(str::trim)
                .filter(|l| valid_id(l))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_search(out: &str, installed: &BTreeSet<String>) -> Vec<Package> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let id = f.next()?.trim();
            if !valid_id(id) {
                return None;
            }
            let name = f.next().unwrap_or_default().trim();
            let version = f.next().unwrap_or_default().trim();
            let summary = f.next().unwrap_or_default().trim();
            Some(Package {
                repo: REPO.into(),
                name: id.into(),
                version: version.into(),
                installed: installed.contains(id),
                description: format!("{name}. {summary}"),
            })
        })
        .collect()
}

pub fn search(terms: &[String]) -> Result<Vec<Package>> {
    if !available() || terms.is_empty() {
        return Ok(Vec::new());
    }
    let query = terms.join(" ");
    let out = run_tool(
        "flatpak",
        &[
            "search",
            "--columns=application,name,version,description",
            "--",
            &query,
        ],
    );
    Ok(match out {
        Ok(out) => parse_search(&out, &installed_ids()),
        Err(_) => Vec::new(),
    })
}

pub fn argv(verb: Verb, ids: &[String]) -> Result<Vec<String>> {
    let mut a: Vec<String> = vec!["flatpak".into()];
    match verb {
        Verb::Update => a.push("update".into()),
        Verb::Install | Verb::Remove => {
            if ids.is_empty() {
                bail!("no applications given");
            }
            if let Some(bad) = ids.iter().find(|i| !valid_id(i)) {
                bail!("invalid application id {bad:?}");
            }
            a.push(
                if verb == Verb::Install {
                    "install"
                } else {
                    "uninstall"
                }
                .into(),
            );
            a.push("--".into());
            a.extend(ids.iter().cloned());
        }
    }
    Ok(a)
}
