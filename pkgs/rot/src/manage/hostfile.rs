//! Writing files of the host flake, which is usually root-owned.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use anyhow::{Context, Result, anyhow};

use crate::common::fsutil;
use crate::common::process::{Cmd, Elevation};
use crate::common::tools;

use super::Ctx;
use super::build;
use super::util::{note, run_attached, user_temp, warn, writable};

const SUDO: Elevation = Elevation::Sudo { interactive: true };

/// Whether Git tracks `name` in the host flake; `None` when Git is missing
/// or cannot answer (e.g. a repository owned by another user).
pub fn git_tracked(ctx: &Ctx, dir: &Path, name: &str) -> Option<bool> {
    let git = tools::find("git")?;
    let out = Cmd::path(git)
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--error-unmatch", "--", name])
        .capture(&ctx.cancel)
        .ok()?;
    if out.cancelled {
        return None;
    }
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Replace a file of the host flake atomically. In a directory the user
/// cannot write (root-owned /etc/nixos), the contents are staged in a
/// private temporary file, installed next to the target with `sudo install
/// -T` (keeping the existing owner and mode, else the directory's owner and
/// 0644) and moved over it with `sudo mv -T`.
pub fn write_host_file(ctx: &Ctx, path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow!("{} has no file name", path.display()))?;
    let (mode, uid, gid) = match fs::metadata(path) {
        Ok(m) => (m.mode() & 0o7777, m.uid(), m.gid()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let d = fs::metadata(dir).with_context(|| format!("reading {}", dir.display()))?;
            (0o644, d.uid(), d.gid())
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if tools::is_root() || writable(dir) {
        return fsutil::atomic_write(path, contents, mode);
    }

    let staged = user_temp(&name, contents)?;
    let next = dir.join(format!(".{name}.rot-{}", std::process::id()));
    let install = Cmd::tool("install")?
        .arg("-m")
        .arg(format!("{mode:o}"))
        .arg("-o")
        .arg(uid.to_string())
        .arg("-g")
        .arg(gid.to_string())
        .args(["-T", "--"])
        .arg(&staged.0)
        .arg(&next)
        .elevate(SUDO);
    run_attached(ctx, &install, &format!("writing {name}"))?;
    let replace = Cmd::tool("mv")?
        .args(["-f", "-T", "--"])
        .arg(&next)
        .arg(path)
        .elevate(SUDO);
    if let Err(e) = run_attached(ctx, &replace, &format!("replacing {name}")) {
        let leftover = std::slice::from_ref(&next);
        let _ = build::sudo_remove(
            &ctx.uncancellable(),
            leftover,
            "removing the temporary file",
        );
        return Err(e);
    }
    Ok(())
}

fn remove_host_file(ctx: &Ctx, path: &Path) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    if tools::is_root() || writable(dir) {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
        };
    }
    build::sudo_remove(
        ctx,
        &[path.to_path_buf()],
        &format!("removing {}", path.display()),
    )
}

/// Put a host file back as it was (or remove a file this run created), even
/// after Ctrl-C, and say what happened.
pub fn restore_host_file(ctx: &Ctx, path: &Path, before: Option<&[u8]>) {
    let ctx = ctx.uncancellable();
    let result = match before {
        Some(b) => write_host_file(&ctx, path, b),
        None => remove_host_file(&ctx, path),
    };
    match result {
        Ok(()) => note(format_args!(
            "restored {}; the system is unchanged",
            path.display()
        )),
        Err(e) => warn(format_args!(
            "could not restore {}: {e:#}\nedit it yourself with `rot edit rot`",
            path.display()
        )),
    }
}
