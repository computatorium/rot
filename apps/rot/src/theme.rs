//! `rot theme`: palettes and generated application themes.
//!
//! Generated files go to `~/.local/state/rot/theme/<app>/` (per user) or
//! `/etc/rot/theme/<mode>/<app>/` (`--system`, for login and new users).
//! Application configs include these files; Rot never overwrites a user's
//! own configuration.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use rot_theme::{Extra, Mode, Overrides, Palette, Schemes, Tokens, render};
use serde::Serialize;

use crate::data_dir;
use rot_core::cli::emit;
use rot_core::fmt;

#[derive(Subcommand)]
pub enum ThemeCmd {
    /// List Rot palettes and imported Base16/Base24 schemes.
    List {
        /// Include the imported schemes.
        #[arg(long)]
        all: bool,
    },
    /// Show the resolved design tokens for the current settings.
    Show,
    /// Choose a palette (a Rot palette or a scheme id) and apply it.
    Set { palette: String },
    /// Regenerate application themes from the current settings.
    Apply {
        /// Render both modes into /etc/rot/theme (needs root).
        #[arg(long)]
        system: bool,
    },
}

fn themes_dir() -> PathBuf {
    data_dir().join("themes")
}

/// Find a palette by id: Rot's own first, then the scheme collection.
pub fn find_palette(id: &str) -> Result<Palette> {
    let own = Palette::load_dir(&themes_dir().join("palettes"))?;
    if let Some(p) = own.into_iter().find(|p| p.id == id) {
        return Ok(p);
    }
    let schemes = Schemes::load(&themes_dir().join("schemes.json"))?;
    let s = schemes.get(id).with_context(|| {
        format!("no palette or scheme named {id:?} (see `rot theme list --all`)")
    })?;
    Ok(Palette::from_base16(s)?)
}

fn overrides() -> Result<Overrides> {
    let cfg = crate::sys::load_config()?;
    use serde::Deserialize;
    Ok(Overrides::deserialize(toml::Value::Table(cfg.appearance))?)
}

fn prefers_dark() -> bool {
    // Rot defaults to dark; `auto` follows the desktop's current preference
    // once the session publishes it. Until then auto means dark.
    true
}

pub fn current_tokens() -> Result<Tokens> {
    let o = overrides()?;
    let p = find_palette(o.palette.as_deref().unwrap_or("rot"))?;
    Ok(Tokens::resolve_auto(&p, prefers_dark(), &o)?)
}

// ROT-GAP(alt-desktop-themes): templates render correct theme files for
// sway, i3, niri, hyprland, awesome, bspwm/polybar, dunst, rofi, tint2 and
// X11, but nothing installs them into those desktops yet (users add the
// include line from each template's header). Needed: optional
// rot-theme-<desktop> integration packages, a GTK 3/4 + Qt theme (libadwaita
// colour overrides, Kvantum/qt6ct palette) and an Openbox `themerc`.
/// Render every `*.in` template under `templates` into `out/<app>/<name>`.
pub fn render_all(
    templates: &Path,
    out: &Path,
    tokens: &Tokens,
    extra: &Extra,
) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    let mut apps: Vec<_> = std::fs::read_dir(templates)
        .with_context(|| format!("reading {}", templates.display()))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .collect();
    apps.sort_by_key(|e| e.file_name());
    for app in apps {
        for f in std::fs::read_dir(app.path())?.flatten() {
            let p = f.path();
            let Some(name) = p
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".in"))
            else {
                continue;
            };
            let text = std::fs::read_to_string(&p)?;
            let rendered = render(&text, tokens, extra)
                .with_context(|| format!("rendering {}", p.display()))?;
            let dst = out.join(app.file_name()).join(name);
            // atomic_write creates the parent directories.
            rot_sys::fsutil::atomic_write(&dst, rendered.as_bytes(), 0o644)?;
            written.push(dst);
        }
    }
    Ok(written)
}

#[derive(Serialize)]
struct Row {
    id: String,
    name: String,
    kind: &'static str,
}

pub fn run(json: bool, cmd: ThemeCmd) -> Result<()> {
    match cmd {
        ThemeCmd::List { all } => {
            let mut rows: Vec<Row> = Palette::load_dir(&themes_dir().join("palettes"))?
                .into_iter()
                .map(|p| Row {
                    id: p.id,
                    name: p.name,
                    kind: "rot",
                })
                .collect();
            if all {
                let s = Schemes::load(&themes_dir().join("schemes.json"))?;
                let mut seen = std::collections::BTreeSet::new();
                for sc in s.list() {
                    if seen.insert(sc.id.clone()) {
                        rows.push(Row {
                            id: sc.id.clone(),
                            name: sc.name.clone(),
                            kind: sc.kind.as_str(),
                        });
                    }
                }
            }
            emit(json, &rows, |rows| {
                let mut t = fmt::Table::new(&["Id", "Kind", "Name"]);
                for r in rows {
                    t.row([r.id.as_str(), r.kind, r.name.as_str()]);
                }
                crate::ui::print_table(&t);
            })
        }
        ThemeCmd::Show => {
            let t = current_tokens()?;
            let vars = t.variables(&Extra::default());
            emit(json, &vars, |v| {
                println!(
                    "{} ({}), {} mode\n",
                    t.palette_name,
                    t.palette_id,
                    t.mode.as_str()
                );
                let facts: Vec<_> = v.iter().filter(|(k, _)| !k.starts_with("hex")).collect();
                print!("{}", fmt::kv(&facts));
            })
        }
        ThemeCmd::Set { palette } => {
            find_palette(&palette)?;
            let f = rot_core::config::user_path()?;
            rot_core::config::set_key(
                &f,
                "appearance.palette",
                &format!("{palette:?}"),
                &rot_core::config::rot_toml_validator(Some(&crate::sys::appearance_check)),
            )?;
            run(json, ThemeCmd::Apply { system: false })
        }
        ThemeCmd::Apply { system } => {
            let templates = themes_dir().join("templates");
            let written = if system {
                if !rot_sys::tools::is_root() {
                    bail!("--system writes /etc/rot/theme and must run as root");
                }
                let o = overrides()?;
                let p = find_palette(o.palette.as_deref().unwrap_or("rot"))?;
                let mut all = Vec::new();
                let extra = Extra::default().with_both_modes(&p, &o)?;
                for mode in [Mode::Dark, Mode::Light] {
                    if p.variant(mode).is_some() {
                        let t = Tokens::resolve(&p, mode, &o)?;
                        all.extend(render_all(
                            &templates,
                            &Path::new("/etc/rot/theme").join(mode.as_str()),
                            &t,
                            &extra,
                        )?);
                    }
                }
                all
            } else {
                let out = rot_sys::fsutil::xdg_state_home()?.join("rot/theme");
                let o = overrides()?;
                let p = find_palette(o.palette.as_deref().unwrap_or("rot"))?;
                render_all(
                    &templates,
                    &out,
                    &Tokens::resolve_auto(&p, prefers_dark(), &o)?,
                    &Extra::default().with_both_modes(&p, &o)?,
                )?
            };
            emit(json, &written, |w| {
                eprintln!("Wrote {} theme files.", w.len())
            })
        }
    }
}
