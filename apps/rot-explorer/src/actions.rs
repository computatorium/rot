use std::path::{Path, PathBuf};

use crate::config::Action;
use crate::model::Item;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Empty,
    Selection,
}

fn mime_matches(pattern: &str, mime: &str) -> bool {
    match pattern.trim() {
        "" | "*" | "*/*" => true,
        p => match p.strip_suffix("/*") {
            Some(major) => mime.split('/').next() == Some(major),
            None => p == mime,
        },
    }
}

pub fn applies(a: &Action, target: Target, sel: &[Item]) -> bool {
    if a.name.trim().is_empty() || a.command.trim().is_empty() {
        return false;
    }
    match (a.applies.as_str(), target) {
        ("none", Target::Empty) => true,
        (_, Target::Empty) | ("none", Target::Selection) => false,
        (kind, Target::Selection) => {
            !sel.is_empty()
                && sel.iter().all(|i| {
                    let kind_ok = match kind {
                        "files" => !i.is_dir,
                        "folders" => i.is_dir,
                        _ => true,
                    };
                    kind_ok && (i.is_dir || mime_matches(&a.mime, &i.mime))
                })
        }
    }
}

fn sub(arg: &str, files: &[PathBuf], dir: &Path) -> String {
    let first = files.first();
    let name = first
        .and_then(|f| f.file_name())
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut out = String::new();
    let mut it = arg.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('f') => out.push_str(&first.map_or_else(String::new, |f| f.display().to_string())),
            Some('d') => out.push_str(&dir.display().to_string()),
            Some('n') => out.push_str(&name),
            Some('u') => {
                out.push_str(&first.map_or_else(String::new, |f| rot_desktop::file_uri(f)))
            }
            Some('%') => out.push('%'),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

pub fn argv(a: &Action, files: &[PathBuf], dir: &Path) -> Option<Vec<String>> {
    let words = rot_desktop::split_exec(&a.command)?;
    let mut out = Vec::new();
    for w in words {
        match w.as_str() {
            "%F" => out.extend(files.iter().map(|f| f.display().to_string())),
            "%U" => out.extend(files.iter().map(|f| rot_desktop::file_uri(f))),
            _ => out.push(sub(&w, files, dir)),
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(if a.terminal {
        rot_desktop::launch::in_terminal(&rot_desktop::launch::terminal(), &out)
    } else {
        out
    })
}

pub fn run(a: &Action, files: &[PathBuf], dir: &Path) -> anyhow::Result<()> {
    let argv = argv(a, files, dir)
        .ok_or_else(|| anyhow::anyhow!("the command of \"{}\" is empty or badly quoted", a.name))?;
    rot_desktop::launch::launch(&argv, Some(dir))
}
