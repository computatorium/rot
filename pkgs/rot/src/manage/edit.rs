//! `rot edit [FILE]`: open a file of the host flake in the user's editor.
//!
//! The editor always runs as the invoking user. When the user cannot write
//! the file (root-owned /etc/nixos), `sudo -e` copies it to a temporary
//! file, runs the unprivileged editor on the copy and installs the result.
//! A saved rot.json is checked right away, so mistakes show before a build.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, bail};

use crate::common::process::{Cmd, describe_status};
use crate::common::tools;

use super::Ctx;
use super::settings::{self, SETTINGS_FILE};
use super::util::{Cancelled, note, usage, writable};

pub fn run(ctx: &Ctx, file: Option<&str>) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let path = resolve_target(dir, file.unwrap_or("configuration"))?;
    let editor = editor_command();
    let before = fingerprint(&path);

    let cmd = if tools::is_root() || writable(&path) {
        let mut words = editor.split_whitespace();
        let program = words
            .next()
            .ok_or_else(|| anyhow!("the editor setting is empty; set $VISUAL or $EDITOR"))?;
        let resolved = tools::find(program).ok_or_else(|| {
            anyhow!(
                "editor `{program}` was not found; set $VISUAL or $EDITOR to an installed editor"
            )
        })?;
        Cmd::path(resolved).args(words).arg(&path).interactive()
    } else {
        // sudoedit: sudo itself reads SUDO_EDITOR from its (our) environment
        // and starts that editor as the user; only the copy back is root.
        Cmd::path(tools::sudo())
            .args(["-e", "--"])
            .arg(&path)
            .env("SUDO_EDITOR", &editor)
            .interactive()
    };

    note(format_args!("editing {}", path.display()));
    let status = cmd.run_attached(&ctx.cancel)?;
    if ctx.cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    if !status.success() {
        bail!(
            "the editor exited with {}; {} may not have been saved",
            describe_status(status),
            path.display()
        );
    }
    if fingerprint(&path) == before {
        note(format_args!("{} was not changed", path.display()));
        return Ok(());
    }
    if path == dir.join(SETTINGS_FILE) {
        settings::report_problems(ctx, dir);
    }
    note("saved; run `rot apply` to build it for the next boot (`rot apply --now` to switch now)");
    Ok(())
}

/// `$SUDO_EDITOR`/`$VISUAL`/`$EDITOR` (sudoedit's own order for the first),
/// defaulting to nano. May contain arguments, split on whitespace.
fn editor_command() -> String {
    let vars: &[&str] = if tools::is_root() {
        &["VISUAL", "EDITOR"]
    } else {
        &["SUDO_EDITOR", "VISUAL", "EDITOR"]
    };
    vars.iter()
        .filter_map(std::env::var_os)
        .filter_map(|v| v.into_string().ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "nano".to_string())
}

/// Size and modification time, to tell whether the editor saved anything.
fn fingerprint(path: &Path) -> Option<(u64, SystemTime)> {
    let m = fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Map the argument to a file inside the host flake, refusing anything that
/// would leave it. `rot` is the settings file rot.json; rot.nix, for
/// hand-written Nix, is opened by its name.
fn resolve_target(dir: &Path, arg: &str) -> Result<PathBuf> {
    let name = match arg {
        "configuration" | "config" => "configuration.nix",
        "rot" => SETTINGS_FILE,
        "hardware" => "hardware-configuration.nix",
        "flake" => "flake.nix",
        other => other,
    };
    let mut rel = PathBuf::from(name);
    if rel.is_absolute() {
        rel = rel.strip_prefix(dir).map(Path::to_path_buf).map_err(|_| {
            usage(format!(
                "{name} is outside the host flake {}",
                dir.display()
            ))
        })?;
    }
    if rel.as_os_str().is_empty()
        || !rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(usage(format!(
            "{name}: give a path inside {} without `..`",
            dir.display()
        )));
    }
    let root = fs::canonicalize(dir).with_context(|| format!("resolving {}", dir.display()))?;
    let path = dir.join(&rel);
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.is_dir() {
                return Err(usage(format!("{} is a directory", path.display())));
            }
            let real =
                fs::canonicalize(&path).with_context(|| format!("resolving {}", path.display()))?;
            if !real.starts_with(&root) {
                return Err(usage(format!(
                    "{} points outside the host flake {}",
                    path.display(),
                    dir.display()
                )));
            }
            Ok(path)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let settings_file = rel == Path::new(SETTINGS_FILE);
            if !settings_file && path.extension().is_none_or(|ext| ext != "nix") {
                return Err(usage(format!(
                    "{} does not exist; only new .nix files and {SETTINGS_FILE} can be created",
                    path.display()
                )));
            }
            let parent = path.parent().unwrap_or(dir);
            let real_parent = fs::canonicalize(parent).map_err(|_| {
                usage(format!(
                    "the directory {} does not exist; create it first",
                    parent.display()
                ))
            })?;
            if !real_parent.starts_with(&root) {
                return Err(usage(format!(
                    "{} is outside the host flake {}",
                    parent.display(),
                    dir.display()
                )));
            }
            if settings_file {
                note(format_args!(
                    "{} is new; `rot set` and `rot group` create it as well",
                    path.display()
                ));
            } else {
                note(format_args!(
                    "{} is new; remember to import it from configuration.nix",
                    path.display()
                ));
            }
            if dir.join(".git").exists() {
                note(format_args!(
                    "Nix only builds files Git tracks: run `git -C {} add {}` after saving",
                    dir.display(),
                    rel.display()
                ));
            }
            Ok(path)
        }
        Err(e) => Err(e).with_context(|| format!("checking {}", path.display())),
    }
}
