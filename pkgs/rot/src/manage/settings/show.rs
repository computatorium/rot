//! `rot get`, `rot group list` and `rot list`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::Map;

use crate::common::release::ReleaseInfo;
use crate::common::text::{pad, width};

use super::super::Ctx;
use super::super::packages;

use super::target::{GroupStatus, Origin};
use super::{Baseline, Document, EDIT_HINT, Key, ListWhat, SETTINGS_FILE, Target, show};

/// `rot get [key]`.
pub fn get(ctx: &Ctx, key: Option<Key>) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let doc = Document::load(dir)?;
    let baseline = Baseline::read(ctx);
    let keys: Vec<Key> = key.map_or_else(|| Key::ALL.to_vec(), |k| vec![k]);
    let next_boot = (!baseline.active)
        .then_some(baseline.release.as_ref())
        .flatten();

    let mut rows = vec![[
        "SETTING".to_string(),
        "ROT.JSON".to_string(),
        "ACTIVE".to_string(),
        if next_boot.is_some() {
            "NEXT BOOT".to_string()
        } else {
            String::new()
        },
    ]];
    for k in &keys {
        let explicit = doc.get(k.path()).map_or_else(|| "-".to_string(), show);
        let effective = |r: Option<&ReleaseInfo>, root: Option<&Path>| {
            r.and_then(|r| k.effective(r, root))
                .map_or_else(|| "?".to_string(), |v| show(&v))
        };
        rows.push([
            k.name().to_string(),
            explicit,
            effective(ctx.release.as_ref(), Some(Path::new("/run/current-system"))),
            next_boot.map_or_else(String::new, |r| {
                effective(Some(r), baseline.root.as_deref())
            }),
        ]);
    }
    let widths: Vec<usize> = (0..4)
        .map(|i| rows.iter().map(|r| width(&r[i])).max().unwrap_or(0))
        .collect();
    let mut out = vec![format!(
        "Settings in {}{}",
        doc.path.display(),
        if doc.exists() {
            ""
        } else {
            " (the file does not exist yet)"
        }
    )];
    for r in &rows {
        let line = format!(
            "  {}  {}  {}  {}",
            pad(&r[0], widths[0]),
            pad(&r[1], widths[1]),
            pad(&r[2], widths[2]),
            r[3]
        );
        out.push(line.trim_end().to_string());
    }
    out.push(
        "  `-`: not in rot.json; the default applies, or a value set in your .nix files"
            .to_string(),
    );

    let id = baseline
        .generation
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    out.push(String::new());
    match baseline.built_from(&doc) {
        Some(true) => out.push(format!(
            "Generation {id}, the next-boot default, was built from this rot.json."
        )),
        Some(false) => out.push(format!(
            "rot.json has changes that are not built yet; `rot apply` builds them \
             (generation {id} is the next-boot default)."
        )),
        None => out.push(format!(
            "Generation {id} does not record its source, so pending changes cannot be shown."
        )),
    }
    if !baseline.active {
        out.push(format!(
            "Generation {id} is not active yet: reboot, or `rot apply --now`."
        ));
    }
    match Target::load(ctx) {
        Ok(t) => {
            let problems = t.problems(&doc);
            if !problems.is_empty() {
                out.push(String::new());
                out.push("Problems:".to_string());
                out.extend(problems.iter().map(|p| format!("  {p}")));
                out.push(format!("  hint: {EDIT_HINT}"));
            }
        }
        Err(e) => out.push(format!("Not validated: {e:#}")),
    }
    if key.is_none() {
        out.push(String::new());
        out.push(
            "Change with `rot set <setting> <value>`, return to the default with `rot unset \
             <setting>`. Groups: `rot group list`; programs: `rot list packages`; other \
             distributions' packages: `rot pkg list`."
                .to_string(),
        );
    }
    println!("{}", out.join("\n"));
    Ok(())
}

pub(super) fn group_list(ctx: &Ctx) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let doc = Document::load(dir)?;
    let t = Target::load(ctx)?;
    let desktop = t.configured_desktop(&doc);
    let built = t.baseline.built_document();
    let statuses: Vec<GroupStatus<'_>> = t
        .catalog
        .groups
        .iter()
        .map(|g| t.group_status(&doc, built.as_ref(), g))
        .collect();
    let id_width = statuses
        .iter()
        .map(|s| width(&s.group.id))
        .max()
        .unwrap_or(0);

    let mut out = vec![format!(
        "Application groups for {} ({} preset) on {}",
        desktop.name,
        desktop.preset.as_str(),
        t.system
    )];
    let mut any_pending = false;
    for c in &t.catalog.categories {
        let members: Vec<&GroupStatus<'_>> = statuses
            .iter()
            .filter(|s| s.group.category == c.id)
            .collect();
        if members.is_empty() {
            continue;
        }
        out.push(String::new());
        out.push(c.name.clone());
        for s in members {
            any_pending |= s.pending;
            let state = format!(
                "{}{}",
                if s.on { "on" } else { "off" },
                if s.pending { "*" } else { "" }
            );
            let origin = match &s.origin {
                Origin::Explicit => "explicit".to_string(),
                Origin::Default => "default".to_string(),
                Origin::Nix => "set in Nix".to_string(),
                Origin::NotApplicable(reason) => format!("not applicable: {reason}"),
            };
            let line = match s.origin {
                Origin::NotApplicable(_) => {
                    format!(
                        "  {}  {}  {} ({origin})",
                        pad(&s.group.id, id_width),
                        pad(&state, 4),
                        s.group.name
                    )
                }
                _ => format!(
                    "  {}  {}  {}  {}",
                    pad(&s.group.id, id_width),
                    pad(&state, 4),
                    pad(&origin, 10),
                    s.group.name
                ),
            };
            out.push(line);
        }
    }
    out.push(String::new());
    if any_pending {
        out.push("* changes with the next `rot apply`".to_string());
    }
    out.push(
        "Change with `rot group enable|disable <group>…`; `rot group reset <group>…` returns to \
         the default. Explicit choices stay when the desktop changes."
            .to_string(),
    );
    println!("{}", out.join("\n"));
    Ok(())
}

/// `rot list desktops|themes|machines`.
pub fn list(ctx: &Ctx, what: ListWhat) -> Result<()> {
    let t = Target::load(ctx)?;
    if what == ListWhat::Packages {
        return packages::list(ctx);
    }
    let doc = match ctx.flake_dir() {
        Ok(dir) => Document::load(dir)?,
        Err(_) => Document {
            path: PathBuf::from(SETTINGS_FILE),
            original: None,
            root: Map::new(),
        },
    };
    let desktop = t.configured_desktop(&doc);
    let current = |key: Key| -> Option<String> {
        doc.get(key.path()).map(show).or_else(|| {
            t.baseline
                .release
                .as_ref()
                .and_then(|r| key.effective(r, t.baseline.root.as_deref()))
                .map(|v| show(&v))
        })
    };
    let mark = |yes: bool| if yes { "*" } else { " " };
    let mut out = Vec::new();
    match what {
        ListWhat::Desktops => {
            let w = t
                .catalog
                .desktops
                .iter()
                .map(|d| width(&d.id))
                .max()
                .unwrap_or(0);
            let nw = t
                .catalog
                .desktops
                .iter()
                .map(|d| width(&d.name))
                .max()
                .unwrap_or(0);
            out.push(format!("Desktop profiles on {} (* = configured)", t.system));
            for d in &t.catalog.desktops {
                let mut line = format!(
                    "  {} {}  {}  {}, {} preset, {} login",
                    mark(d.id == desktop.id),
                    pad(&d.id, w),
                    pad(&d.name, nw),
                    d.display_name(),
                    d.preset.as_str(),
                    d.login
                );
                if !d.supports(&t.system) {
                    line.push_str(&format!(" (not available on {})", t.system));
                }
                out.push(line);
            }
            out.push(String::new());
            out.push(
                "Change with `rot set desktop <id>`; one desktop is installed at a time."
                    .to_string(),
            );
        }
        ListWhat::Themes => {
            let theme = current(Key::Theme).unwrap_or_else(|| desktop.default_theme.clone());
            let mode = current(Key::Mode).unwrap_or_else(|| "dark".to_string());
            let w = t
                .catalog
                .themes
                .iter()
                .map(|x| width(&x.id))
                .max()
                .unwrap_or(0);
            out.push(format!(
                "Themes for {} (* = configured; default mode: {mode})",
                desktop.name
            ));
            for x in &t.catalog.themes {
                let mut line = format!(
                    "  {} {}  {}: {}",
                    mark(x.id == theme),
                    pad(&x.id, w),
                    x.name,
                    x.description
                );
                if !t.catalog.theme_applicable(desktop, &x.id) {
                    line.push_str(&format!(" (not offered for {})", desktop.name));
                } else if x.id == desktop.default_theme {
                    line.push_str(" (the desktop's default)");
                }
                out.push(line);
            }
            out.push(String::new());
            out.push(
                "Change with `rot set theme <id>`. The rot theme's colours come from a palette \
                 and an accent: `rot theme list`, `rot theme set <palette> [--accent <accent>]`. \
                 `rot set mode dark|light` changes the system default (new sessions, login \
                 screen, boot splash); `rot theme dark|light` switches only your own session, \
                 at once and without a rebuild."
                    .to_string(),
            );
        }
        ListWhat::Packages => {}
        ListWhat::Machines => {
            let machine = current(Key::Machine);
            let w = t
                .catalog
                .machines
                .iter()
                .map(|m| width(&m.id))
                .max()
                .unwrap_or(0);
            out.push(format!(
                "Machine profiles for {} (* = configured)",
                t.platform
            ));
            for m in t
                .catalog
                .machines
                .iter()
                .filter(|m| m.platform == t.platform)
            {
                out.push(format!(
                    "  {} {}  {}{}",
                    mark(machine.as_deref() == Some(m.id.as_str())),
                    pad(&m.id, w),
                    m.name,
                    if m.laptop { " (laptop)" } else { "" }
                ));
            }
            let others: Vec<String> = t
                .catalog
                .machines
                .iter()
                .filter(|m| m.platform != t.platform)
                .map(|m| format!("{} ({})", m.id, m.platform))
                .collect();
            if !others.is_empty() {
                out.push(format!("  Other platforms: {}", others.join(", ")));
            }
            out.push(String::new());
            out.push(
                "Change with `rot set machine <id>`; `rot unset machine` uses no profile. \
                 Detection alone is not proof of support: see /run/current-system/sw/share/doc/rot/hardware.md."
                    .to_string(),
            );
        }
    }
    println!("{}", out.join("\n"));
    Ok(())
}
