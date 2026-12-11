use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use rot_core::catalog::{self, Catalog};
use rot_core::greeter::{Greeter, TUIGREET, command_of, with_command};
use rot_core::pacman::{KEYRING_DB, ROT_KEYRING, UPDATES_STATE};
use rot_storage::receipt::RECEIPT_PATH;
use rot_storage::{Receipt, Step, write_file_step};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::recovery;

const TUIGREET_PACKAGE: &str = "greetd-tuigreet";

const GREETD_PACKAGE: &str = "greetd";

const GREETD_UNIT: &str = "greetd.service";

const GREETD_DEFAULT: &str = "[terminal]\nvt = 1\n\n[default_session]\ncommand = \"agreety --cmd /bin/sh\"\nuser = \"greeter\"\n";

pub const ROT_UNITS: &[(&str, &str)] = &[("rot-update-check.timer", "timers.target.wants")];

pub const PACMAN_CONF: &str = "/etc/pacman.conf";
pub const GREETD_CONF: &str = "/etc/greetd/config.toml";
pub const PLYMOUTHD_CONF: &str = "/etc/plymouth/plymouthd.conf";
pub const ROT_TRUSTED: &str = "/usr/share/pacman/keyrings/rot-trusted";

const UPDATE_STATE: [&str; 3] = [KEYRING_DB, UPDATES_STATE, "/var/cache/rot-update-check"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub rot_packages: BTreeSet<String>,
    pub installed: BTreeSet<String>,
    pub pacman_conf: String,
    pub greetd_conf: Option<String>,

    pub greetd_owners: BTreeSet<String>,

    pub greetd_pam_owner: Option<String>,

    pub greetd_from_installer: bool,

    pub plymouthd_conf: Option<String>,

    pub plymouth_theme_owner: Option<String>,

    pub enabled_units: Vec<String>,

    pub keys: Vec<String>,

    pub update_state: Vec<String>,

    pub recovery: Vec<Step>,
}

fn greeter_of(conf: &str) -> Option<Greeter> {
    let table: toml::Table = toml::from_str(conf).ok()?;
    Greeter::parse(command_of(&table)?).ok()
}

fn pam_service(conf: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(conf).ok()?;
    Some(table.get("general")?.get("service")?.as_str()?.to_string())
}

fn plymouth_theme(conf: &str) -> Option<&str> {
    conf.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "Theme")
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

fn owner(path: &str, cancel: &CancelToken) -> Option<String> {
    let out = Cmd::tool("pacman")
        .ok()?
        .args(["-Qqo", "--", path])
        .capture(cancel)
        .ok()?;
    out.success().then(|| out.stdout_str().trim().to_string())
}

impl Facts {
    pub fn read() -> Result<Facts> {
        let cancel = CancelToken::new();
        let rot_packages = catalog::rot_packages(&Catalog::system()?)
            .into_iter()
            .collect();
        let installed = rot_core::pacman::installed()?;
        let pacman_conf = rot_sys::fsutil::read_capped(Path::new(PACMAN_CONF), 1 << 20)
            .with_context(|| format!("reading {PACMAN_CONF}"))?;
        let greetd_conf = rot_sys::fsutil::read_opt(Path::new(GREETD_CONF))?;
        let greetd_owners = greetd_conf
            .as_deref()
            .and_then(greeter_of)
            .map(|g| g.programs())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| {
                let path = if p.starts_with('/') {
                    p
                } else {
                    rot_sys::tools::find(&p)?.to_string_lossy().into_owned()
                };
                owner(&path, &cancel)
            })
            .collect();
        let greetd_pam_owner = greetd_conf.as_deref().and_then(pam_service).and_then(|s| {
            ["/etc/pam.d", "/usr/lib/pam.d"]
                .iter()
                .map(|d| format!("{d}/{s}"))
                .find(|p| Path::new(p).exists())
                .and_then(|p| owner(&p, &cancel))
        });
        let greetd_from_installer = Receipt::load(Path::new(RECEIPT_PATH))
            .is_ok_and(|r| r.packages.iter().any(|p| p == GREETD_PACKAGE));
        let plymouthd_conf = rot_sys::fsutil::read_opt(Path::new(PLYMOUTHD_CONF))?;
        let plymouth_theme_owner =
            plymouthd_conf
                .as_deref()
                .and_then(plymouth_theme)
                .and_then(|t| {
                    owner(
                        &format!("/usr/share/plymouth/themes/{t}/{t}.plymouth"),
                        &cancel,
                    )
                });
        let enabled_units = ROT_UNITS
            .iter()
            .filter(|(u, wants)| Path::new(&format!("/etc/systemd/system/{wants}/{u}")).exists())
            .map(|(u, _)| u.to_string())
            .collect();
        let keys = rot_sys::fsutil::read_capped(Path::new(ROT_TRUSTED), 1 << 20)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split(':').next())
            .filter(|f| f.len() == 40 && f.chars().all(|c| c.is_ascii_hexdigit()))
            .filter(|f| {
                Cmd::tool("pacman-key")
                    .ok()
                    .and_then(|c| c.args(["--list-keys", *f]).capture(&cancel).ok())
                    .is_some_and(|o| o.success())
            })
            .map(str::to_string)
            .collect();
        let update_state = UPDATE_STATE
            .iter()
            .filter(|p| Path::new(p).exists())
            .map(|p| p.to_string())
            .collect();
        Ok(Facts {
            rot_packages,
            installed,
            pacman_conf,
            greetd_conf,
            greetd_owners,
            greetd_pam_owner,
            greetd_from_installer,
            plymouthd_conf,
            plymouth_theme_owner,
            enabled_units,
            keys,
            update_state,
            recovery: recovery::removal_steps(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerPlan {
    pub packages: Vec<String>,
    pub lines: Vec<String>,
    pub steps: Vec<Step>,
}

fn backup(path: &str, stamp: &str) -> Step {
    let to = format!("{path}.rot-removed-{stamp}");
    Step::new(
        format!("Back up {path} as {to}"),
        "cp",
        ["-a", "--update=none-fail", path, to.as_str()],
        format!(
            "Nothing was changed. {to} may exist from an earlier attempt; move it away and retry."
        ),
    )
}

fn replace_file(path: &str, contents: &str) -> [Step; 2] {
    let next = format!("{path}.rot-new");
    [
        write_file_step(&next, contents, 0o644),
        Step::new(
            format!("Replace {path}"),
            "mv",
            ["-f", "--", next.as_str(), path],
            format!("{path} is unchanged; the new contents are in {next}. Retry."),
        ),
    ]
}

pub fn plan(f: &Facts, stamp: &str) -> Result<LayerPlan> {
    let packages: Vec<String> = f
        .rot_packages
        .iter()
        .map(String::as_str)
        .chain([ROT_KEYRING])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|p| f.installed.contains(*p))
        .map(str::to_string)
        .collect();
    if packages.is_empty() {
        bail!("No Rot package is installed; this system is already plain Arch Linux.");
    }
    let mut lines = vec![format!(
        "Remove Rot's packages and the dependencies nothing else needs: {}.",
        packages.join(", ")
    )];
    let mut steps = Vec::new();
    let new_pacman = rot_core::pacman::conf_without_rot(&f.pacman_conf);
    if new_pacman != f.pacman_conf {
        lines.push(format!(
            "Remove the [rot] repository from {PACMAN_CONF} (backup {PACMAN_CONF}.rot-removed-{stamp})."
        ));
        steps.push(backup(PACMAN_CONF, stamp));
        steps.extend(replace_file(PACMAN_CONF, &new_pacman));
    }
    let removed = |o: &Option<String>| o.as_ref().is_some_and(|o| packages.contains(o));
    let greeter_owner = f.greetd_owners.iter().find(|o| packages.contains(*o));
    let pam_removed = removed(&f.greetd_pam_owner);
    let mut units: Vec<&str> = f.enabled_units.iter().map(String::as_str).collect();
    if let Some(conf) = &f.greetd_conf
        && (greeter_owner.is_some() || pam_removed)
    {
        let current = greeter_of(conf).map_or_else(|| "its greeter".into(), |g| g.render());
        let backup_note = format!("backup {GREETD_CONF}.rot-removed-{stamp}");
        let fallback = match greeter_owner {
            Some(owner) if f.greetd_from_installer => {
                lines.push(format!(
                    "The login screen (greetd, installed by Rot's installer) starts {current} from {owner}: greetd is switched off and gets its default configuration back ({backup_note}), so the text login on the console takes over, as on a plain Arch Linux system. Enable another display manager to log in graphically."
                ));
                units.push(GREETD_UNIT);
                GREETD_DEFAULT.to_string()
            }
            _ => {
                let mut table = match greeter_owner {
                    Some(owner) => {
                        lines.push(format!(
                            "The login screen starts {current} from {owner}: {TUIGREET} will take its place and offer the installed sessions ({backup_note}). Install another desktop first if you want a graphical session."
                        ));
                        if !f.installed.contains(TUIGREET_PACKAGE) {
                            lines.push(format!(
                                "Install {TUIGREET_PACKAGE} (it provides {TUIGREET}), the replacement login screen."
                            ));
                            steps.push(Step::new(
                                format!(
                                    "Install {TUIGREET_PACKAGE} (a full system upgrade, after a snapshot)"
                                ),
                                rot_core::helper::PATH,
                                ["pacman-install", TUIGREET_PACKAGE],
                                "Nothing of Rot was removed yet. Check the network and retry.",
                            ));
                        }
                        with_command(conf, &Greeter::tuigreet(None)).map_err(|e| anyhow!("{e}"))?
                    }
                    None => {
                        toml::from_str(conf).with_context(|| format!("reading {GREETD_CONF}"))?
                    }
                };
                if pam_removed
                    && let Some(general) = table.get_mut("general").and_then(|g| g.as_table_mut())
                {
                    general.remove("service");
                    if general.is_empty() {
                        table.remove("general");
                    }
                    lines.push(format!(
                        "greetd logs users in through the PAM service of {}, which is removed: it goes back to its own PAM service ({backup_note}).",
                        f.greetd_pam_owner.as_deref().unwrap_or("a Rot package")
                    ));
                }
                toml::to_string(&table).with_context(|| format!("writing {GREETD_CONF}"))?
            }
        };
        steps.push(backup(GREETD_CONF, stamp));
        steps.extend(replace_file(GREETD_CONF, &fallback));
    }
    let splash = match (&f.plymouthd_conf, &f.plymouth_theme_owner) {
        (Some(conf), Some(owner)) if packages.contains(owner) => Some((conf, owner)),
        _ => None,
    };
    if let Some((conf, owner)) = splash {
        lines.push(format!(
            "The boot splash uses a theme from {owner}: {PLYMOUTHD_CONF} goes back to Plymouth's default theme (backup {PLYMOUTHD_CONF}.rot-removed-{stamp}) and the initramfs images are rebuilt without it."
        ));
        let without: String = conf
            .lines()
            .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != "Theme"))
            .map(|l| format!("{l}\n"))
            .collect();
        steps.push(backup(PLYMOUTHD_CONF, stamp));
        steps.extend(replace_file(PLYMOUTHD_CONF, &without));
    }
    for u in units {
        if u != GREETD_UNIT {
            lines.push(format!("Disable {u}."));
        }
        steps.push(Step::new(
            format!("Disable {u}"),
            "systemctl",
            ["disable", u],
            "Only configuration was changed so far (backups next to the files). Retry.",
        ));
    }
    if !f.recovery.is_empty() {
        lines.push(format!(
            "Delete Rot's rescue and last known-good boot entries, the kernel copies in {}, the writable known-good copy and the known-good snapshots.",
            recovery::known_good_dir()
        ));
        steps.extend(f.recovery.iter().cloned());
    }
    let mut args = vec![
        "-Rs".to_string(),
        "--noconfirm".into(),
        "--noprogressbar".into(),
        "--".into(),
    ];
    args.extend(packages.iter().cloned());
    steps.push(Step::new(
        format!("Remove {} Rot packages", packages.len()),
        "pacman",
        args,
        "pacman changes nothing when a transaction fails: Rot's packages are still installed. Fix the reported problem (another package may depend on a Rot package) and retry; restore the backed-up files to undo the configuration changes.",
    ));
    let keyring_removed = packages.iter().any(|p| p == ROT_KEYRING);
    for k in f.keys.iter().filter(|_| !keyring_removed) {
        lines.push(format!(
            "Remove Rot's signing key {k} from pacman's keyring."
        ));
        steps.push(Step::new(
            format!("Remove Rot's signing key {k} from pacman's keyring"),
            "pacman-key",
            ["--delete", k.as_str()],
            "Rot's packages are removed; only the key is left (harmless). Retry with `pacman-key --delete <fingerprint>`.",
        ));
    }
    if splash.is_some() {
        steps.push(Step::new(
            "Rebuild the initramfs images without Rot's boot splash",
            "mkinitcpio",
            ["-P"],
            "Rot's packages are removed; the current initramfs images still show Rot's boot splash and boot normally. Run `mkinitcpio -P` again and read its errors.",
        ));
    }
    if !f.update_state.is_empty() {
        lines.push(format!(
            "Delete the state of Rot's updates: {}.",
            f.update_state.join(", ")
        ));
        let mut args = vec!["-rf".to_string(), "--".into()];
        args.extend(f.update_state.iter().cloned());
        steps.push(Step::new(
            "Delete the state of Rot's updates",
            "rm",
            args,
            "Rot's packages are removed; only these leftovers remain (harmless). Delete them by hand.",
        ));
    }
    lines.push(format!("Kept: home directories and ~/.config/rot, /etc/rot, {RECEIPT_PATH} (`rot-install --uninstall` finds Rot's partitions and boot entries through it), the boot entries named rot-* and /etc/mkinitcpio.conf.d/rot.conf (this system boots with them), the rot-update system user (pacman never deletes users) and every other package."));
    Ok(LayerPlan {
        packages,
        lines,
        steps,
    })
}
