use std::collections::BTreeSet;

use anyhow::Result;
use clap::Subcommand;
use rot_core::catalog::{Catalog, Desktop, Source};
use rot_core::pacman::{self, Transaction};
use serde::Serialize;

use rot_core::cli::emit;
use rot_core::fmt;
use rot_core::usage;

use crate::ui::transact;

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
    transact(&Transaction::install(packages), yes)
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

pub fn update(
    json: bool,
    yes: bool,
    check: bool,
    record: bool,
    no_news: bool,
    extras: bool,
) -> Result<()> {
    if check {
        if record {
            if rot_core::care::metered() {
                return Ok(());
            }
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
    if !extras {
        if !crate::ui::transact_news(&Transaction::install(vec![]), yes, !no_news)? {
            return Ok(());
        }
        eprintln!(
            "Upgrade complete. Run `rot doctor` to check for .pacnew files and a pending reboot."
        );
    }
    let steps = rot_core::extras::steps(&rot_core::appearance::load_config()?.updates);
    if !steps.is_empty() {
        crate::ui::run_steps("Update these as well?", &steps, yes, false)?;
    }
    Ok(())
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
        crate::ui::print_news(items);
    })
}

pub fn clean(keep: u32, yes: bool) -> Result<()> {
    let steps = (Transaction::CleanCache { keep }).steps("Remove old cached package versions")?;
    crate::ui::run_steps("Clean the package cache?", &steps, yes, false)?;
    Ok(())
}

#[derive(Subcommand)]
pub enum OrphansCmd {
    #[command(about = "List orphaned packages")]
    List,

    #[command(
        about = "Remove orphaned packages",
        long_about = "Remove every orphaned package. Shows the list and asks first."
    )]
    Remove,
}

impl OrphansCmd {
    pub fn reports(&self) -> bool {
        matches!(self, OrphansCmd::List)
    }
}

pub fn orphans(json: bool, yes: bool, cmd: Option<OrphansCmd>) -> Result<()> {
    let o = pacman::orphans()?;
    if !matches!(cmd, Some(OrphansCmd::Remove)) || o.is_empty() {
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
    #[command(
        about = "List groups",
        long_about = "List the groups available on this platform, marking those installed (*) or partly installed (~)."
    )]
    List,

    #[command(
        about = "Show the packages of a group",
        long_about = "Show what a group is and its packages, with where each comes from and whether it is installed."
    )]
    Show {
        #[arg(help = "Group id from `rot group list`")]
        id: String,
    },

    #[command(
        about = "Install a group",
        long_about = "Install the packages of a group that are missing. Packages from the AUR are listed for you to review and are never installed automatically.",
        after_help = "Examples:\n  rot group add printing\n  rot group add firewall --without nftables"
    )]
    Add {
        #[arg(help = "Group id from `rot group list`")]
        id: String,

        #[arg(
            long = "without",
            value_name = "PACKAGE",
            help = "Leave this package out; may be repeated"
        )]
        without: Vec<String>,
    },

    #[command(
        about = "Remove a group",
        long_about = "Remove the installed packages of a group. A warning is shown when removal has consequences, and groups Rot depends on are refused."
    )]
    Remove {
        #[arg(help = "Group id from `rot group list`")]
        id: String,
    },
}

impl GroupCmd {
    pub fn reports(&self) -> bool {
        matches!(self, GroupCmd::List | GroupCmd::Show { .. })
    }
}

#[derive(Serialize)]
struct GroupState<'a> {
    id: &'a str,
    name: &'a str,
    category: &'a str,
    installed: usize,
    total: usize,
}

pub fn platform() -> &'static str {
    rot_sys::hw::system::current_platform()
        .unwrap_or(rot_sys::hw::system::Platform::Pc)
        .id()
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
                let mut t = fmt::Table::new(&["", "Id", "Category", "Name"]);
                for r in rows {
                    let state = match (r.installed, r.total) {
                        (0, _) => " ",
                        (i, t) if i == t => "*",
                        _ => "~",
                    };
                    t.row([state, r.id, r.category, r.name]);
                }
                crate::ui::print_table(&t);
                println!("\n* installed   ~ partly installed");
            })
        }
        GroupCmd::Show { id } => {
            let g = c.group(&id).ok_or_else(|| {
                rot_core::cli::Usage(format!("no group {id:?} (see `rot group list`)"))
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
                let mut t = fmt::Table::new(&["Package", "Source", "State"]);
                for r in rows {
                    let i = if r.installed { "installed" } else { "" };
                    t.row([r.package, &r.source.to_string(), i]);
                }
                crate::ui::print_table(&t);
            })
        }
        GroupCmd::Add { id, without } => {
            let excluded: BTreeSet<String> = without.into_iter().collect();
            let multilib = pacman::multilib_enabled();
            let sync = pacman::SyncDb::system().ok();
            let sel = c.resolve(
                std::slice::from_ref(&id),
                None,
                &excluded,
                platform(),
                multilib,
                sync.as_ref(),
            )?;
            if let Some(why) = sel.skipped.get(&id) {
                usage!("{id} {why}");
            }
            if let Some(note) = sel.unavailable_note() {
                eprintln!("{note}");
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
            transact(&Transaction::install(todo), yes)
        }
        GroupCmd::Remove { id } => {
            let g = c.group(&id).ok_or_else(|| {
                rot_core::cli::Usage(format!("no group {id:?} (see `rot group list`)"))
            })?;
            if g.required {
                usage!("{id} is required by Rot and cannot be removed");
            }
            if let Some(w) = &g.removal_warning {
                eprintln!("Warning: {w}");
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
    #[command(
        about = "List desktop environments",
        long_about = "List the desktop environments in the catalog, marking those installed."
    )]
    List,

    #[command(
        about = "Install a desktop environment",
        long_about = "Install a desktop environment next to Rot's. Choose it at the login screen.",
        after_help = "Example:\n  rot desktop add gnome"
    )]
    Add {
        #[arg(help = "Desktop id from `rot desktop list`")]
        id: String,
    },

    #[command(
        about = "Remove a desktop environment",
        long_about = "Remove the packages of a desktop environment. Rot's own desktop cannot be removed."
    )]
    Remove {
        #[arg(help = "Desktop id from `rot desktop list`")]
        id: String,
    },
}

impl DesktopCmd {
    pub fn reports(&self) -> bool {
        matches!(self, DesktopCmd::List)
    }
}

fn removable(c: &Catalog, d: &Desktop, installed: &BTreeSet<String>) -> Vec<String> {
    let shared: BTreeSet<&str> = c
        .desktops
        .iter()
        .filter(|o| o.id != d.id)
        .flat_map(|o| o.packages.iter().map(String::as_str))
        .collect();
    d.packages
        .iter()
        .filter(|p| !shared.contains(p.as_str()))
        .flat_map(|p| {
            if installed.contains(p) {
                vec![p.clone()]
            } else {
                pacman::group_members(p)
                    .map(|m| m.into_iter().collect())
                    .unwrap_or_default()
            }
        })
        .filter(|p| installed.contains(p))
        .collect()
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
                let mut t = fmt::Table::new(&["", "Id", "Display", "Name"]);
                for r in rows {
                    let i = if r.installed { "*" } else { " " };
                    t.row([i, r.id, &format!("{:?}", r.display).to_lowercase(), r.name]);
                }
                crate::ui::print_table(&t);
            })
        }
        DesktopCmd::Add { id } => {
            let d = c.desktop(&id).ok_or_else(|| {
                rot_core::cli::Usage(format!("no desktop {id:?} (see `rot desktop list`)"))
            })?;
            if !d.aur.is_empty() {
                eprintln!("{} also needs AUR packages: {}", d.name, d.aur.join(" "));
            }
            transact(&Transaction::install(d.packages.clone()), yes)
        }
        DesktopCmd::Remove { id } => {
            let d = c.desktop(&id).ok_or_else(|| {
                rot_core::cli::Usage(format!("no desktop {id:?} (see `rot desktop list`)"))
            })?;
            if !d.rot.is_empty() {
                usage!("{} is Rot's own desktop and cannot be removed", d.name);
            }
            let todo = removable(&c, d, &pacman::installed()?);
            if todo.is_empty() {
                println!("Nothing from {} is installed.", d.name);
                return Ok(());
            }
            transact(&Transaction::Remove(todo), yes)
        }
    }
}

#[derive(Subcommand)]
pub enum CatalogCmd {
    #[command(
        about = "Validate a catalog",
        long_about = "Check the installed catalog, or the given file, for mistakes and print how many groups, desktops and profiles it has. Exits with status 2 if it is invalid."
    )]
    Check {
        #[arg(value_hint = clap::ValueHint::FilePath, help = "Catalog file; default is the installed catalog")]
        file: Option<std::path::PathBuf>,
    },

    #[command(
        about = "List install profiles",
        long_about = "List the profiles of the catalog: ready-made selections of groups for a new system."
    )]
    Profiles,

    #[command(
        about = "List the packages a profile installs",
        long_about = "Work out the repository packages a profile selects for a platform, after adding and removing groups and packages, and print them one per line.",
        after_help = "Example:\n  rot catalog resolve desktop --with gaming --without firefox"
    )]
    Resolve {
        #[arg(help = "Profile id from `rot catalog profiles`")]
        profile: String,

        #[arg(
            long,
            help = "Platform to resolve for (pc, asahi); default is this machine"
        )]
        platform: Option<String>,

        #[arg(long, help = "Include the packages that need the multilib repository")]
        multilib: bool,

        #[arg(long, help = "Desktop id to use instead of the profile's")]
        desktop: Option<String>,

        #[arg(
            long = "with",
            value_name = "GROUP",
            help = "Add this group; may be repeated"
        )]
        with: Vec<String>,

        #[arg(
            long = "without",
            value_name = "PACKAGE",
            help = "Leave this package out; may be repeated"
        )]
        without: Vec<String>,

        #[arg(long, value_hint = clap::ValueHint::FilePath, help = "Catalog file; default is the installed catalog")]
        catalog: Option<std::path::PathBuf>,
    },
}

impl CatalogCmd {
    pub fn reports(&self) -> bool {
        !matches!(self, CatalogCmd::Check { .. })
    }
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
                let mut t = fmt::Table::new(&["Id", "Name", "Description"]);
                for p in ps {
                    t.row([p.id.as_str(), p.name.as_str(), p.description.as_str()]);
                }
                crate::ui::print_table(&t);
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
                rot_core::cli::Usage(format!(
                    "no profile {profile:?} (see `rot catalog profiles`)"
                ))
            })?;
            let mut groups = p.groups.clone();
            groups.extend(with);
            let excluded: BTreeSet<String> = without.into_iter().collect();
            let plat = plat.unwrap_or_else(|| platform().to_string());
            let desktop = desktop.or_else(|| p.desktop.clone());
            let sync = (plat == platform())
                .then(|| pacman::SyncDb::system().ok())
                .flatten();
            let sel = c.resolve(
                &groups,
                desktop.as_deref(),
                &excluded,
                &plat,
                multilib,
                sync.as_ref(),
            )?;
            for (g, why) in &sel.skipped {
                eprintln!("skipped {g}: {why}");
            }
            if let Some(note) = sel.unavailable_note() {
                eprintln!("{note}");
            }
            emit(json, &sel, |s| s.repo.iter().for_each(|p| println!("{p}")))
        }
    }
}

pub fn uninstall(yes: bool, dry_run: bool) -> Result<()> {
    let Some(bin) = rot_sys::tools::find("rot-install") else {
        usage!("rot-install is not installed: `sudo pacman -S rot-install`");
    };
    if !yes && !dry_run && !rot_core::cli::terminal() {
        usage!(
            "removing Rot's layer needs a terminal to confirm; pass --yes to proceed without one"
        );
    }
    let mut cmd = rot_sys::process::Cmd::path(bin).arg("--remove-layer");
    if yes {
        cmd = cmd.arg("--yes");
    }
    if dry_run {
        cmd = cmd.arg("--dry-run");
    }
    let status = cmd.run_attached(&rot_sys::cancel::CancelToken::new())?;
    if status.code() == Some(2) {
        rot_core::diagnosed!("rot-install --remove-layer refused or found a problem (see above)");
    }
    if !status.success() {
        anyhow::bail!("rot-install --remove-layer failed");
    }
    Ok(())
}
