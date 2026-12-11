use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::{FOREIGN, Probe, QUERY_TIMEOUT, Report, last_error, plural, probe};
use crate::common::tools;
use crate::manage::util::utc_date;
use crate::manage::{Ctx, pkg, settings};

pub(super) fn check_foreign(ctx: &Ctx, r: &mut Report) -> Result<()> {
    // Problems of rot.json itself are reported under the host configuration.
    let host_lists = ctx
        .flake_dir_unchecked()
        .and_then(|d| settings::Document::load(d).ok())
        .filter(settings::Document::exists)
        .and_then(|doc| {
            let packages = pkg::foreign_lists(&doc).ok()?;
            let repos = pkg::foreign_repos(&doc).ok()?;
            let count: usize = packages.values().map(|s| s.len()).sum::<usize>()
                + repos.values().map(Vec::len).sum::<usize>();
            let ids: BTreeSet<String> = packages
                .into_iter()
                .filter(|(_, l)| !l.is_empty())
                .map(|(id, _)| id)
                .chain(
                    repos
                        .into_iter()
                        .filter(|(_, l)| !l.is_empty())
                        .map(|(id, _)| id),
                )
                .collect();
            Some((doc.path, ids, count))
        });
    let host_count = host_lists.as_ref().map_or(0, |(_, _, n)| *n);
    const ITEM: &str = "foreign";

    let distros = match pkg::load_distros() {
        Err(e) => {
            r.fail(
                FOREIGN,
                "distros.json",
                format!("{e:#}"),
                "run `rot apply --now`",
            );
            return Ok(());
        }
        Ok(None) => {
            if let Some((path, _, _)) = host_lists.as_ref().filter(|_| host_count > 0) {
                r.fail(
                    FOREIGN,
                    ITEM,
                    format!(
                        "{} lists {} but the foreign-packages group is disabled",
                        path.display(),
                        plural(
                            host_count,
                            "package or repository",
                            "packages and repositories"
                        )
                    ),
                    pkg::ENABLE_HINT,
                );
            }
            return Ok(());
        }
        Ok(Some(d)) => d,
    };

    if let Some((path, ids, _)) = &host_lists {
        let unknown: Vec<String> = ids
            .iter()
            .filter_map(|id| match distros.iter().find(|d| &d.id == id) {
                Some(d) if d.available() => None,
                Some(d) => Some(format!(
                    "{id} ({})",
                    d.unavailable.as_deref().unwrap_or_default()
                )),
                None => Some(format!("{id} (unknown)")),
            })
            .collect();
        if unknown.is_empty() {
            r.pass(
                FOREIGN,
                ITEM,
                format!(
                    "{}: {}",
                    path.display(),
                    plural(
                        host_count,
                        "package or repository",
                        "packages and repositories"
                    )
                ),
            );
        } else {
            r.fail(
                FOREIGN,
                ITEM,
                format!(
                    "{} names distributions not available on this system: {}",
                    path.display(),
                    unknown.join("; ")
                ),
                format!(
                    "available: {}; remove the others with `rot pkg remove`, `rot pkg repo \
                     remove` or `rot edit rot`",
                    distros
                        .iter()
                        .filter(|d| d.available())
                        .map(|d| d.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }

    let missing: Vec<&str> = ["podman", "distrobox", pkg::SYNC_TOOL]
        .into_iter()
        .filter(|t| tools::find(t).is_none())
        .collect();
    if missing.is_empty() {
        r.pass(
            FOREIGN,
            "tools",
            "podman, distrobox and rot-foreign-sync are installed",
        );
    } else {
        r.fail(
            FOREIGN,
            "tools",
            format!("not installed: {}", missing.join(", ")),
            "run `rot apply --now` so the running system includes the group",
        );
    }

    if tools::is_root() {
        r.skip(
            FOREIGN,
            "containers",
            "containers belong to users; skipped when run as root",
            Some("run `rot doctor` as your user to check your containers"),
        );
        return Ok(());
    }

    let local_bin = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    let on_path = local_bin.as_ref().is_some_and(|lb| {
        std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| &d == lb))
    });
    if on_path {
        r.pass(FOREIGN, "PATH", "~/.local/bin is on PATH");
    } else {
        r.warn(
            FOREIGN,
            "PATH",
            "~/.local/bin is not on PATH, so exported commands are not found",
            "log out and in again; if it persists, add it in your shell's configuration",
        );
    }

    let user = pkg::current_user();
    let declared = pkg::load_declared(Path::new(pkg::FOREIGN_DIR))?;
    let podman_ok = !missing.contains(&"podman");
    let mut with_repos = 0;
    for (id, d) in &declared {
        if d.is_empty() || !d.applies_to(user.as_deref()) {
            continue;
        }
        if !d.repos.is_empty() {
            with_repos += 1;
        }
        let state = match pkg::load_state(id) {
            Ok(s) => s,
            Err(e) => {
                r.warn(
                    FOREIGN,
                    format!("{id} state"),
                    format!("{e:#}"),
                    format!("`rot pkg sync {id}` rewrites it"),
                );
                None
            }
        };
        let sync_hint = format!("`rot pkg sync {id}` runs the update in the foreground");
        match &state {
            None => r.warn(
                FOREIGN,
                format!("{id} state"),
                "not set up for you yet",
                format!("{sync_hint}; the rot-foreign@{id} user service also does it after login"),
            ),
            Some(s) if s.ok == Some(false) => r.fail(
                FOREIGN,
                format!("{id} state"),
                format!(
                    "last sync failed{}: {}",
                    s.last_sync
                        .map(|t| format!(" on {}", utc_date(t)))
                        .unwrap_or_default(),
                    s.error.as_deref().unwrap_or("no error recorded")
                ),
                format!("{sync_hint} and shows the details"),
            ),
            Some(s) => {
                // Repositories are added together with the first package.
                let pending: Vec<String> = d
                    .packages
                    .iter()
                    .filter(|p| !s.managed.contains(p))
                    .cloned()
                    .chain(
                        d.repos
                            .iter()
                            .filter(|r| !d.packages.is_empty() && !s.repos.contains_key(&r.name))
                            .map(|r| format!("repository {}", r.name)),
                    )
                    .collect();
                if pending.is_empty() {
                    r.pass(
                        FOREIGN,
                        format!("{id} state"),
                        format!(
                            "{} installed{}, last sync {}",
                            plural(d.packages.len(), "package", "packages"),
                            if s.repos.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    ", {} added",
                                    plural(s.repos.len(), "repository", "repositories")
                                )
                            },
                            s.last_sync.map_or_else(|| "unknown".to_string(), utc_date)
                        ),
                    );
                } else {
                    r.warn(
                        FOREIGN,
                        format!("{id} state"),
                        format!("not installed yet: {}", pending.join(", ")),
                        sync_hint.clone(),
                    );
                }
            }
        }
        if podman_ok {
            check_container(ctx, r, id, state.is_some())?;
        }
    }

    if with_repos > 0 {
        r.skip(
            FOREIGN,
            "repositories",
            "whether third-party repositories answer is checked on demand only (doctor stays \
             offline)",
            Some("`rot pkg repo check` fetches and verifies their keys and indexes"),
        );
    }

    // What Rot added for distributions no longer declared, and launchers
    // on the host that do not match the state.
    for id in distros.iter().map(|d| d.id.as_str()) {
        let state = pkg::load_state(id).ok().flatten();
        if !declared.get(id).is_some_and(|d| !d.is_empty())
            && let Some(s) = &state
            && !(s.managed.is_empty() && s.repos.is_empty())
        {
            r.warn(
                FOREIGN,
                format!("{id} state"),
                format!(
                    "no longer declared, but Rot still has {} and {} added",
                    plural(s.managed.len(), "package", "packages"),
                    plural(s.repos.len(), "repository", "repositories")
                ),
                format!("`rot pkg sync {id}` removes them"),
            );
        }
        check_exports(r, id, state.as_ref());
    }
    Ok(())
}

/// Launchers exported from `rot-<id>`: those the state lists that are
/// gone, and those on the host that the state does not list (left over
/// from a deleted state or container, or exported by hand).
fn check_exports(r: &mut Report, id: &str, state: Option<&pkg::SyncState>) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let container = pkg::container_name(id);
    let listed: BTreeSet<PathBuf> = state
        .map(|s| {
            s.exported
                .apps
                .iter()
                .chain(&s.exported.bins)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    let entries = |dir: &str| {
        fs::read_dir(home.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
    };
    let app_prefix = format!("{container}-");
    let marker = format!("# name: {container}");
    let found: Vec<PathBuf> = entries(".local/share/applications")
        .filter(|p| {
            p.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| n.starts_with(&app_prefix) && n.ends_with(".desktop"))
        })
        .chain(entries(".local/bin").filter(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() < 64 * 1024)
                && fs::read_to_string(p).is_ok_and(|t| {
                    t.lines().any(|l| l == "# distrobox_binary") && t.lines().any(|l| l == marker)
                })
        }))
        .collect();
    let show = |paths: &[&PathBuf]| {
        let mut s: Vec<String> = paths
            .iter()
            .take(3)
            .map(|p| p.display().to_string())
            .collect();
        if paths.len() > 3 {
            s.push(format!("and {} more", paths.len() - 3));
        }
        s.join(", ")
    };
    let check = format!("{id} launchers");
    let missing: Vec<&PathBuf> = listed.iter().filter(|p| !p.exists()).collect();
    let orphans: Vec<&PathBuf> = found.iter().filter(|p| !listed.contains(*p)).collect();
    if !missing.is_empty() {
        r.warn(
            FOREIGN,
            check.clone(),
            format!("exported launchers are missing: {}", show(&missing)),
            format!("`rot pkg sync {id}` exports them again"),
        );
    }
    if !orphans.is_empty() {
        r.warn(
            FOREIGN,
            check.clone(),
            format!(
                "launchers for {container} that Rot did not export: {}",
                show(&orphans)
            ),
            "delete them if you no longer use them; they start programs inside the container",
        );
    }
    if missing.is_empty() && orphans.is_empty() && !listed.is_empty() {
        r.pass(
            FOREIGN,
            check,
            format!(
                "{} exported and in place",
                plural(listed.len(), "launcher", "launchers")
            ),
        );
    }
}

fn check_container(ctx: &Ctx, r: &mut Report, id: &str, synced: bool) -> Result<()> {
    let name = pkg::container_name(id);
    let check = format!("{id} container");
    let hint = format!("`rot pkg sync {id}` creates it again");
    match probe(
        ctx,
        QUERY_TIMEOUT,
        "podman",
        ["container", "exists", name.as_str()],
    )? {
        Probe::Done(out) => match out.status.code() {
            Some(0) => r.pass(FOREIGN, check, format!("{name} exists")),
            Some(1) if synced => r.fail(FOREIGN, check, format!("{name} is missing"), hint),
            Some(1) => r.warn(FOREIGN, check, format!("{name} does not exist yet"), hint),
            _ => r.warn(
                FOREIGN,
                check,
                format!("podman could not tell: {}", last_error(&out)),
                "check `podman info`",
            ),
        },
        Probe::TimedOut => r.warn(
            FOREIGN,
            check,
            format!("podman did not answer within {QUERY_TIMEOUT} s"),
            "check `podman info`",
        ),
        Probe::Missing(m) => r.warn(FOREIGN, check, m, "run `rot apply --now`"),
    }
    Ok(())
}
