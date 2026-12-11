//! No secret is ever written to these files.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use crate::install::catalog::{Catalog, Release};
use crate::install::hardware::{self, Nvidia, Recommendations};
use crate::install::model::Choices;
use crate::install::probe::Probe;
use crate::install::selection::Mode;
use crate::install::storage::{MAPPER, Plan};

/// As Rot's flake.nix declares them; a seeded lock must match their `original` or Nix re-locks online.
const NIXPKGS_OWNER: &str = "NixOS";
const NIXPKGS_REPO: &str = "nixpkgs";
const APPLE_OWNER: &str = "nix-community";
const APPLE_REPO: &str = "nixos-apple-silicon";

pub fn nix_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn nix_attr(s: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "if", "then", "else", "assert", "with", "let", "in", "rec", "inherit", "or",
    ];
    let mut chars = s.chars();
    let valid = match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '\'')
        }
        _ => false,
    };
    if valid && !KEYWORDS.contains(&s) {
        s.to_string()
    } else {
        nix_str(s)
    }
}

/// A single-line comment that cannot break out of the comment.
fn comment(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn nix_float(f: f64) -> String {
    let s = format!("{f}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

#[derive(Clone, Debug)]
pub struct GeneratedHost {
    pub host: String,
    pub files: Vec<(String, String)>,
    pub lock_seeded: bool,
}

pub fn state_version(release: &Release) -> Result<String> {
    let valid = |v: &str| {
        let parts: Vec<&str> = v.split('.').collect();
        parts.len() == 2
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
    };
    if let Some(v) = &release.state_version {
        if valid(v) {
            return Ok(v.clone());
        }
        bail!("the catalog's stateVersion {v:?} is not of the form YY.MM");
    }
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in os.lines() {
        if let Some(v) = line.strip_prefix("VERSION_ID=") {
            let v = v.trim().trim_matches('"');
            if valid(v) {
                return Ok(v.to_string());
            }
        }
    }
    bail!(
        "could not determine system.stateVersion: the catalog has none and /etc/os-release has no VERSION_ID of the form YY.MM"
    )
}

pub struct HostInputs<'a> {
    pub catalog: &'a Catalog,
    pub probe: &'a Probe,
    pub rec: &'a Recommendations,
    pub choices: &'a Choices,
    /// `None` on a first start, which keeps the running system's file systems.
    pub plan: Option<&'a Plan>,
    /// Output of `nixos-generate-config --no-filesystems --show-hardware-config`, or without a
    /// plan the running system's hardware-configuration.nix, kept as it is.
    pub hardware_scan: &'a str,
}

pub fn generate(i: &HostInputs<'_>) -> Result<GeneratedHost> {
    let release = &i.catalog.release;
    let flake_url = release.flake_url.as_deref().context(
        "this installer image does not name a published Rot flake (release.flakeUrl is null), so it cannot write a host flake that follows Rot. Use an existing host flake instead, or an installer built from a published release.",
    )?;
    let host = i.choices.account.hostname.trimmed().to_string();
    if let Some(e) = crate::install::settings::hostname_error(&host) {
        bail!("{e}");
    }
    let system = i.probe.nix_system.context("unsupported architecture")?;
    let platform = i.probe.platform.context("unsupported platform")?;

    let mut files = vec![
        (
            "flake.nix".to_string(),
            flake_nix(flake_url, &host, system, platform.id()),
        ),
        (
            "configuration.nix".to_string(),
            configuration_nix(i, &host, &state_version(release)?)?,
        ),
        ("rot.json".to_string(), rot_json(i)?),
        ("rot.nix".to_string(), rot_nix(i)),
        (
            "hardware-configuration.nix".to_string(),
            match i.plan {
                Some(plan) => hardware_nix(i.hardware_scan, plan)?,
                None => i.hardware_scan.to_string(),
            },
        ),
    ];
    let lock = flake_lock(release)?;
    let lock_seeded = lock.is_some();
    if let Some(l) = lock {
        files.push(("flake.lock".to_string(), l));
    }
    Ok(GeneratedHost {
        host,
        files,
        lock_seeded,
    })
}

pub fn flake_nix(flake_url: &str, host: &str, system: &str, platform: &str) -> String {
    format!(
        r#"{{
  description = {desc};

  inputs = {{
    rot.url = {url};
    nixpkgs.follows = "rot/nixpkgs";
  }};

  outputs =
    {{
      self,
      rot,
      nixpkgs,
      ...
    }}:
    {{
      nixosConfigurations.{attr} = rot.lib.mkSystem {{
        system = {system};
        platform = {platform};
        hostName = {host};
        hostSource = self;
        inherit nixpkgs;
        modules = [
          ./configuration.nix
          ./hardware-configuration.nix
          ./rot.nix
        ];
      }};
    }};
}}
"#,
        desc = nix_str(&format!("Rot host {host}")),
        url = nix_str(flake_url),
        attr = nix_str(host),
        system = nix_str(system),
        platform = nix_str(platform),
        host = nix_str(host),
    )
}

fn configuration_nix(i: &HostInputs<'_>, host: &str, state_version: &str) -> Result<String> {
    let c = i.choices;
    let user = c.account.user.trimmed();
    if let Some(e) = c.account.user_error() {
        bail!("{e}");
    }
    let enabled = c.enabled_groups(i.catalog, i.probe);
    let mut groups: Vec<&str> = vec!["wheel", "networkmanager"];
    if enabled.contains("print-scan") {
        groups.extend(["lp", "scanner"]);
    }
    if enabled.contains("virtual-machines") {
        groups.push("libvirtd");
    }
    let groups: Vec<String> = groups.iter().map(|g| nix_str(g)).collect();
    let desktop = c.selection.desktop(i.catalog);

    let mut s = String::new();
    writeln!(
        s,
        "# Settings for {}, written by rot-install.",
        comment(host)
    )?;
    writeln!(s, "#")?;
    writeln!(
        s,
        "# This file is yours: edit it with `rot edit` and apply the result with"
    )?;
    writeln!(
        s,
        "# `rot apply`. Rot's own choices (desktop, application groups, appearance,"
    )?;
    writeln!(
        s,
        "# hardware) are in rot.json, changed with `rot set` and `rot group`; options"
    )?;
    writeln!(
        s,
        "# are listed in `man configuration.nix` and explained by `rot option NAME`."
    )?;
    writeln!(s, "{{ config, lib, pkgs, ... }}:")?;
    writeln!(s)?;
    writeln!(s, "{{")?;
    writeln!(s, "  networking.hostName = {};", nix_str(host))?;
    writeln!(s)?;
    writeln!(s, "  time.timeZone = {};", nix_str(&c.locale.timezone))?;
    writeln!(s, "  i18n.defaultLocale = {};", nix_str(&c.locale.locale))?;
    writeln!(
        s,
        "  console.keyMap = {};",
        nix_str(&c.locale.console_keymap)
    )?;
    writeln!(s, "  services.xserver.xkb = {{")?;
    writeln!(s, "    layout = {};", nix_str(&c.locale.xkb_layout))?;
    writeln!(s, "    variant = {};", nix_str(&c.locale.xkb_variant))?;
    writeln!(s, "  }};")?;
    writeln!(s)?;
    writeln!(s, "  users.users.{} = {{", nix_attr(user))?;
    writeln!(s, "    isNormalUser = true;")?;
    if !c.account.full_name.is_empty() {
        writeln!(
            s,
            "    description = {};",
            nix_str(c.account.full_name.trimmed())
        )?;
    }
    writeln!(s, "    extraGroups = [ {} ];", groups.join(" "))?;
    writeln!(s, "  }};")?;
    if c.boot.autologin {
        writeln!(s)?;
        writeln!(s, "  # Automatic login, chosen during installation.")?;
        if desktop.graphical() {
            writeln!(s, "  services.displayManager.autoLogin = {{")?;
            writeln!(s, "    enable = true;")?;
            writeln!(s, "    user = {};", nix_str(user))?;
            writeln!(s, "  }};")?;
        } else {
            writeln!(s, "  services.getty.autologinUser = {};", nix_str(user))?;
        }
    }
    writeln!(s)?;
    writeln!(
        s,
        "  boot.loader.timeout = {};",
        c.boot
            .timeout(c.storage.mode == crate::install::storage::Mode::Alongside)
    )?;
    writeln!(s)?;
    writeln!(
        s,
        "  # The NixOS release this installation started with. Keep it unchanged"
    )?;
    writeln!(
        s,
        "  # across updates; it guards stateful data formats, not the package set."
    )?;
    writeln!(s, "  system.stateVersion = {};", nix_str(state_version))?;
    writeln!(s, "}}")?;
    Ok(s)
}

/// rot.json: explicit choices in the shape `rot set` edits; everything else follows the catalog.
fn rot_json(i: &HostInputs<'_>) -> Result<String> {
    let c = i.choices;
    let catalog = i.catalog;
    let system = i.probe.nix_system.unwrap_or("x86_64-linux");
    let detected = i.probe.hardware_keys();
    let desktop = c.selection.desktop(catalog);
    let hw = c.effective_hardware(i.rec, catalog, i.probe);

    let mut root = Map::new();
    root.insert(
        "$schema".to_string(),
        json!("file:///etc/rot/rot.schema.json"),
    );
    root.insert("desktop".to_string(), json!(desktop.id));

    let mut groups = Map::new();
    for v in c.selection.view(catalog, system, &detected) {
        if let Some(on) = v.written() {
            groups.insert(v.group.id.clone(), json!({ "enable": on }));
        }
    }
    if !groups.is_empty() {
        root.insert("groups".to_string(), Value::Object(groups));
    }

    let mut appearance = Map::new();
    let theme = c.selection.effective_theme(catalog);
    if c.selection.theme.is_some() || theme != desktop.default_theme {
        appearance.insert("theme".to_string(), json!(theme));
    }
    let mode = c.selection.effective_mode();
    if c.selection.mode.is_some() || mode != Mode::Dark {
        appearance.insert("mode".to_string(), json!(mode.id()));
    }
    if let Some(p) = &c.selection.palette {
        appearance.insert("palette".to_string(), json!(p));
    }
    if let Some(a) = &c.selection.accent {
        appearance.insert("accent".to_string(), json!(a));
    }
    if !appearance.is_empty() {
        root.insert("appearance".to_string(), Value::Object(appearance));
    }
    if let Some(splash) = c.boot.splash {
        root.insert("boot".to_string(), json!({ "splash": splash }));
    }

    let mut hardware = Map::new();
    if let Some(m) = &hw.machine {
        hardware.insert("machine".to_string(), json!(m));
    }
    if hw.laptop || c.hardware.laptop.is_some() {
        hardware.insert("laptop".to_string(), json!(hw.laptop));
    }
    if hw.nvidia != Nvidia::None {
        hardware.insert("nvidia".to_string(), json!(hw.nvidia.id()));
    }
    if !hardware.is_empty() {
        root.insert("hardware".to_string(), Value::Object(hardware));
    }

    let mut s = serde_json::to_string_pretty(&root).context("rendering rot.json")?;
    s.push('\n');
    Ok(s)
}

/// rot.nix: Rot options that rot.json does not hold.
fn rot_nix(i: &HostInputs<'_>) -> String {
    let c = i.choices;
    let hw = c.effective_hardware(i.rec, i.catalog, i.probe);

    let mut lines: Vec<String> = Vec::new();
    if hw.display != hardware::profile_display(i.catalog, hw.machine.as_deref()) {
        lines.push(match &hw.display {
            Some((name, scale)) => format!(
                "  rot.hardware.internalDisplay = {{ name = {}; scale = {}; }};",
                nix_str(name),
                nix_float(*scale)
            ),
            None => "  rot.hardware.internalDisplay = null;".to_string(),
        });
    }
    if hw.bluetooth {
        lines.push("  hardware.bluetooth.enable = true;".to_string());
    } else if c.hardware.bluetooth == Some(false) && i.rec.bluetooth.value {
        lines.push("  hardware.bluetooth.enable = false;".to_string());
    }

    let mut s = String::new();
    s.push_str(ROT_NIX_HEADER);
    s.push_str("{ ... }:\n\n{\n");
    for l in lines {
        s.push_str(&l);
        s.push('\n');
    }
    s.push_str("}\n");
    s
}

const ROT_NIX_HEADER: &str = "\
# Rot options written in Nix.
#
# The everyday choices (desktop, theme, mode, splash, machine profile,
# NVIDIA driver, laptop power management, application groups and packages
# from other distributions) live in rot.json: change them with `rot set`,
# `rot group` and `rot pkg`, or edit it with `rot edit rot`. A value set
# here as well conflicts with rot.json, so keep each setting in one place.
#
# Use this file for what rot.json does not hold, for example:
#   rot.hardware.internalDisplay = { name = \"eDP-1\"; scale = 1.5; };
#   rot.foreign.users = [ \"alice\" ];
# `rot option rot.<name>` describes any Rot option; other software belongs
# in configuration.nix.
";

pub fn hardware_nix(scan: &str, plan: &Plan) -> Result<String> {
    let scan = scan.trim_end();
    let Some(close) = scan.rfind('}') else {
        bail!("the hardware scan output is not a Nix module");
    };
    if !scan.contains('{') || !scan[close + 1..].trim().is_empty() {
        bail!("the hardware scan output does not end with the module's closing brace");
    }
    let mut block = String::new();
    block.push_str("\n  # File systems written by rot-install. Their identifiers were chosen\n");
    block.push_str("  # before formatting so the configuration was checked before any write.\n");
    writeln!(block, "  fileSystems.\"/\" = {{")?;
    writeln!(
        block,
        "    device = {};",
        nix_str(&plan.root_config_device())
    )?;
    writeln!(block, "    fsType = \"ext4\";")?;
    writeln!(block, "  }};")?;
    writeln!(block)?;
    let vfat = |block: &mut String, at: &str, device: &str| -> std::fmt::Result {
        writeln!(block, "  fileSystems.{} = {{", nix_str(at))?;
        writeln!(block, "    device = {};", nix_str(device))?;
        writeln!(block, "    fsType = \"vfat\";")?;
        writeln!(block, "    options = [ \"umask=0077\" ];")?;
        writeln!(block, "  }};")
    };
    match plan.xboot_config_device() {
        Some(xboot) => {
            vfat(&mut block, "/boot", &xboot)?;
            writeln!(block)?;
            writeln!(
                block,
                "  # The EFI system partition is shared with the other systems on this disk;"
            )?;
            writeln!(
                block,
                "  # Rot's kernels live on its own extended boot partition, mounted at /boot."
            )?;
            vfat(&mut block, "/efi", &plan.esp_config_device())?;
            writeln!(block, "  boot.loader.efi.efiSysMountPoint = \"/efi\";")?;
            writeln!(
                block,
                "  boot.loader.systemd-boot.xbootldrMountPoint = \"/boot\";"
            )?;
        }
        None => vfat(&mut block, "/boot", &plan.esp_config_device())?,
    }
    if let Some(luks) = plan.luks_config_device() {
        writeln!(block)?;
        writeln!(
            block,
            "  boot.initrd.luks.devices.{}.device = {};",
            nix_attr(MAPPER),
            nix_str(&luks)
        )?;
    }
    let mut out = String::new();
    out.push_str(&scan[..close]);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&block);
    out.push_str(&scan[close..]);
    out.push('\n');
    Ok(out)
}

/// `github:owner/repo[/ref-or-rev]` -> (owner, repo, ref, rev).
fn parse_github(url: &str) -> Option<(String, String, Option<String>, Option<String>)> {
    let rest = url.strip_prefix("github:")?;
    if rest.contains('?') || rest.contains('#') {
        return None;
    }
    let mut parts = rest.splitn(3, '/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let r = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    let is_rev = |s: &str| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit());
    match r {
        Some(r) if is_rev(&r) => Some((owner, repo, None, Some(r))),
        Some(r) => Some((owner, repo, Some(r), None)),
        None => Some((owner, repo, None, None)),
    }
}

fn github_locked(owner: &str, repo: &str, rev: &str, nar_hash: &str, last_modified: i64) -> Value {
    json!({
        "lastModified": last_modified,
        "narHash": nar_hash,
        "owner": owner,
        "repo": repo,
        "rev": rev,
        "type": "github",
    })
}

fn github_original(owner: &str, repo: &str, r#ref: Option<&str>, rev: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("owner".into(), json!(owner));
    if let Some(r) = r#ref {
        m.insert("ref".into(), json!(r));
    }
    m.insert("repo".into(), json!(repo));
    if let Some(r) = rev {
        m.insert("rev".into(), json!(r));
    }
    m.insert("type".into(), json!("github"));
    Value::Object(m)
}

/// `None` when the seed is incomplete or the flake URL is not plain GitHub; Nix then locks online.
pub fn flake_lock(release: &Release) -> Result<Option<String>> {
    if !release.lock_seed_complete() {
        return Ok(None);
    }
    let Some(url) = release.flake_url.as_deref() else {
        return Ok(None);
    };
    let Some((owner, repo, r#ref, rev_in_url)) = parse_github(url) else {
        return Ok(None);
    };
    let (Some(rev), Some(nar), Some(lm)) = (&release.rev, &release.nar_hash, release.last_modified)
    else {
        return Ok(None);
    };
    if let Some(r) = &rev_in_url
        && !r.eq_ignore_ascii_case(rev)
    {
        bail!("release.flakeUrl pins revision {r} but the release revision is {rev}");
    }
    let np = &release.nixpkgs;
    let asi = &release.apple_silicon;
    let (Some(np_rev), Some(np_hash), Some(np_lm)) = (&np.rev, &np.nar_hash, np.last_modified)
    else {
        return Ok(None);
    };
    let (Some(as_rev), Some(as_hash), Some(as_lm)) = (&asi.rev, &asi.nar_hash, asi.last_modified)
    else {
        return Ok(None);
    };

    let lock = json!({
        "nodes": {
            "apple-silicon": {
                "inputs": { "nixpkgs": ["rot", "nixpkgs"] },
                "locked": github_locked(APPLE_OWNER, APPLE_REPO, as_rev, as_hash, as_lm),
                "original": github_original(APPLE_OWNER, APPLE_REPO, None, Some(as_rev)),
            },
            "nixpkgs": {
                "locked": github_locked(NIXPKGS_OWNER, NIXPKGS_REPO, np_rev, np_hash, np_lm),
                "original": github_original(NIXPKGS_OWNER, NIXPKGS_REPO, None, Some(np_rev)),
            },
            "rot": {
                "inputs": {
                    "apple-silicon": "apple-silicon",
                    "nixpkgs": "nixpkgs",
                },
                "locked": github_locked(&owner, &repo, rev, nar, lm),
                "original": github_original(&owner, &repo, r#ref.as_deref(), rev_in_url.as_deref()),
            },
            "root": {
                "inputs": {
                    "nixpkgs": ["rot", "nixpkgs"],
                    "rot": "rot",
                },
            },
        },
        "root": "root",
        "version": 7,
    });
    let mut s = serde_json::to_string_pretty(&lock).context("serializing flake.lock")?;
    s.push('\n');
    Ok(Some(s))
}

pub fn enabled_group_names(catalog: &Catalog, enabled: &BTreeSet<String>) -> Vec<String> {
    catalog
        .groups
        .iter()
        .filter(|g| enabled.contains(&g.id))
        .map(|g| g.name.clone())
        .collect()
}
