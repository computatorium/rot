//! Package commands: thin, honest wrappers over pacman and the catalog.

use std::collections::BTreeSet;

use anyhow::Result;
use clap::Subcommand;
use rot_core::catalog::{Catalog, Source};
use rot_core::pacman::{self, Transaction};
use serde::Serialize;

use crate::ui::{emit, transact, usage};

pub fn search(json: bool, terms: &[String]) -> Result<()> {
    if terms.is_empty() {
        usage!("give at least one search term");
    }
    let found = pacman::search(terms)?;
    emit(json, &found, |v| {
        for p in v {
            let mark = if p.installed { " [installed]" } else { "" };
            println!(
                "{}/{} {}{}\n    {}",
                p.repo, p.name, p.version, mark, p.description
            );
        }
    })
}

pub fn add(packages: Vec<String>, yes: bool) -> Result<()> {
    transact(&Transaction::Install(packages), yes)
}

pub fn remove(packages: Vec<String>, yes: bool) -> Result<()> {
    transact(&Transaction::Remove(packages), yes)
}

pub fn list(json: bool, explicit: bool, foreign: bool) -> Result<()> {
    let set = match (explicit, foreign) {
        (_, true) => pacman::foreign()?,
        (true, false) => pacman::explicit()?,
        (false, false) => pacman::installed()?,
    };
    emit(json, &set, |s| s.iter().for_each(|p| println!("{p}")))
}

pub fn info(package: &str) -> Result<()> {
    if !rot_core::catalog::valid_package_name(package) {
        usage!("invalid package name {package:?}");
    }
    print!("{}", pacman::info(package)?);
    let c = Catalog::system()?;
    let groups = c.groups_with(package);
    if !groups.is_empty() {
        let names: Vec<&str> = groups.iter().map(|g| g.id.as_str()).collect();
        println!("Rot groups      : {}", names.join(" "));
    }
    Ok(())
}

pub fn update(json: bool, yes: bool, check: bool, record: bool, no_news: bool) -> Result<()> {
    if check {
        if record {
            let dir = std::env::var_os("STATE_DIRECTORY")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("/var/lib/rot"));
            pacman::Recorded::record(&dir)?;
            return Ok(());
        }
        let u = pacman::pending_updates()?;
        return emit(json, &u, |u| {
            if u.is_empty() {
                println!("The system is up to date.");
            }
            for x in u {
                println!("{} {} -> {}", x.name, x.from, x.to);
            }
        });
    }
    if !no_news {
        match rot_core::news::unread() {
            Ok(items) if !items.is_empty() => {
                print_news(&items);
                if !crate::ui::confirm(
                    "Arch news was published since your last upgrade. Continue with the upgrade?",
                    yes,
                )? {
                    return Ok(());
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("rot: could not read Arch news ({e:#}); continuing"),
        }
    }
    transact(&Transaction::Upgrade { install: vec![] }, yes)?;
    eprintln!(
        "Upgrade complete. Run `rot doctor` to check for .pacnew files and a pending reboot."
    );
    Ok(())
}

fn print_news(items: &[rot_core::news::Item]) {
    for i in items {
        println!("• {}\n  {}", i.title, i.link);
    }
}

pub fn news(json: bool, all: bool) -> Result<()> {
    let items = if all {
        rot_core::news::fetch()?
    } else {
        rot_core::news::unread()?
    };
    emit(json, &items, |items| {
        if items.is_empty() {
            println!("No Arch news since your last full upgrade.");
        }
        print_news(items);
    })
}

pub fn clean(keep: u32, yes: bool) -> Result<()> {
    let step = (Transaction::CleanCache { keep }).step("Remove old cached package versions")?;
    crate::ui::run_steps("Clean the package cache?", &[step], yes, false)?;
    Ok(())
}

pub fn orphans(json: bool, yes: bool, remove: bool) -> Result<()> {
    let o = pacman::orphans()?;
    if !remove || o.is_empty() {
        return emit(json, &o, |o| {
            if o.is_empty() {
                println!("No orphaned packages.");
            }
            o.iter().for_each(|p| println!("{p}"));
        });
    }
    transact(&Transaction::Remove(o.into_iter().collect()), yes)
}

#[derive(Subcommand)]
pub enum GroupCmd {
    /// List catalog groups and whether they are installed.
    List,
    /// Show a group's packages with their source and state.
    Show { id: String },
    /// Install a group's repository packages; AUR packages are listed, not installed.
    Add {
        id: String,
        /// Leave out these packages.
        #[arg(long = "without", value_name = "PACKAGE")]
        without: Vec<String>,
    },
    /// Remove a group's packages that are installed.
    Remove { id: String },
}

#[derive(Serialize)]
struct GroupState<'a> {
    id: &'a str,
    name: &'a str,
    category: &'a str,
    installed: usize,
    total: usize,
}

/// This machine's catalog platform id (`pc` when unknown).
pub fn platform() -> &'static str {
    rot_sys::hw::system::current_platform().map_or("pc", |p| p.id())
}

pub fn group(json: bool, yes: bool, cmd: GroupCmd) -> Result<()> {
    let c = Catalog::system()?;
    let installed = pacman::installed()?;
    match cmd {
        GroupCmd::List => {
            let plat = platform();
            let rows: Vec<GroupState> = c
                .groups
                .iter()
                .filter(|g| g.available_on(plat))
                .map(|g| {
                    let pk: Vec<&str> = g.repo_packages().collect();
                    GroupState {
                        id: &g.id,
                        name: &g.name,
                        category: &g.category,
                        installed: pk.iter().filter(|p| installed.contains(**p)).count(),
                        total: pk.len(),
                    }
                })
                .collect();
            emit(json, &rows, |rows| {
                for r in rows {
                    let state = match (r.installed, r.total) {
                        (0, _) => " ",
                        (i, t) if i == t => "*",
                        _ => "~",
                    };
                    println!("{state} {:<22} {:<14} {}", r.id, r.category, r.name);
                }
                println!("\n* installed   ~ partly installed");
            })
        }
        GroupCmd::Show { id } => {
            let g = c.group(&id).ok_or_else(|| {
                crate::ui::Usage(format!("no group {id:?} (see `rot group list`)"))
            })?;
            #[derive(Serialize)]
            struct Row<'a> {
                package: &'a str,
                source: Source,
                installed: bool,
            }
            let rows: Vec<Row> = g
                .all_packages()
                .map(|(p, s)| Row {
                    package: p,
                    source: s,
                    installed: installed.contains(p),
                })
                .collect();
            emit(json, &rows, |rows| {
                println!("{} — {}\n", g.name, g.description);
                for r in rows {
                    let i = if r.installed { "installed" } else { "" };
                    println!("  {:<32} {:<9} {i}", r.package, r.source.to_string());
                }
            })
        }
        GroupCmd::Add { id, without } => {
            let excluded: BTreeSet<String> = without.into_iter().collect();
            let multilib = pacman::multilib_enabled();
            let sel = c.resolve(
                std::slice::from_ref(&id),
                None,
                &excluded,
                platform(),
                multilib,
            )?;
            if let Some(why) = sel.skipped.get(&id) {
                usage!("{id} {why}");
            }
            if !sel.aur.is_empty() {
                let list: Vec<&str> = sel.aur.iter().map(String::as_str).collect();
                eprintln!(
                    "AUR packages in this group are not installed automatically: {}\n\
                     Review and install them with paru if you want them.",
                    list.join(" ")
                );
            }
            let todo: Vec<String> = sel
                .repo
                .into_iter()
                .filter(|p| !installed.contains(p))
                .collect();
            if todo.is_empty() {
                println!("{id} is already installed.");
                return Ok(());
            }
            transact(&Transaction::Install(todo), yes)
        }
        GroupCmd::Remove { id } => {
            let g = c.group(&id).ok_or_else(|| {
                crate::ui::Usage(format!("no group {id:?} (see `rot group list`)"))
            })?;
            if g.required {
                usage!("{id} is required by Rot and cannot be removed");
            }
            let todo: Vec<String> = g
                .all_packages()
                .map(|(p, _)| p.to_string())
                .filter(|p| installed.contains(p))
                .collect();
            if todo.is_empty() {
                println!("Nothing from {id} is installed.");
                return Ok(());
            }
            transact(&Transaction::Remove(todo), yes)
        }
    }
}

#[derive(Subcommand)]
pub enum DesktopCmd {
    /// List desktop sessions from the catalog.
    List,
    /// Install a desktop session alongside the existing ones.
    Add { id: String },
}

pub fn desktop(json: bool, yes: bool, cmd: DesktopCmd) -> Result<()> {
    let c = Catalog::system()?;
    match cmd {
        DesktopCmd::List => {
            let installed = pacman::installed()?;
            #[derive(Serialize)]
            struct Row<'a> {
                id: &'a str,
                name: &'a str,
                display: rot_core::catalog::Display,
                installed: bool,
            }
            let rows: Vec<Row> = c
                .desktops
                .iter()
                .map(|d| Row {
                    id: &d.id,
                    name: &d.name,
                    display: d.display,
                    installed: d.packages.first().is_some_and(|p| {
                        installed.contains(p)
                            || pacman::group_members(p).is_ok_and(|m| {
                                !m.is_empty() && m.iter().all(|x| installed.contains(x))
                            })
                    }),
                })
                .collect();
            emit(json, &rows, |rows| {
                for r in rows {
                    let i = if r.installed { "*" } else { " " };
                    println!(
                        "{i} {:<10} {:<8} {}",
                        r.id,
                        format!("{:?}", r.display).to_lowercase(),
                        r.name
                    );
                }
            })
        }
        DesktopCmd::Add { id } => {
            let d = c.desktop(&id).ok_or_else(|| {
                crate::ui::Usage(format!("no desktop {id:?} (see `rot desktop list`)"))
            })?;
            if !d.aur.is_empty() {
                eprintln!("{} also needs AUR packages: {}", d.name, d.aur.join(" "));
            }
            transact(&Transaction::Install(d.packages.clone()), yes)
        }
    }
}

#[derive(Subcommand)]
pub enum CatalogCmd {
    /// Validate a catalog file (default: the installed catalog).
    Check { file: Option<std::path::PathBuf> },
    /// List installation profiles.
    Profiles,
    /// Print the repository packages a profile installs, one per line.
    Resolve {
        profile: String,
        /// Target platform (pc, arm64, apple-silicon); default: this machine.
        #[arg(long)]
        platform: Option<String>,
        /// Include groups that need the multilib repository.
        #[arg(long)]
        multilib: bool,
        /// Desktop session instead of the profile's default.
        #[arg(long)]
        desktop: Option<String>,
        /// Additional groups.
        #[arg(long = "with", value_name = "GROUP")]
        with: Vec<String>,
        /// Packages to leave out.
        #[arg(long = "without", value_name = "PACKAGE")]
        without: Vec<String>,
        /// Catalog file to use instead of the installed one.
        #[arg(long)]
        catalog: Option<std::path::PathBuf>,
    },
}

pub fn catalog(json: bool, cmd: CatalogCmd) -> Result<()> {
    match cmd {
        CatalogCmd::Check { file } => {
            let c = match file {
                Some(f) => Catalog::load(&f)?,
                None => Catalog::system()?,
            };
            println!(
                "Catalog valid: {} groups, {} desktops, {} profiles.",
                c.groups.len(),
                c.desktops.len(),
                c.profiles.len()
            );
            Ok(())
        }
        CatalogCmd::Profiles => {
            let c = Catalog::system()?;
            emit(json, &c.profiles, |ps| {
                for p in ps {
                    println!("{:<12} {:<14} {}", p.id, p.name, p.description);
                }
            })
        }
        CatalogCmd::Resolve {
            profile,
            platform: plat,
            multilib,
            desktop,
            with,
            without,
            catalog,
        } => {
            let c = match catalog {
                Some(f) => Catalog::load(&f)?,
                None => Catalog::system()?,
            };
            let p = c.profile(&profile).ok_or_else(|| {
                crate::ui::Usage(format!(
                    "no profile {profile:?} (see `rot catalog profiles`)"
                ))
            })?;
            let mut groups = p.groups.clone();
            groups.extend(with);
            let excluded: BTreeSet<String> = without.into_iter().collect();
            let plat = plat.unwrap_or_else(|| platform().to_string());
            let desktop = desktop.or_else(|| p.desktop.clone());
            let sel = c.resolve(&groups, desktop.as_deref(), &excluded, &plat, multilib)?;
            for (g, why) in &sel.skipped {
                eprintln!("skipped {g}: {why}");
            }
            emit(json, &sel, |s| s.repo.iter().for_each(|p| println!("{p}")))
        }
    }
}

/// Removing Rot's layer: what it consists of here, and how.
#[derive(Serialize)]
struct Layer {
    packages: Vec<String>,
    repository_configured: bool,
    files: Vec<String>,
    steps: Vec<String>,
}

pub fn uninstall(json: bool) -> Result<()> {
    let c = Catalog::system()?;
    let installed = pacman::installed()?;
    let packages: Vec<String> = c
        .rot_packages()
        .into_iter()
        .filter(|p| installed.contains(p))
        .collect();
    let conf = rot_sys::fsutil::read_capped(std::path::Path::new("/etc/pacman.conf"), 1 << 20)
        .unwrap_or_default();
    let repository_configured = conf.lines().any(|l| l.trim() == "[rot]");
    let files: Vec<String> = [
        "/etc/rot".to_string(),
        rot_core::config::user_path()
            .ok()
            .and_then(|p| p.parent().map(|d| d.display().to_string()))
            .unwrap_or_default(),
        rot_sys::fsutil::xdg_state_home()
            .map(|d| d.join("rot").display().to_string())
            .unwrap_or_default(),
        "/var/lib/rot".to_string(),
    ]
    .into_iter()
    .filter(|f| !f.is_empty() && std::path::Path::new(f).exists())
    .collect();
    let mut steps = Vec::new();
    if !packages.is_empty() {
        steps.push(format!("sudo pacman -Rs -- {}", packages.join(" ")));
    }
    if repository_configured {
        steps.push("delete the [rot] section from /etc/pacman.conf".into());
    }
    if !files.is_empty() {
        steps.push(format!(
            "optionally delete Rot's settings and state: {}",
            files.join(" ")
        ));
    }
    let layer = Layer {
        packages,
        repository_configured,
        files,
        steps,
    };
    emit(json, &layer, |l| {
        println!(
            "Removing Rot leaves a conventional Arch Linux system: Arch packages, /etc and your\n\
             files are untouched. Installed Rot packages: {}\n",
            if l.packages.is_empty() {
                "none".to_string()
            } else {
                l.packages.join(" ")
            }
        );
        if l.steps.is_empty() {
            println!("Nothing of Rot's layer is installed.");
        } else {
            println!("To remove it:");
            for (i, s) in l.steps.iter().enumerate() {
                println!("  {}. {s}", i + 1);
            }
        }
    })?;
    // ROT-GAP(rot-uninstall-layer): removal itself (packages, the pacman.conf
    // section, keyring trust, boot entries named in the installation
    // receipt) belongs to the installation-lifecycle library; until it
    // exists `rot uninstall` describes the steps instead of running them.
    if layer.steps.is_empty() {
        Ok(())
    } else {
        usage!(
            "`rot uninstall` lists the steps; run them yourself (automatic removal is not available yet)"
        )
    }
}
