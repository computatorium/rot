use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::template::{Template, file_component};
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
        .map(file_component)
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

pub fn apply(plan: &Plan) -> (usize, Vec<(PathBuf, String)>) {
    let mut done = 0;
    let mut failed = Vec::new();
    for m in &plan.moves {
        let made =
            m.to.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| rot_sys::fsutil::rename_noreplace(&m.from, &m.to));
        match made {
            Ok(()) => done += 1,
            Err(e) => failed.push((m.from.clone(), e.to_string())),
        }
    }
    (done, failed)
}
