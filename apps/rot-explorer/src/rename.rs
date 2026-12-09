use std::path::{Path, PathBuf};

use crate::model::valid_name;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub find: String,
    pub replace: String,
    pub start: u64,
    pub lower: bool,
    pub upper: bool,
    pub extension: bool,
}

fn counter(template: &str, n: u64) -> String {
    let mut out = String::new();
    let mut hashes = 0usize;
    let flush = |out: &mut String, hashes: &mut usize| {
        if *hashes > 0 {
            out.push_str(&format!("{n:0width$}", width = *hashes));
            *hashes = 0;
        }
    };
    for c in template.chars() {
        if c == '#' {
            hashes += 1;
        } else {
            flush(&mut out, &mut hashes);
            out.push(c);
        }
    }
    flush(&mut out, &mut hashes);
    out
}

fn split(name: &str, whole: bool) -> (&str, &str) {
    if whole {
        return (name, "");
    }
    match name.rfind('.').filter(|i| *i > 0) {
        Some(i) => name.split_at(i),
        None => (name, ""),
    }
}

pub fn new_name(plan: &Plan, name: &str, index: u64) -> String {
    let (stem, ext) = split(name, plan.extension);
    let n = plan.start + index;
    let mut stem = if plan.find.is_empty() {
        if plan.replace.is_empty() {
            stem.to_string()
        } else {
            counter(&plan.replace, n)
        }
    } else {
        stem.replace(&plan.find, &counter(&plan.replace, n))
    };
    if plan.lower {
        stem = stem.to_lowercase();
    } else if plan.upper {
        stem = stem.to_uppercase();
    }
    format!("{stem}{ext}")
}

pub fn pairs(plan: &Plan, paths: &[PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (i, from) in paths.iter().enumerate() {
        let Some(old) = from.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let new = new_name(plan, &old, i as u64);
        if new == old {
            continue;
        }
        valid_name(&new).map_err(|why| format!("\"{old}\" would become \"{new}\": {why}"))?;
        let to = from.with_file_name(&new);
        if out.iter().any(|(_, t)| *t == to) {
            return Err(format!("Two files would both be named \"{new}\"."));
        }
        if to.symlink_metadata().is_ok() && !paths.contains(&to) {
            return Err(format!("\"{new}\" already exists."));
        }
        out.push((from.clone(), to));
    }
    Ok(out)
}

pub fn ordered(pairs: Vec<(PathBuf, PathBuf)>) -> Vec<(PathBuf, PathBuf)> {
    let sources: Vec<&Path> = pairs.iter().map(|(f, _)| f.as_path()).collect();
    let (blocked, free): (Vec<_>, Vec<_>) = pairs
        .iter()
        .cloned()
        .partition(|(_, t)| sources.contains(&t.as_path()));
    let mut out = Vec::new();
    let mut staged = Vec::new();
    for (i, (from, to)) in blocked.into_iter().enumerate() {
        let tmp = from.with_file_name(format!(".rot-rename-{}-{i}", std::process::id()));
        out.push((from, tmp.clone()));
        staged.push((tmp, to));
    }
    let mut first = free;
    first.extend(out);
    first.extend(staged);
    first
}
