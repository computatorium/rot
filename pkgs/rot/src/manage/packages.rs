//! `rot install`, `rot remove`, `rot search` and `rot list packages`:
//! programs from this system's Nixpkgs, kept in rot.json as `packages`.

use std::collections::BTreeMap;
use std::io::IsTerminal;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::install::config::nix_str;

use super::Ctx;
use super::build;
use super::nix;
use super::settings::{ApplyArgs, Baseline, Document, edit_settings};
use super::util::{note, pad, usage};

/// The rot.json key (a list of Nixpkgs attribute names).
pub const SETTINGS_KEY: &str = "packages";

/// The same rule as modules/base/settings.nix: dot-separated components of
/// letters, digits and `_ ' + -`, not starting with `'`, `+` or `-`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|c| {
            c.chars()
                .next()
                .is_some_and(|f| f.is_ascii_alphanumeric() || f == '_')
                && c.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "_'+-".contains(ch))
        })
}

/// The `packages` list of rot.json, validated.
pub fn listed(doc: &Document) -> Result<Vec<String>> {
    let Some(v) = doc.get(&[SETTINGS_KEY]) else {
        return Ok(Vec::new());
    };
    let shape = || anyhow!("must be a list of Nixpkgs attribute names, e.g. [\"ripgrep\"]");
    let Value::Array(items) = v else {
        return Err(shape());
    };
    items
        .iter()
        .map(|item| {
            let name = item.as_str().ok_or_else(shape)?;
            if !valid_name(name) {
                bail!("{name:?} is not a Nixpkgs attribute name");
            }
            Ok(name.to_string())
        })
        .collect()
}

fn set_listed(doc: &mut Document, mut names: Vec<String>) {
    names.sort();
    names.dedup();
    if names.is_empty() {
        doc.remove(&[SETTINGS_KEY]);
    } else {
        doc.set(
            &[SETTINGS_KEY],
            names.into_iter().map(Value::String).collect(),
        );
    }
}

fn parse_names(args: &[String]) -> Result<Vec<String>> {
    for name in args {
        if !valid_name(name) {
            let hint = if name.contains(':') {
                "; packages from other distributions go through `rot pkg add`"
            } else {
                ""
            };
            return Err(usage(format!(
                "`{name}` is not a Nixpkgs attribute name such as ripgrep or \
                 kdePackages.kate{hint}"
            )));
        }
    }
    Ok(args.to_vec())
}

/// What the host's own package set says about one name.
#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
enum Found {
    Ok {
        name: String,
    },
    Missing,
    NotAPackage,
    Unavailable {
        pname: String,
        unfree: bool,
        broken: bool,
        insecure: bool,
        unsupported: bool,
    },
}

/// Look the names up in `nixosConfigurations.<host>.pkgs`, the exact
/// package set the system is built with (its Nixpkgs revision, overlays and
/// `nixpkgs.config`), in one evaluation.
fn lookup(ctx: &Ctx, names: &[String]) -> Result<Vec<Found>> {
    let dir = ctx.flake_dir()?;
    let host = ctx.host()?;
    let installable = format!(
        "{}#nixosConfigurations.\"{host}\".pkgs",
        build::flake_ref(dir)?
    );
    let list = names
        .iter()
        .map(|n| nix_str(n))
        .collect::<Vec<_>>()
        .join(" ");
    let apply = format!(
        r#"p:
let
  lib = p.lib;
  check = n:
    let
      got = builtins.tryEval (lib.attrByPath (lib.splitString "." n) null p);
      v = got.value;
      isPkg = builtins.tryEval (lib.isDerivation v);
      meta = v.meta or {{ }};
      usable = builtins.tryEval v.drvPath;
    in
    if !got.success || v == null then {{ status = "missing"; }}
    else if !(isPkg.success && isPkg.value) then {{ status = "not-a-package"; }}
    else if !usable.success then {{
      status = "unavailable";
      pname = lib.getName v;
      unfree = meta.unfree or false;
      broken = meta.broken or false;
      insecure = (meta.knownVulnerabilities or [ ]) != [ ];
      unsupported = !(lib.meta.availableOn p.stdenv.hostPlatform v);
    }}
    else {{ status = "ok"; name = v.name or n; }};
in
map check [ {list} ]
"#
    );
    note("looking the names up in this system's Nixpkgs");
    nix::eval_json(ctx, &installable, &apply, &[], "looking up packages")
}

fn problem(name: &str, found: &Found) -> Option<String> {
    let text = match found {
        Found::Ok { .. } => return None,
        Found::Missing => format!(
            "{name}: not in this system's Nixpkgs; `rot search {name}` finds the right name"
        ),
        Found::NotAPackage => {
            format!(
                "{name}: a set of attributes, not a package; `rot search {name}` lists the packages under it"
            )
        }
        Found::Unavailable {
            pname,
            unfree,
            broken,
            insecure,
            unsupported,
        } => {
            if *unsupported {
                format!("{name}: not available for this platform")
            } else if *broken {
                format!("{name}: marked as broken in this Nixpkgs release")
            } else if *insecure {
                format!(
                    "{name}: has known vulnerabilities; to accept them, add its name to \
                     nixpkgs.config.permittedInsecurePackages in configuration.nix (`rot edit`)"
                )
            } else if *unfree {
                format!(
                    "{name}: has a license that is not free; to allow it, add \
                     `nixpkgs.config.allowUnfreePackages = [ \"{pname}\" ];` to \
                     configuration.nix (`rot edit`), then run this again"
                )
            } else {
                format!("{name}: cannot be built with this configuration")
            }
        }
    };
    Some(text)
}

/// `rot install <package>…`.
pub fn install(ctx: &Ctx, args: &[String], apply: ApplyArgs) -> Result<()> {
    let names = parse_names(args)?;
    edit_settings(ctx, apply, |_, doc| {
        let mut current = listed(doc)?;
        let new: Vec<String> = names
            .iter()
            .filter(|n| {
                let present = current.contains(n);
                if present {
                    note(format_args!("{n} is already installed with `rot install`"));
                }
                !present
            })
            .cloned()
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let found = lookup(ctx, &new)?;
        let problems: Vec<String> = new
            .iter()
            .zip(&found)
            .filter_map(|(n, f)| problem(n, f))
            .collect();
        if !problems.is_empty() {
            return Err(usage(format!(
                "nothing was changed:\n  {}",
                problems.join("\n  ")
            )));
        }
        for (n, f) in new.iter().zip(&found) {
            if let Found::Ok { name } = f {
                note(format_args!("adding {n} ({name})"));
            }
        }
        current.extend(new);
        set_listed(doc, current);
        Ok(())
    })
}

/// `rot remove <package>…`.
pub fn remove(ctx: &Ctx, args: &[String], apply: ApplyArgs) -> Result<()> {
    let names = parse_names(args)?;
    edit_settings(ctx, apply, |_, doc| {
        let mut current = listed(doc)?;
        for n in &names {
            let Some(i) = current.iter().position(|c| c == n) else {
                return Err(usage(format!(
                    "{n} was not installed with `rot install` (`rot list packages` shows \
                     those); programs from groups are turned off with `rot group disable`, \
                     ones in configuration.nix are removed with `rot edit`"
                )));
            };
            current.remove(i);
            note(format_args!("removing {n}"));
        }
        set_listed(doc, current);
        Ok(())
    })
}

/// `rot list packages`.
pub fn list(ctx: &Ctx) -> Result<()> {
    let doc = Document::load(ctx.flake_dir()?)?;
    let names = listed(&doc).map_err(|e| anyhow!("{}: packages: {e:#}", doc.path.display()))?;
    let built: Option<Vec<String>> = Baseline::read(ctx).built_document().map(|m| {
        m.get(SETTINGS_KEY)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    });
    let mut out = Vec::new();
    if names.is_empty() {
        out.push("No programs are installed with `rot install`.".to_string());
    } else {
        out.push(format!(
            "Installed with `rot install` ({}):",
            doc.path.display()
        ));
        for n in &names {
            let pending = built.as_ref().is_some_and(|b| !b.contains(n));
            out.push(format!("  {n}{}", if pending { " *" } else { "" }));
        }
    }
    if let Some(b) = &built {
        let gone: Vec<&String> = b.iter().filter(|n| !names.contains(n)).collect();
        for n in &gone {
            out.push(format!("  {n} (removed, still in the next-boot system) *"));
        }
        if names.iter().any(|n| !b.contains(n)) || !gone.is_empty() {
            out.push("* changes with the next `rot apply`".to_string());
        }
    }
    out.push(String::new());
    out.push(
        "Find programs with `rot search <term>`, add one with `rot install <name>`. Application \
         groups (`rot group list`) and configuration.nix add others."
            .to_string(),
    );
    println!("{}", out.join("\n"));
    Ok(())
}

#[derive(Deserialize)]
struct Hit {
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
}

/// `rot search <term>…`: the host's locked Nixpkgs, through `nix search`
/// with the host flake's inputs as the registry (and its evaluation cache).
pub fn search(ctx: &Ctx, terms: &[String]) -> Result<()> {
    for t in terms {
        if t.trim().is_empty() || t.starts_with('-') || t.chars().any(char::is_control) {
            return Err(usage(format!(
                "invalid search term {t:?}: give a word, not an option"
            )));
        }
    }
    let dir = ctx.flake_dir()?;
    note("searching this system's Nixpkgs (the first search takes a minute)");
    let cmd = nix::cmd()?
        .args(["search", "--json", "--quiet", "--inputs-from"])
        .arg(dir)
        .arg("nixpkgs")
        .args(terms);
    let out = nix::offline_first(ctx, &cmd)?;
    if !out.success() {
        bail!(
            "{}",
            nix::error_excerpt(&nix::strip_ansi(&out.stderr_str()))
        );
    }
    let hits: BTreeMap<String, Hit> = serde_json::from_slice(&out.stdout)
        .map_err(|e| anyhow!("unexpected output from nix search: {e}"))?;
    if hits.is_empty() {
        bail!(
            "nothing in Nixpkgs matches {}\nhint: `rot pkg search <distro> <term>` searches \
             other distributions",
            terms.join(" ")
        );
    }
    let mut rows: Vec<(String, Hit)> = hits
        .into_iter()
        .map(|(path, hit)| (strip_prefix(&path).to_string(), hit))
        .collect();
    rows.sort_by(|(a, _), (b, _)| {
        let exact = |x: &String| !terms.contains(x);
        exact(a).cmp(&exact(b)).then_with(|| a.cmp(b))
    });
    let name_w = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    let ver_w = rows
        .iter()
        .map(|(_, h)| h.version.chars().count())
        .max()
        .unwrap_or(0);
    let width = std::io::stdout()
        .is_terminal()
        .then(|| ratatui::crossterm::terminal::size().ok())
        .flatten()
        .map(|(w, _)| usize::from(w));
    for (name, hit) in &rows {
        let mut line = format!(
            "{}  {}  {}",
            pad(name, name_w),
            pad(&hit.version, ver_w),
            hit.description
        );
        if let Some(w) = width
            && line.chars().count() > w
        {
            line = line.chars().take(w.saturating_sub(1)).collect::<String>() + "…";
        }
        println!("{}", line.trim_end());
    }
    note(format_args!(
        "{} found; install with `rot install <name>`, try one first with `nix shell \
         nixpkgs#<name>`; other distributions: `rot pkg search <distro> <term>`",
        if rows.len() == 1 {
            "1 package".to_string()
        } else {
            format!("{} packages", rows.len())
        }
    ));
    Ok(())
}

/// `legacyPackages.x86_64-linux.kdePackages.kate` → `kdePackages.kate`.
fn strip_prefix(path: &str) -> &str {
    path.strip_prefix("legacyPackages.")
        .and_then(|rest| rest.split_once('.'))
        .map_or(path, |(_, attr)| attr)
}
