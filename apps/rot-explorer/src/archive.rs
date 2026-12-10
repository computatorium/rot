use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use rot_sys::process::Cmd;

use crate::ops::{self, Outcome};

const EXTENSIONS: [&str; 22] = [
    ".tar",
    ".tar.gz",
    ".tgz",
    ".tar.bz2",
    ".tbz2",
    ".tar.xz",
    ".txz",
    ".tar.zst",
    ".tzst",
    ".tar.lz",
    ".tar.lzma",
    ".zip",
    ".7z",
    ".rar",
    ".cab",
    ".iso",
    ".cpio",
    ".jar",
    ".xpi",
    ".deb",
    ".rpm",
    ".whl",
];

pub fn strip_extension(name: &str) -> Option<&str> {
    let lower = name.to_lowercase();
    EXTENSIONS
        .iter()
        .filter(|e| lower.ends_with(*e))
        .max_by_key(|e| e.len())
        .and_then(|e| name.get(..name.len() - e.len()))
        .filter(|s| !s.is_empty())
}

pub fn is_archive(name: &str) -> bool {
    strip_extension(name).is_some()
}

pub fn archive_path(srcs: &[PathBuf], format: &str) -> Option<PathBuf> {
    let first = srcs.first()?;
    let dir = first.parent()?;
    let stem = match srcs {
        [one] => one.file_name().map_or_else(
            || "Archive".to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
        _ => dir.file_name().map_or_else(
            || "Archive".to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
    };
    Some(ops::unique_sibling_named(
        &dir.join(format!("{stem}.{format}")),
    ))
}

fn tool(out: &mut Outcome, program: &str) -> Option<Cmd> {
    match Cmd::tool(program) {
        Ok(c) => Some(c),
        Err(e) => {
            out.errors.push(format!(
                "{e:#}. Install libarchive, which provides bsdtar, to work with archives."
            ));
            None
        }
    }
}

pub fn extract(srcs: &[PathBuf], stop: &(dyn Fn() -> bool + Sync)) -> Outcome {
    let mut out = Outcome::default();
    let Some(base) = tool(&mut out, "bsdtar") else {
        return out;
    };
    for a in srcs {
        if stop() {
            out.cancelled = true;
            break;
        }
        let Some(dir) = a.parent() else { continue };
        let name = a
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let stem = strip_extension(&name).unwrap_or(&name).to_string();
        let dest = ops::unique_sibling_named(&dir.join(stem));
        if let Err(e) = std::fs::create_dir(&dest) {
            out.errors.push(format!("{}: {e}", dest.display()));
            continue;
        }
        let cmd = base
            .clone()
            .arg("--no-same-owner")
            .arg("-xf")
            .arg(a)
            .arg("-C")
            .arg(&dest);
        match cmd.capture_until(stop) {
            Ok(f) if f.success() => {
                out.done += 1;
                out.created.push(dest);
            }
            Ok(f) => {
                ops::discard(&dest);
                if stop() {
                    out.cancelled = true;
                    break;
                }
                out.errors
                    .push(f.describe_failure(&format!("extracting {}", a.display())));
            }
            Err(e) => {
                ops::discard(&dest);
                out.errors.push(format!("{}: {e:#}", a.display()));
            }
        }
    }
    out
}

pub fn compress(srcs: &[PathBuf], archive: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Outcome {
    let mut out = Outcome::default();
    let Some(base) = tool(&mut out, "bsdtar") else {
        return out;
    };
    let mut groups: Vec<(&Path, Vec<&OsStr>)> = Vec::new();
    for s in srcs {
        let (Some(parent), Some(name)) = (s.parent(), s.file_name()) else {
            continue;
        };
        match groups.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, names)) => names.push(name),
            None => groups.push((parent, vec![name])),
        }
    }
    let mut cmd = base.arg("-a").arg("-cf").arg(archive);
    for (parent, names) in groups {
        cmd = cmd.arg("-C").arg(parent);
        for n in names {
            let mut operand = OsString::from("./");
            operand.push(n);
            cmd = cmd.arg(operand);
        }
    }
    match cmd.capture_until(stop) {
        Ok(f) if f.success() => {
            out.done += srcs.len() as u64;
            out.created.push(archive.to_path_buf());
        }
        Ok(f) => {
            ops::discard(archive);
            if stop() {
                out.cancelled = true;
            } else {
                out.errors.push(f.describe_failure("creating the archive"));
            }
        }
        Err(e) => {
            ops::discard(archive);
            out.errors.push(format!("{e:#}"));
        }
    }
    out
}
