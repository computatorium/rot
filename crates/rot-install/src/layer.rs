use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rot_core::catalog::{self, Catalog};
use rot_core::greeter::{Greeter, TUIGREET, command_of, with_command};
use rot_storage::{Step, write_file_step};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::recovery;

pub const KEYRING: &str = "rot-keyring";

const TUIGREET_PACKAGE: &str = "greetd-tuigreet";

pub const ROT_UNITS: &[(&str, &str)] = &[("rot-update-check.timer", "timers.target.wants")];

pub const PACMAN_CONF: &str = "/etc/pacman.conf";
pub const GREETD_CONF: &str = "/etc/greetd/config.toml";
pub const ROT_TRUSTED: &str = "/usr/share/pacman/keyrings/rot-trusted";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub rot_packages: BTreeSet<String>,
    pub installed: BTreeSet<String>,
    pub pacman_conf: String,
    pub greetd_conf: Option<String>,

    pub greetd_owners: BTreeSet<String>,

    pub enabled_units: Vec<String>,

    pub keys: Vec<String>,

    pub recovery: Vec<Step>,
}

fn greeter_of(conf: &str) -> Option<Greeter> {
    let table: toml::Table = toml::from_str(conf).ok()?;
    Greeter::parse(command_of(&table)?).ok()
}

pub fn pacman_conf_without_rot(conf: &str) -> String {
    let lines: Vec<&str> = conf.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t == "[rot]" {
            skipping = true;
            if out
                .last()
                .is_some_and(|l| l.trim_start().starts_with('#') && l.ends_with("(Rot)"))
            {
                out.pop();
            }
            continue;
        }
        if skipping {
            let next_section = t.starts_with('[')
                || (t.starts_with('#')
                    && lines.get(i + 1).is_some_and(|n| n.trim().starts_with('[')));
            if next_section {
                skipping = false;
            } else {
                continue;
            }
        }
        out.push(line);
    }
    let mut s = out.join("\n");
    while s.ends_with("\n\n") || s.ends_with('\n') {
        s.pop();
    }
    s.push('\n');
    s
}

impl Facts {
    pub fn read() -> Result<Facts> {
        let cancel = CancelToken::new();
        let rot_packages = catalog::rot_packages(&Catalog::system()?)
            .into_iter()
            .collect();
        let installed = rot_core::pacman::installed()?;
        let pacman_conf = rot_sys::fsutil::read_capped(std::path::Path::new(PACMAN_CONF), 1 << 20)
            .with_context(|| format!("reading {PACMAN_CONF}"))?;
        let greetd_conf =
            rot_sys::fsutil::read_capped(std::path::Path::new(GREETD_CONF), 1 << 20).ok();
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
                let out = Cmd::tool("pacman")
                    .ok()?
                    .args(["-Qqo", "--", path.as_str()])
                    .capture(&cancel)
                    .ok()?;
                out.success().then(|| out.stdout_str().trim().to_string())
            })
            .collect();
        let enabled_units = ROT_UNITS
            .iter()
            .filter(|(u, wants)| Path::new(&format!("/etc/systemd/system/{wants}/{u}")).exists())
            .map(|(u, _)| u.to_string())
            .collect();
        let keys = rot_sys::fsutil::read_capped(std::path::Path::new(ROT_TRUSTED), 1 << 20)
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
        let snapshots = rot_storage::snapshot::list(Path::new("/.snapshots")).unwrap_or_default();
        Ok(Facts {
            rot_packages,
            installed,
            pacman_conf,
            greetd_conf,
            greetd_owners,
            enabled_units,
            keys,
            recovery: recovery::removal_steps(&snapshots),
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
        .chain([KEYRING])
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
    let new_pacman = pacman_conf_without_rot(&f.pacman_conf);
    if new_pacman != f.pacman_conf {
        lines.push(format!(
            "Remove the [rot] repository from {PACMAN_CONF} (backup {PACMAN_CONF}.rot-removed-{stamp})."
        ));
        steps.push(backup(PACMAN_CONF, stamp));
        steps.extend(replace_file(PACMAN_CONF, &new_pacman));
    }
    if let Some(conf) = &f.greetd_conf
        && let Some(owner) = f.greetd_owners.iter().find(|o| packages.contains(*o))
        && let Some(current) = greeter_of(conf)
        && let Ok(table) = with_command(conf, &Greeter::tuigreet(None))
        && let Ok(fallback) = toml::to_string(&table)
    {
        lines.push(format!(
            "The login screen starts {} from {owner}: {TUIGREET} will take its place and offer the installed sessions (backup {GREETD_CONF}.rot-removed-{stamp}). Install another desktop first if you want a graphical session.",
            current.render()
        ));
        if !f.installed.contains(TUIGREET_PACKAGE) {
            lines.push(format!(
                "Install {TUIGREET_PACKAGE} (it provides {TUIGREET}), the replacement login screen."
            ));
            steps.push(Step::new(
                format!("Install {TUIGREET_PACKAGE}"),
                "pacman",
                [
                    "-S",
                    "--needed",
                    "--noconfirm",
                    "--noprogressbar",
                    "--",
                    TUIGREET_PACKAGE,
                ],
                "Nothing was changed. Check the network and retry.",
            ));
        }
        steps.push(backup(GREETD_CONF, stamp));
        steps.extend(replace_file(GREETD_CONF, &fallback));
    }
    for u in &f.enabled_units {
        lines.push(format!("Disable {u}."));
        steps.push(Step::new(
            format!("Disable {u}"),
            "systemctl",
            ["disable", u.as_str()],
            "Only configuration was changed so far (backups next to the files). Retry.",
        ));
    }
    if !f.recovery.is_empty() {
        lines.push(format!(
            "Delete Rot's last known-good boot entry, its kernel copy in {} and the known-good snapshots.",
            recovery::KNOWN_GOOD_DIR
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
    let keyring_removed = packages.iter().any(|p| p == "rot-keyring");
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
    lines.push("Kept: home directories and ~/.config/rot, /etc/rot, /var/lib/rot (the installation receipt) and every other package.".into());
    Ok(LayerPlan {
        packages,
        lines,
        steps,
    })
}
