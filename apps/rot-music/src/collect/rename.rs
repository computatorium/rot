use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::template::Template;
use crate::library::Track;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub moves: Vec<Move>,
    pub skipped: Vec<(PathBuf, String)>,
}

pub fn target(root: &Path, template: &Template, t: &Track<'_>) -> Option<PathBuf> {
    let from = Path::new(t.location());
    let ext = from.extension()?.to_string_lossy().into_owned();
    let text = template.apply(t);
    let parts: Vec<String> = text
        .split('/')
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    let (last, dirs) = parts.split_last()?;
    let mut to = root.to_path_buf();
    for d in dirs {
        to.push(d);
    }
    to.push(format!("{last}.{ext}"));
    Some(to)
}

pub fn plan<'a>(
    root: &Path,
    template: &Template,
    tracks: impl IntoIterator<Item = Track<'a>>,
) -> Plan {
    let mut out = Plan::default();
    let mut claimed: HashSet<PathBuf> = HashSet::new();
    for t in tracks {
        let from = PathBuf::from(t.location());
        let Some(to) = target(root, template, &t) else {
            out.skipped.push((from, "the name is empty".to_owned()));
            continue;
        };
        if to == from {
            continue;
        }
        if to.exists() || !claimed.insert(to.clone()) {
            out.skipped
                .push((from, format!("{} already exists", to.display())));
            continue;
        }
        out.moves.push(Move { from, to });
    }
    out
}

pub fn relocate(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match rot_sys::fsutil::rename_noreplace(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(rustix_exdev()) => {
            let tmp = to.with_file_name(format!(
                ".{}.rot-move",
                to.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
            std::fs::copy(from, &tmp)?;
            let same = std::fs::metadata(from)?.len() == std::fs::metadata(&tmp)?.len();
            if !same {
                let _ = std::fs::remove_file(&tmp);
                return Err(std::io::Error::other("the copy did not match the original"));
            }
            std::fs::File::open(&tmp)?.sync_all()?;
            rot_sys::fsutil::rename_noreplace(&tmp, to)?;
            std::fs::remove_file(from)
        }
        Err(e) => Err(e),
    }
}

fn rustix_exdev() -> i32 {
    18
}

pub struct Applied {
    pub done: Vec<Move>,
    pub failed: Vec<(PathBuf, String)>,
}

pub fn apply(plan: &Plan, journal: &mut super::journal::Journal) -> Applied {
    let mut out = Applied {
        done: Vec::new(),
        failed: Vec::new(),
    };
    for m in &plan.moves {
        match relocate(&m.from, &m.to) {
            Ok(()) => {
                journal.moved(&m.from, &m.to);
                out.done.push(m.clone());
            }
            Err(e) => out.failed.push((m.from.clone(), e.to_string())),
        }
    }
    out
}
