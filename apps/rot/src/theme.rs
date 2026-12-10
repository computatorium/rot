use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use rot_theme::{Extra, Mode, Overrides, Palette, Schemes, Tokens, render};
use serde::Serialize;

use rot_core::appearance::{self, themes_dir};
use rot_core::cli::emit;
use rot_core::fmt;

#[derive(Subcommand)]
pub enum ThemeCmd {
    List {
        #[arg(long)]
        all: bool,
    },

    Show,

    Set {
        palette: String,
    },

    Apply {
        #[arg(long)]
        system: bool,
    },

    Render {
        source: PathBuf,

        #[arg(long)]
        out: PathBuf,

        #[arg(long, default_value = "rot")]
        palette: String,

        #[arg(long)]
        light: bool,
    },
}

fn selected() -> Result<(Overrides, Palette)> {
    let o = appearance::overrides(&appearance::load_config()?)?;
    let p = appearance::find_palette(o.palette.as_deref().unwrap_or("rot"))?;
    Ok((o, p))
}

pub fn render_dir(dir: &Path, out: &Path, tokens: &Tokens, extra: &Extra) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for f in std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
    {
        let p = f.path();
        let Some(name) = p
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".in"))
        else {
            continue;
        };
        let text = rot_sys::fsutil::read_capped(&p, 1 << 20)?;
        let rendered =
            render(&text, tokens, extra).with_context(|| format!("rendering {}", p.display()))?;
        let dst = out.join(name);

        rot_sys::fsutil::atomic_write(&dst, rendered.as_bytes(), 0o644)?;
        written.push(dst);
    }
    Ok(written)
}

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
        written.extend(render_dir(
            &app.path(),
            &out.join(app.file_name()),
            tokens,
            extra,
        )?);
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
            let t = appearance::load_tokens()?;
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
            appearance::find_palette(&palette)?;
            let f = rot_core::config::user_path()?;
            rot_core::config::set_key(
                &f,
                "appearance.palette",
                toml::Value::String(palette.clone()),
                rot_core::config::SCHEMA,
                &rot_core::config::rot_toml_validator(Some(&appearance::appearance_check)),
            )?;
            run(json, ThemeCmd::Apply { system: false })
        }
        ThemeCmd::Render {
            source,
            out,
            palette,
            light,
        } => {
            let p = appearance::find_palette(&palette)?;
            let mode = if light { Mode::Light } else { Mode::Dark };
            let tokens = Tokens::resolve(&p, mode, &Overrides::default())?;
            let written = render_dir(&source, &out, &tokens, &Extra::default())?;
            emit(json, &written, |w| {
                eprintln!("Wrote {} files to {}.", w.len(), out.display())
            })
        }
        ThemeCmd::Apply { system } => {
            let templates = themes_dir().join("templates");
            let written = if system {
                if !rot_sys::tools::is_root() {
                    bail!("--system writes /etc/rot/theme and must run as root");
                }
                let (o, p) = selected()?;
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
                let (o, p) = selected()?;
                let tokens = appearance::resolve(&p, &o)?;
                let extra = Extra::default().with_both_modes(&p, &o)?;
                let written = render_all(&templates, &out, &tokens, &extra)?;
                if let Err(e) = rot_desktop::appearance::apply(&tokens, &extra) {
                    eprintln!("rot: gsettings appearance not applied: {e:#}");
                }
                written
            };
            emit(json, &written, |w| {
                eprintln!("Wrote {} theme files.", w.len())
            })
        }
    }
}
