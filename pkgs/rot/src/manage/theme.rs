//! `rot theme`: session mode switching and the system palette, accent and fonts.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Subcommand;
use serde_json::Value;

use crate::common::fsutil;
use crate::common::process::Cmd;
use crate::common::tools;

use super::Ctx;
use super::palettes::{self, Appearance, FONT_ROLES, Palettes};
use super::settings::{self, ApplyArgs, Key};
use super::util::{Cancelled, note, pad, usage, warn};

#[derive(Debug, Subcommand)]
pub enum ThemeCommand {
    /// Switch your session to dark mode, at once
    Dark,
    /// Switch your session to light mode, at once
    Light,
    /// Switch your session between dark and light, at once
    Toggle,
    /// Show the system's theme, palette, accent and modes, and your session's mode
    Show,
    /// List the palettes and the named accents
    List {
        /// Only palettes with this variant
        #[arg(long, value_parser = ["dark", "light"])]
        mode: Option<String>,
    },
    /// Find palettes whose id, name or author contains every term
    Search {
        #[arg(value_name = "TERM", required = true)]
        terms: Vec<String>,
    },
    /// Choose the system palette, accent and mode, then build and prepare the next boot
    #[command(
        after_help = "The accent is `palette` (the palette's own), a named accent from `rot \
                      theme list` or a #rrggbb colour. Without --mode, a palette with only one \
                      variant also sets the mode to it. A palette switches the `native` theme \
                      back to the desktop's default theme."
    )]
    Set {
        #[arg(value_name = "PALETTE")]
        palette: String,
        /// Accent: palette, a named accent or #rrggbb
        #[arg(long)]
        accent: Option<String>,
        /// System default mode
        #[arg(long, value_parser = ["dark", "light"])]
        mode: Option<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },
    /// List the fonts of Rot's catalog, by role
    Fonts {
        /// Only this role
        #[arg(value_parser = FONT_ROLES)]
        role: Option<String>,
    },
    /// Choose a font or the font size, then build and prepare the next boot
    #[command(
        after_help = "Roles: ui (interface), monospace, serif, emoji take an id from `rot theme \
                      fonts`; size takes points. `rot unset font|mono-font|serif-font|emoji-font|\
                      font-size` returns to the desktop's default. Any other installed family can \
                      be set with fonts.fontconfig.defaultFonts in a .nix file."
    )]
    Font {
        #[arg(value_parser = ["ui", "monospace", "serif", "emoji", "size"])]
        role: String,
        #[arg(value_name = "FONT|POINTS")]
        value: String,
        #[command(flatten)]
        apply: ApplyArgs,
    },
}

pub fn command(ctx: &Ctx, command: ThemeCommand) -> Result<()> {
    match command {
        ThemeCommand::Dark => run(ctx, Some(Mode::Dark)),
        ThemeCommand::Light => run(ctx, Some(Mode::Light)),
        ThemeCommand::Toggle => run(ctx, None),
        ThemeCommand::Show => show(ctx),
        ThemeCommand::List { mode } => list(mode.as_deref(), &[]),
        ThemeCommand::Search { terms } => list(None, &terms),
        ThemeCommand::Set {
            palette,
            accent,
            mode,
            apply,
        } => set(ctx, &palette, accent.as_deref(), mode.as_deref(), apply),
        ThemeCommand::Fonts { role } => fonts(role.as_deref()),
        ThemeCommand::Font { role, value, apply } => {
            let key = match role.as_str() {
                "ui" => Key::Font,
                "monospace" => Key::MonoFont,
                "serif" => Key::SerifFont,
                "emoji" => Key::EmojiFont,
                _ => Key::FontSize,
            };
            settings::set(ctx, key, &value, apply)
        }
    }
}

fn current_appearance() -> Option<Appearance> {
    Appearance::load(Path::new(palettes::CURRENT_APPEARANCE)).ok()
}

fn show(ctx: &Ctx) -> Result<()> {
    let Some(a) = current_appearance() else {
        bail!(
            "{} is missing: this system was built before palettes existed; `rot apply` \
             builds a current one",
            palettes::CURRENT_APPEARANCE
        );
    };
    let system_mode = ctx
        .release
        .as_ref()
        .map_or(a.mode.as_str(), |r| r.mode.as_str());
    let session = read_preference()?.map(Mode::as_str);
    let mut out = vec![format!("theme    {}", a.theme)];
    let names: Vec<String> = a
        .modes
        .iter()
        .filter_map(|m| a.variants.get(m).map(|v| format!("{} ({m})", v.name)))
        .collect();
    out.push(format!("palette  {}: {}", a.palette, names.join(", ")));
    out.push(format!("accent   {}", a.accent));
    if let Some(f) = &a.fonts {
        let family = |role: &str| {
            f.families
                .get(role)
                .cloned()
                .or_else(|| f.id(role).map(str::to_string))
                .unwrap_or_default()
        };
        out.push(format!(
            "fonts    {} {}pt, {} (monospace), {} (serif), {} (emoji); coverage {}",
            family("ui"),
            f.size,
            family("monospace"),
            family("serif"),
            family("emoji"),
            f.coverage
        ));
    }
    out.push(format!(
        "modes    {}; system default {system_mode}; your session {}",
        a.modes.join(" and "),
        session.unwrap_or("the system default")
    ));
    if a.theme == "native" {
        out.push(
            "The native theme uses each desktop's own colours; the palette applies to the rot \
             theme."
                .to_string(),
        );
    }
    for m in &a.modes {
        let Some(v) = a.variants.get(m) else { continue };
        let role = |k: &str| v.role(k).unwrap_or("?").to_string();
        out.push(format!(
            "{m:<5}    background {}  text {}  accent {} on {}",
            role("background"),
            role("text"),
            role("accentText"),
            role("accent")
        ));
    }
    println!("{}", out.join("\n"));
    Ok(())
}

fn list(mode: Option<&str>, terms: &[String]) -> Result<()> {
    let p = Palettes::load()?;
    let configured = current_appearance().map(|a| a.palette);
    let terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let mut rows = Vec::new();
    for id in p.ids() {
        let vs = p.variants(id);
        if mode.is_some_and(|m| !vs.iter().any(|e| e.variant == m)) {
            continue;
        }
        let hay = vs
            .iter()
            .map(|e| format!("{} {} {} {}", e.id, e.scheme, e.name, e.author))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if !terms.iter().all(|t| hay.contains(t.as_str())) {
            continue;
        }
        let variants: Vec<&str> = vs.iter().map(|e| e.variant.as_str()).collect();
        rows.push((
            configured.as_deref() == Some(id),
            id,
            variants.join("+"),
            vs[0].name.clone(),
        ));
    }
    if rows.is_empty() {
        bail!("no palette matches; `rot theme list` shows every palette");
    }
    let w = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
    let mut out = vec![format!(
        "{} palette{} (* = this system's)",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" }
    )];
    for (current, id, variants, name) in &rows {
        out.push(format!(
            "  {} {}  {:<10}  {name}",
            if *current { "*" } else { " " },
            pad(id, w),
            variants
        ));
    }
    if terms.is_empty() {
        out.push(String::new());
        out.push(format!(
            "Accents: palette (the palette's own), {}, or any #rrggbb.",
            p.accents
                .iter()
                .map(|a| format!("{} ({})", a.id, a.color))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        out.push(
            "Choose with `rot theme set <palette> [--accent <accent>] [--mode dark|light]`."
                .to_string(),
        );
    }
    println!("{}", out.join("\n"));
    Ok(())
}

fn fonts(role: Option<&str>) -> Result<()> {
    let Some(catalog) = Palettes::load()?.fonts else {
        bail!(
            "{} has no font catalog; `rot apply` builds a system that has one",
            palettes::PALETTES_JSON
        );
    };
    let configured = current_appearance().and_then(|a| a.fonts);
    let mut out = Vec::new();
    for r in FONT_ROLES.iter().filter(|r| role.is_none_or(|x| x == **r)) {
        let fonts = catalog.of_role(r);
        let w = fonts.iter().map(|f| f.id.len()).max().unwrap_or(0);
        let n = fonts.iter().map(|f| f.name.len()).max().unwrap_or(0);
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(format!("{r} fonts (* = this system's):"));
        for f in fonts {
            let current = configured.as_ref().and_then(|c| c.id(r)) == Some(f.id.as_str());
            out.push(
                format!(
                    "  {} {}  {}  {}",
                    if current { "*" } else { " " },
                    pad(&f.id, w),
                    pad(&f.name, n),
                    f.note
                )
                .trim_end()
                .to_string(),
            );
        }
    }
    out.push(String::new());
    out.push(format!(
        "Sizes: {} to {} points{}. Choose with `rot theme font <role> <id>` or `rot theme font \
         size <points>`.",
        catalog.sizes.min,
        catalog.sizes.max,
        configured
            .as_ref()
            .map_or_else(String::new, |c| format!(" (this system: {})", c.size))
    ));
    println!("{}", out.join("\n"));
    Ok(())
}

fn set(
    ctx: &Ctx,
    palette: &str,
    accent: Option<&str>,
    mode: Option<&str>,
    apply: ApplyArgs,
) -> Result<()> {
    let p = Palettes::load()?;
    if let Some(problem) = p.palette_problem(palette) {
        return Err(usage(problem));
    }
    if let Some(problem) = accent.and_then(|a| p.accent_problem(a)) {
        return Err(usage(problem));
    }
    let variants: Vec<String> = p
        .variants(palette)
        .iter()
        .map(|e| e.variant.clone())
        .collect();
    if let Some(problem) = mode.and_then(|m| p.mode_problem(palette, m)) {
        return Err(usage(problem));
    }
    settings::edit_settings(ctx, apply, |_, doc| {
        let path = |k: &'static str| -> [&'static str; 2] { ["appearance", k] };
        if doc.get(&path("theme")).and_then(Value::as_str) == Some("native") {
            doc.remove(&path("theme"));
            note(format_args!(
                "theme: native → the desktop's default, so the palette shows"
            ));
        }
        doc.set(&path("palette"), Value::String(palette.to_string()));
        if let Some(a) = accent {
            doc.set(&path("accent"), Value::String(a.to_string()));
        }
        let configured = doc
            .get(&path("mode"))
            .and_then(Value::as_str)
            .unwrap_or("dark")
            .to_string();
        let new_mode = match mode {
            Some(m) => Some(m.to_string()),
            None if !variants.contains(&configured) => {
                let only = variants[0].clone();
                note(format_args!(
                    "mode: {configured} → {only} ({palette} has no {configured} variant)"
                ));
                Some(only)
            }
            None => None,
        };
        if let Some(m) = new_mode {
            doc.set(&path("mode"), Value::String(m));
        }
        Ok(())
    })
}

pub const THEME_APPLY: &str = "/etc/rot/theme-apply";
const APPLY_TIMEOUT: u32 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "dark" => Some(Mode::Dark),
            "light" => Some(Mode::Light),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::Light => "light",
        }
    }

    fn other(self) -> Mode {
        match self {
            Mode::Dark => Mode::Light,
            Mode::Light => Mode::Dark,
        }
    }
}

pub fn appearance_conf() -> Result<PathBuf> {
    Ok(fsutil::xdg_config_home()?.join("rot/appearance.conf"))
}

pub(super) fn parse_mode_line(line: &str) -> Option<&str> {
    let (key, value) = line.trim().split_once('=')?;
    (key.trim() == "mode").then(|| value.trim())
}

/// The user's saved preference, if any. An unrecognised value is reported
/// and ignored.
pub fn read_preference() -> Result<Option<Mode>> {
    let path = appearance_conf()?;
    let Some(text) = fsutil::read_opt(&path)? else {
        return Ok(None);
    };
    let Some(value) = text.lines().filter_map(parse_mode_line).next_back() else {
        return Ok(None);
    };
    match Mode::parse(value) {
        Some(m) => Ok(Some(m)),
        None => {
            warn(format_args!(
                "ignoring mode={value} in {} (expected dark or light)",
                path.display()
            ));
            Ok(None)
        }
    }
}

/// Replace (or add) the `mode=` line, keeping anything else the user wrote.
fn write_preference(path: &Path, mode: Mode) -> Result<()> {
    let old = fsutil::read_opt(path)?.unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| parse_mode_line(l).is_none())
        .map(str::to_string)
        .collect();
    lines.push(format!("mode={}", mode.as_str()));
    let mut text = lines.join("\n");
    text.push('\n');
    fsutil::atomic_write(path, text.as_bytes(), 0o644)
}

/// Switch the session to `choice`, or toggle it.
fn run(ctx: &Ctx, choice: Option<Mode>) -> Result<()> {
    if tools::is_root() && std::env::var_os("SUDO_USER").is_some() {
        return Err(usage(
            "rot theme changes your own session; run it as your user, without sudo",
        ));
    }
    let apply = Path::new(THEME_APPLY);
    if !tools::is_executable(apply) {
        let desktop = ctx.release.as_ref().map_or("this", |r| r.desktop.as_str());
        bail!(
            "the {desktop} desktop profile has no switchable appearance ({THEME_APPLY} is not \
             installed); your preference was not changed"
        );
    }

    let default = ctx
        .release
        .as_ref()
        .and_then(|r| Mode::parse(&r.mode))
        .unwrap_or(Mode::Dark);
    let current = read_preference()?.unwrap_or(default);
    let new = choice.unwrap_or_else(|| current.other());
    if let Some(a) = current_appearance()
        && a.theme != "native"
        && !a.modes.iter().any(|m| m == new.as_str())
    {
        bail!(
            "the {} palette has no {} variant, so this system has only {} mode; `rot theme \
             set <palette>` chooses a palette with both (`rot theme list --mode {}`)",
            a.palette,
            new.as_str(),
            a.modes.join(" and "),
            new.as_str()
        );
    }

    let conf = appearance_conf()?;
    write_preference(&conf, new)?;
    if new == current {
        note(format_args!("appearance: {} (re-applying)", new.as_str()));
    } else {
        note(format_args!(
            "appearance: {} → {}",
            current.as_str(),
            new.as_str()
        ));
    }

    let out = Cmd::path(apply)
        .arg(new.as_str())
        .timeout(APPLY_TIMEOUT)?
        .own_process_group()
        .capture(&ctx.cancel)?;
    if out.cancelled {
        return Err(Cancelled.into());
    }
    for line in out.stdout_str().lines().chain(out.stderr_str().lines()) {
        if out.success() && !line.trim().is_empty() {
            eprintln!("{line}");
        }
    }
    if !out.success() {
        let why = if out.timed_out() {
            format!("applying the appearance took longer than {APPLY_TIMEOUT} s")
        } else {
            out.describe_failure("applying the appearance")
        };
        bail!(
            "{why}\nhint: your preference is saved in {} and is used at your next login",
            conf.display()
        );
    }
    Ok(())
}
