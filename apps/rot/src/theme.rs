use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::usage;
use rot_theme::{Extra, Mode, Overrides, Palette, Schemes, Tokens, render};
use serde::Serialize;

use rot_core::appearance::{self, themes_dir};
use rot_core::cli::emit;
use rot_core::fmt;

#[derive(Subcommand)]
pub enum ThemeCmd {
    #[command(
        about = "List palettes",
        long_about = "List the palettes Rot ships. With --all the imported editor and terminal colour schemes are listed too."
    )]
    List {
        #[arg(long, help = "Include imported colour schemes")]
        all: bool,
    },

    #[command(
        about = "Show the colours in use",
        long_about = "Show the palette and mode in use and every colour and size token derived from it."
    )]
    Show,

    #[command(
        about = "Choose the palette",
        long_about = "Choose the palette by id (see `rot theme list`), then apply it to the running desktop.",
        after_help = "Example:
  rot theme set nord"
    )]
    Set {
        #[arg(help = "Palette id")]
        palette: String,
    },

    #[command(
        about = "Regenerate the theme files",
        long_about = "Render the theme templates for the chosen palette. Run this after editing the appearance section by hand. --system writes the machine-wide files for the greeter and needs root."
    )]
    Apply {
        #[arg(
            long,
            help = "Write /etc/rot/theme for every user and the login screen (root)"
        )]
        system: bool,
    },

    #[command(
        about = "Render a directory of theme templates",
        long_about = "Render every NAME.in template in SOURCE with the tokens of a palette and write NAME to the output directory. Used by packaging and by anyone themeing other software."
    )]
    Render {
        #[arg(value_hint = clap::ValueHint::DirPath, help = "Directory holding NAME.in templates")]
        source: PathBuf,

        #[arg(long, value_hint = clap::ValueHint::DirPath, help = "Directory to write the rendered files to")]
        out: PathBuf,

        #[arg(long, default_value = "rot", help = "Palette id")]
        palette: String,

        #[arg(long, help = "Render the light variant instead of the dark one")]
        light: bool,
    },
}

fn selected() -> Result<(Overrides, Palette)> {
    let o = appearance::overrides(&appearance::load_config()?)?;
    let p = appearance::find_palette(o.palette.as_deref().unwrap_or("rot"))?;
    Ok((o, p))
}

pub fn apply_user() -> Result<Vec<PathBuf>> {
    let out = rot_sys::fsutil::xdg_state_home()?.join("rot/theme");
    let (o, p) = selected()?;
    let tokens = appearance::resolve(&p, &o)?;
    let extra = Extra::default().with_both_modes(&p, &o)?;
    let written = render_all(&themes_dir().join("templates"), &out, &tokens, &extra)?;
    if let Err(e) = rot_desktop::appearance::apply(&tokens, &extra) {
        eprintln!("rot: gsettings appearance not applied: {e:#}");
    }
    Ok(written)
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
                    usage!("--system writes /etc/rot/theme and must run as root; run it with sudo");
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
                apply_user()?
            };
            emit(json, &written, |w| {
                eprintln!("Wrote {} theme files.", w.len())
            })
        }
    }
}
