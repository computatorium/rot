use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_core::appearance::{self, themes_dir};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_theme::{Extra, Mode, NamedAccent, Overrides, Palette, Tokens, render};

const SYSTEM_THEME: &str = "/etc/rot/theme";

const SCHEMA: &str = "org.gnome.desktop.interface";

fn gsettings(tokens: &Tokens, extra: &Extra) -> Result<()> {
    let scheme = match tokens.mode {
        Mode::Dark => "prefer-dark",
        Mode::Light => "prefer-light",
    };
    let settings = [
        ("color-scheme", scheme.to_string()),
        ("gtk-theme", extra.gtk_theme.clone()),
        ("icon-theme", extra.icon_theme.clone()),
        ("cursor-theme", extra.cursor_theme.clone()),
        ("cursor-size", extra.cursor_size.to_string()),
        (
            "accent-color",
            NamedAccent::nearest_name(tokens.colors.accent).into(),
        ),
    ];
    let cancel = CancelToken::new();
    for (key, value) in settings {
        Cmd::tool("gsettings")?
            .args(["set", SCHEMA, key, &value])
            .run_checked(&cancel, &format!("gsettings set {key}"))?;
    }
    Ok(())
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
    if let Err(e) = gsettings(&tokens, &extra) {
        eprintln!("rot: gsettings appearance not applied: {e:#}");
    }
    Ok(written)
}

pub fn apply_system() -> Result<Vec<PathBuf>> {
    let (o, p) = selected()?;
    let extra = Extra::default().with_both_modes(&p, &o)?;
    let templates = themes_dir().join("templates");
    let mut all = Vec::new();
    for mode in [Mode::Dark, Mode::Light] {
        if p.variant(mode).is_some() {
            let t = Tokens::resolve(&p, mode, &o)?;
            all.extend(render_all(
                &templates,
                &Path::new(SYSTEM_THEME).join(mode.as_str()),
                &t,
                &extra,
            )?);
        }
    }
    Ok(all)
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
