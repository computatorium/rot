//! Removing the Rot layer from an installed system, which stays a working,
//! conventional Arch Linux (Principle 2): Rot's packages are removed with
//! pacman, Rot's repository leaves `/etc/pacman.conf`, a greetd login that
//! starts a program of a removed package falls back to tuigreet's session
//! menu, Rot's units are disabled and Rot's signing key leaves pacman's
//! keyring. Home directories, `~/.config/rot`, `/etc/rot` and the receipt
//! are kept. Every changed file is backed up first under a unique name.
//!
//! [`Facts::read`] reads the system; [`plan`] is pure.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rot_storage::{Step, write_file_step};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

/// Every package `arch/pkgbuilds/rot` builds (checked by a test).
pub const ROT_PACKAGES: &[&str] = &[
    "rot-keyring",
    "rot-cli",
    "rot-data",
    "rot-branding",
    "rot-defaults",
    "rot-wm",
    "rot-install",
    "rot-launch",
    "rot-settings",
    "rot-monitor",
    "rot-software",
    "rot-explorer",
    "rot-clock",
    "rot-shell",
];

/// Units Rot's packages ship that the installer may have enabled.
pub const ROT_UNITS: &[(&str, &str)] = &[("rot-update-check.timer", "timers.target.wants")];

pub const PACMAN_CONF: &str = "/etc/pacman.conf";
pub const GREETD_CONF: &str = "/etc/greetd/config.toml";
pub const ROT_TRUSTED: &str = "/usr/share/pacman/keyrings/rot-trusted";

/// What the plan needs from the system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub installed: BTreeSet<String>,
    pub pacman_conf: String,
    pub greetd_conf: Option<String>,
    /// The package owning the program greetd's default session starts with `--cmd`.
    pub greetd_cmd_owner: Option<String>,
    /// Rot units that are enabled.
    pub enabled_units: Vec<String>,
    /// Fingerprints of Rot's keys present in pacman's keyring.
    pub keys: Vec<String>,
}

/// The program after tuigreet's `--cmd` in greetd's default session.
pub fn greetd_cmd(conf: &str) -> Option<String> {
    let v: toml::Value = toml::from_str(conf).ok()?;
    let cmd = v.get("default_session")?.get("command")?.as_str()?;
    let mut words = cmd.split_whitespace();
    words.find(|w| *w == "--cmd")?;
    words.next().map(str::to_string)
}

/// greetd's configuration without `--cmd <program> [args]` in the default
/// session (tuigreet then offers the installed sessions). Only that line changes.
pub fn greetd_without_cmd(conf: &str) -> String {
    let mut out = String::new();
    let mut in_default = false;
    for line in conf.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_default = t == "[default_session]";
        }
        if in_default && t.starts_with("command") && t.contains("--cmd") {
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            let value = value.trim().trim_matches('"');
            let mut words: Vec<&str> = Vec::new();
            let mut it = value.split_whitespace().peekable();
            while let Some(w) = it.next() {
                if w == "--cmd" {
                    // the program and its arguments up to the next option
                    while it.peek().is_some_and(|n| !n.starts_with("--")) {
                        it.next();
                    }
                    continue;
                }
                words.push(w);
            }
            out.push_str(&format!("{}= \"{}\"\n", key, words.join(" ")));
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `/etc/pacman.conf` without the `[rot]` repository (and the `# … (Rot)`
/// comment the installer puts above it).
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
    /// Read the running system (root needed for the keyring check).
    pub fn read() -> Result<Facts> {
        let cancel = CancelToken::new();
        let installed = rot_core::pacman::installed()?;
        let pacman_conf = rot_sys::fsutil::read_capped(std::path::Path::new(PACMAN_CONF), 1 << 20)
            .with_context(|| format!("reading {PACMAN_CONF}"))?;
        let greetd_conf =
            rot_sys::fsutil::read_capped(std::path::Path::new(GREETD_CONF), 1 << 20).ok();
        let greetd_cmd_owner = greetd_conf.as_deref().and_then(greetd_cmd).and_then(|p| {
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
        });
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
        Ok(Facts {
            installed,
            pacman_conf,
            greetd_conf,
            greetd_cmd_owner,
            enabled_units,
            keys,
        })
    }
}

/// A reviewed layer removal.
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

/// Plan the removal. `stamp` (UTC `YYYYMMDDTHHMMSS`) names the backups.
pub fn plan(f: &Facts, stamp: &str) -> Result<LayerPlan> {
    let packages: Vec<String> = ROT_PACKAGES
        .iter()
        .filter(|p| f.installed.contains(**p))
        .map(|p| p.to_string())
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
        steps.push(write_file_step(PACMAN_CONF, &new_pacman, 0o644));
    }
    if let (Some(conf), Some(owner)) = (&f.greetd_conf, &f.greetd_cmd_owner)
        && packages.contains(owner)
    {
        lines.push(format!(
            "The login screen starts {} from {owner}: tuigreet will offer the installed sessions instead (backup {GREETD_CONF}.rot-removed-{stamp}). Install another desktop first if you want a graphical session.",
            greetd_cmd(conf).unwrap_or_default()
        ));
        steps.push(backup(GREETD_CONF, stamp));
        steps.push(write_file_step(
            GREETD_CONF,
            &greetd_without_cmd(conf),
            0o644,
        ));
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
    for k in &f.keys {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_list_matches_the_pkgbuild() {
        let pkgbuild = rot_sys::fsutil::read_capped(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../arch/pkgbuilds/rot/PKGBUILD"),
            1 << 20,
        )
        .unwrap();
        let line = pkgbuild
            .lines()
            .find(|l| l.starts_with("pkgname=("))
            .unwrap();
        let names: Vec<&str> = line
            .trim_start_matches("pkgname=(")
            .trim_end_matches(')')
            .split_whitespace()
            .collect();
        assert_eq!(names, ROT_PACKAGES);
    }

    #[test]
    fn pacman_conf_loses_only_rot() {
        let conf = "[options]\nHoldPkg = pacman\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n\n# Rot (Rot)\n[rot]\nServer = https://x/repo-$arch\n\n# Asahi (Rot)\n[asahi-alarm]\nServer = y\n";
        assert_eq!(
            pacman_conf_without_rot(conf),
            "[options]\nHoldPkg = pacman\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n\n# Asahi (Rot)\n[asahi-alarm]\nServer = y\n"
        );
        let plain = "[options]\n\n[core]\nInclude = m\n";
        assert_eq!(pacman_conf_without_rot(plain), plain);
    }

    #[test]
    fn greetd_session_falls_back_to_the_menu() {
        let conf = crate::files::greetd_config("rot-wm");
        assert_eq!(greetd_cmd(&conf).as_deref(), Some("rot-wm"));
        let new = greetd_without_cmd(&conf);
        assert!(new.contains(
            "command = \"tuigreet --time --remember --remember-user-session --asterisks\""
        ));
        assert!(new.contains("user = \"greeter\"") && new.contains("vt = 1"));
        assert_eq!(greetd_cmd(&new), None);
        toml::from_str::<toml::Value>(&new).unwrap();
    }

    #[test]
    fn plan_steps() {
        let f = Facts {
            installed: ["rot-cli", "rot-wm", "linux", "rot-keyring"]
                .map(String::from)
                .into(),
            pacman_conf: "[core]\nInclude = m\n\n[rot]\nServer = s\n".into(),
            greetd_conf: Some(crate::files::greetd_config("rot-wm")),
            greetd_cmd_owner: Some("rot-wm".into()),
            enabled_units: vec!["rot-update-check.timer".into()],
            keys: vec!["A".repeat(40)],
        };
        let p = plan(&f, "20261209T000000").unwrap();
        assert_eq!(p.packages, ["rot-keyring", "rot-cli", "rot-wm"]);
        let progs: Vec<&str> = p.steps.iter().map(|s| s.program.as_str()).collect();
        assert_eq!(
            progs,
            [
                "cp",
                "install",
                "cp",
                "install",
                "systemctl",
                "pacman",
                "pacman-key"
            ]
        );
        assert!(p.steps[5].args.ends_with(&[
            "rot-keyring".into(),
            "rot-cli".into(),
            "rot-wm".into()
        ]));
        let none = Facts {
            installed: ["linux".to_string()].into(),
            ..f
        };
        assert!(plan(&none, "1").is_err());
    }
}
