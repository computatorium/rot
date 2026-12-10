use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Subcommand;
use rot_core::catalog::Catalog;
use rot_core::pacman::{self, Transaction};
use rot_core::profile::{self, Profile};

use rot_core::cli::{confirm, emit};

use crate::ui::transact;

#[derive(Subcommand)]
pub enum ProfileCmd {
    #[command(
        about = "Save this system as a profile",
        long_about = "Write the groups, extra packages, desktop and chosen configuration files of this system to a directory. Files that look like secrets and symbolic links are skipped. Copy the directory to another computer and use `rot profile apply`.",
        after_help = "Example:\n  rot profile export ~/my-rot --name laptop --include rot/wm.toml"
    )]
    Export {
        #[arg(value_hint = clap::ValueHint::DirPath, help = "Directory to write the profile to")]
        dir: PathBuf,

        #[arg(long, default_value = "my-rot", help = "Name of the profile")]
        name: String,

        #[arg(
            long = "include",
            value_name = "DIR",
            help = "Also save this path below ~/.config; may be repeated"
        )]
        include: Vec<String>,
    },

    #[command(
        about = "Show what applying a profile would change",
        long_about = "Compare a profile with this system and list the packages it would install, what is installed here and not in the profile, and the desktop change. Changes nothing."
    )]
    Diff {
        #[arg(value_hint = clap::ValueHint::DirPath, help = "Profile directory")]
        dir: PathBuf,
    },

    #[command(
        about = "Make this system match a profile",
        long_about = "Install the profile's packages and write its configuration files. Existing files are kept as *.rot-bak. Packages not in the profile are never removed. AUR packages are listed for you to review.",
        after_help = "Example:\n  rot profile diff ~/my-rot\n  rot profile apply ~/my-rot"
    )]
    Apply {
        #[arg(value_hint = clap::ValueHint::DirPath, help = "Profile directory")]
        dir: PathBuf,
    },
}

impl ProfileCmd {
    pub fn reports(&self) -> bool {
        matches!(self, ProfileCmd::Diff { .. })
    }
}

fn current_desktop() -> Option<String> {
    rot_core::appearance::load_config()
        .ok()
        .and_then(|c| c.desktop.session)
}

fn load_valid(dir: &std::path::Path, catalog: &Catalog) -> Result<Profile> {
    let p = Profile::load(dir)?;
    let problems = p.validate(catalog);
    if !problems.is_empty() {
        bail!("the profile is invalid:\n  {}", problems.join("\n  "));
    }
    Ok(p)
}

pub fn run(json: bool, yes: bool, cmd: ProfileCmd) -> Result<()> {
    let catalog = Catalog::system()?;
    match cmd {
        ProfileCmd::Export { dir, name, include } => {
            let mut p = Profile::capture(
                &name,
                &catalog,
                &pacman::explicit()?,
                &pacman::installed()?,
                &pacman::foreign()?,
                current_desktop(),
            );
            p.config.extend(include);
            let problems = p.validate(&catalog);
            if !problems.is_empty() {
                bail!("{}", problems.join("\n"));
            }
            let skipped = p.export(&dir, &rot_sys::fsutil::xdg_config_home()?)?;
            for s in &skipped {
                eprintln!("skipped (secret or symlink): {}", s.display());
            }
            eprintln!(
                "Exported {} groups, {} packages, {} AUR packages to {}",
                p.groups.len(),
                p.packages.len(),
                p.aur.len(),
                dir.display()
            );
            Ok(())
        }
        ProfileCmd::Diff { dir } => {
            let p = load_valid(&dir, &catalog)?;
            let d = diff(&p, &catalog)?;
            emit(json, &d, print_diff)
        }
        ProfileCmd::Apply { dir } => {
            let p = load_valid(&dir, &catalog)?;
            let d = diff(&p, &catalog)?;
            print_diff(&d);

            let files = profile::config_files(&p, &dir)?;
            let home = rot_sys::fsutil::xdg_config_home()?;
            let src_root = dir.join("config");
            let changed: Vec<&std::path::PathBuf> = files
                .iter()
                .filter(|f| {
                    rot_sys::fsutil::read_bytes_capped(&src_root.join(f), 64 << 20).ok()
                        != rot_sys::fsutil::read_bytes_capped(&home.join(f), 64 << 20).ok()
                })
                .collect();
            if d.install.is_empty() && changed.is_empty() {
                println!("Nothing to apply.");
                return Ok(());
            }
            if !changed.is_empty() {
                println!(
                    "Files to write in {} (existing ones are kept as *.rot-bak):",
                    home.display()
                );
                for f in &changed {
                    println!("  {}", f.display());
                }
            }
            if !confirm("Apply this profile?", yes)? {
                return Ok(());
            }
            if !d.install.is_empty() {
                transact(
                    &Transaction::install(d.install.iter().cloned().collect()),
                    yes,
                )?;
            }
            for f in changed {
                write_with_backup(
                    &rot_sys::fsutil::read_bytes_capped(&src_root.join(f), 64 << 20)?,
                    &home.join(f),
                )?;
            }
            if !d.install_aur.is_empty() {
                eprintln!(
                    "AUR packages to review and install with paru: {}",
                    d.install_aur.iter().cloned().collect::<Vec<_>>().join(" ")
                );
            }
            Ok(())
        }
    }
}

fn diff(p: &Profile, catalog: &Catalog) -> Result<profile::Diff> {
    profile::diff(
        p,
        catalog,
        &pacman::installed()?,
        &pacman::explicit()?,
        current_desktop().as_deref(),
        crate::pkg::platform(),
        pacman::multilib_enabled(),
    )
}

fn print_diff(d: &profile::Diff) {
    if d.install.is_empty()
        && d.install_aur.is_empty()
        && d.not_in_profile.is_empty()
        && d.skipped_groups.is_empty()
        && d.desktop_change.is_none()
    {
        println!("This system already matches the profile's package selection.");
        return;
    }
    let list = |label: &str, s: &std::collections::BTreeSet<String>| {
        if !s.is_empty() {
            println!(
                "{label} ({}):\n  {}",
                s.len(),
                s.iter().cloned().collect::<Vec<_>>().join(" ")
            );
        }
    };
    list("Install", &d.install);
    list("Install from AUR (manual review)", &d.install_aur);
    list(
        "Installed here but not in the profile (kept)",
        &d.not_in_profile,
    );
    for (g, why) in &d.skipped_groups {
        println!("Skipped group {g}: {why}");
    }
    if let Some((from, to)) = &d.desktop_change {
        println!(
            "Desktop session: {} -> {}",
            from.as_deref().unwrap_or("none"),
            to.as_deref().unwrap_or("none")
        );
    }
}

fn write_with_backup(contents: &[u8], dst: &std::path::Path) -> Result<()> {
    if std::fs::symlink_metadata(dst).is_ok() {
        let bak = (0..10_000u32)
            .map(|i| {
                let mut b = dst.as_os_str().to_owned();
                b.push(if i == 0 {
                    ".rot-bak".to_string()
                } else {
                    format!(".rot-bak.{i}")
                });
                std::path::PathBuf::from(b)
            })
            .find(|b| std::fs::symlink_metadata(b).is_err())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{} has 10000 backups already; remove old *.rot-bak.* files",
                    dst.display()
                )
            })?;
        std::fs::rename(dst, &bak)?;
    }
    rot_sys::fsutil::atomic_write(dst, contents, 0o644)
}
