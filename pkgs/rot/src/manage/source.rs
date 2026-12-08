//! Comparison of the host flake directory with the source recorded in a
//! generation (`rot/host-source`), done in Rust without Nix.
//!
//! Regular files are compared by content, symlinks by target; permissions
//! are ignored (the store normalises them). `.git` directories are skipped:
//! for a Git host flake only tracked files reach the store, so untracked
//! files show up as "not in the generation".

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    File(u64),
    Symlink(PathBuf),
    Dir,
    Other,
}

#[derive(Debug, Default)]
pub struct TreeDiff {
    /// Present in both, with different content or type.
    pub changed: Vec<PathBuf>,
    /// In the working directory only.
    pub added: Vec<PathBuf>,
    /// In the recorded source only.
    pub removed: Vec<PathBuf>,
    /// Could not be read in the working directory.
    pub unreadable: Vec<PathBuf>,
}

impl TreeDiff {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.unreadable.is_empty()
    }

    pub fn count(&self) -> usize {
        self.changed.len() + self.added.len() + self.removed.len() + self.unreadable.len()
    }

    /// Indented lines describing the difference, at most `limit` files.
    pub fn lines(&self, limit: usize) -> Vec<String> {
        let groups: [(&str, &Vec<PathBuf>); 4] = [
            ("changed      ", &self.changed),
            ("new          ", &self.added),
            ("deleted      ", &self.removed),
            ("unreadable   ", &self.unreadable),
        ];
        let mut out = Vec::new();
        for (label, files) in groups {
            for f in files {
                if out.len() == limit {
                    out.push(format!("  … and {} more", self.count() - limit));
                    return out;
                }
                out.push(format!("  {label}{}", f.display()));
            }
        }
        out
    }
}

/// Compare `recorded` (a store copy of the host flake) with `working`.
pub fn diff_trees(recorded: &Path, working: &Path) -> Result<TreeDiff> {
    let mut ignored = Vec::new();
    let old = walk(recorded, &mut ignored)?;
    let mut diff = TreeDiff::default();
    let new = walk(working, &mut diff.unreadable)?;

    for (rel, kind) in &old {
        match new.get(rel) {
            None => {
                if *kind != Kind::Dir {
                    diff.removed.push(rel.clone());
                }
            }
            Some(other) => match (kind, other) {
                (Kind::File(a), Kind::File(b)) => {
                    if a != b {
                        diff.changed.push(rel.clone());
                    } else {
                        match same_content(&recorded.join(rel), &working.join(rel)) {
                            Ok(true) => {}
                            Ok(false) => diff.changed.push(rel.clone()),
                            Err(_) => diff.unreadable.push(rel.clone()),
                        }
                    }
                }
                (a, b) if a == b => {}
                _ => diff.changed.push(rel.clone()),
            },
        }
    }
    for (rel, kind) in &new {
        if *kind != Kind::Dir && !old.contains_key(rel) {
            diff.added.push(rel.clone());
        }
    }
    diff.unreadable.sort();
    Ok(diff)
}

fn walk(root: &Path, unreadable: &mut Vec<PathBuf>) -> Result<BTreeMap<PathBuf, Kind>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(rel) = pending.pop() {
        let dir = root.join(&rel);
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if rel.as_os_str().is_empty() => {
                return Err(e).with_context(|| format!("reading {}", root.display()));
            }
            Err(_) => {
                unreadable.push(rel);
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    unreadable.push(rel.clone());
                    continue;
                }
            };
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let child = rel.join(&name);
            let kind = match entry.file_type() {
                Ok(t) if t.is_symlink() => match fs::read_link(entry.path()) {
                    Ok(target) => Kind::Symlink(target),
                    Err(_) => {
                        unreadable.push(child);
                        continue;
                    }
                },
                Ok(t) if t.is_dir() => {
                    pending.push(child.clone());
                    Kind::Dir
                }
                Ok(t) if t.is_file() => match entry.metadata() {
                    Ok(m) => Kind::File(m.len()),
                    Err(_) => {
                        unreadable.push(child);
                        continue;
                    }
                },
                Ok(_) => Kind::Other,
                Err(_) => {
                    unreadable.push(child);
                    continue;
                }
            };
            out.insert(child, kind);
        }
    }
    Ok(out)
}

fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    let mut fa = fs::File::open(a)?;
    let mut fb = fs::File::open(b)?;
    let mut ba = [0u8; 8192];
    let mut bb = [0u8; 8192];
    loop {
        let na = read_full(&mut fa, &mut ba)?;
        let nb = read_full(&mut fb, &mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

/// Fill `buf` as far as the file allows; returns the number of bytes read.
fn read_full(f: &mut fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
