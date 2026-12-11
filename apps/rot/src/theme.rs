use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use rot_core::usage;
use rot_desktop::appearance::{apply_system, apply_user, render_dir};
use rot_theme::{Extra, Mode, Overrides, Palette, Schemes, Tokens};
use serde::Serialize;

use rot_core::appearance::{self, themes_dir};
use rot_core::cli::emit;
use rot_core::fmt;
use rot_desktop::store::{Scope, Target};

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
            let env = crate::store::env()?;
            let key = "appearance.palette";
            let saved = crate::store::write(
                &env,
                Scope::User,
                Target::ROT,
                key,
                &toml::Value::String(palette),
            )?;
            crate::store::report(&env, Scope::User, Target::ROT, key, &saved);
            Ok(())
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
            let written = if system {
                if !rot_sys::tools::is_root() {
                    usage!("--system writes /etc/rot/theme and must run as root; run it with sudo");
                }
                apply_system()?
            } else {
                apply_user()?
            };
            emit(json, &written, |w| {
                eprintln!("Wrote {} theme files.", w.len())
            })
        }
    }
}
