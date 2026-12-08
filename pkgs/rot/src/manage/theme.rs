//! `rot theme light|dark|toggle`: the session appearance, without root,
//! rebuild or network. The preference lives in
//! `$XDG_CONFIG_HOME/rot/appearance.conf` (`mode=dark|light`); the desktop's
//! own `/etc/rot/theme-apply` applies it to the running session.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::common::fsutil;
use crate::common::process::Cmd;
use crate::common::tools;

use super::util::{Cancelled, note, usage, warn};
use super::{Ctx, ThemeChoice};

pub const THEME_APPLY: &str = "/etc/rot/theme-apply";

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

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn run(ctx: &Ctx, choice: ThemeChoice) -> Result<()> {
    if tools::is_root() && std::env::var_os("SUDO_USER").is_some() {
        return Err(usage(
            "rot theme changes your own session; run it as your user, without sudo",
        ));
    }
    let apply = Path::new(THEME_APPLY);
    if !is_executable(apply) {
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
    let new = match choice {
        ThemeChoice::Light => Mode::Light,
        ThemeChoice::Dark => Mode::Dark,
        ThemeChoice::Toggle => current.other(),
    };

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

    let out = Cmd::path(apply).arg(new.as_str()).capture(&ctx.cancel)?;
    if out.cancelled {
        return Err(Cancelled.into());
    }
    for line in out.stdout_str().lines().chain(out.stderr_str().lines()) {
        if out.success() && !line.trim().is_empty() {
            eprintln!("{line}");
        }
    }
    if !out.success() {
        bail!(
            "{}\nhint: your preference is saved in {} and is used at your next login",
            out.describe_failure("applying the appearance"),
            conf.display()
        );
    }
    Ok(())
}
