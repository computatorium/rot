//! What copy and cut put on the clipboard and what paste accepts.
//!
//! File managers exchange `text/uri-list` (RFC 2483: `file://` URIs, CRLF)
//! and GNOME's `x-special/gnome-copied-files` (`copy` or `cut`, then one URI
//! per line, LF, no trailing newline), which also carries cut versus copy.
//! Explorer offers both, plus the paths as text, and accepts any of them (or
//! plain absolute paths).

use std::path::PathBuf;

use rot_ui::{ClipData, TEXT_MIMES};

use crate::places::percent_decode_path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipOp {
    Copy,
    Cut,
}

/// `text/uri-list`.
pub fn to_uri_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("{}\r\n", rot_desktop::file_uri(p)))
        .collect()
}

/// `x-special/gnome-copied-files`.
pub fn to_gnome(op: ClipOp, paths: &[PathBuf]) -> String {
    let mut s = match op {
        ClipOp::Copy => "copy".to_string(),
        ClipOp::Cut => "cut".to_string(),
    };
    for p in paths {
        s.push('\n');
        s.push_str(&rot_desktop::file_uri(p));
    }
    s
}

pub const URI_LIST: &str = "text/uri-list";
pub const GNOME: &str = "x-special/gnome-copied-files";

/// What copy or cut offers: every format, each built when read.
pub fn offer(op: ClipOp, paths: &[PathBuf]) -> ClipData {
    let (a, b, c) = (paths.to_vec(), paths.to_vec(), paths.to_vec());
    let mut d = ClipData::new()
        .with(URI_LIST, move || to_uri_list(&a).into_bytes())
        .with(GNOME, move || to_gnome(op, &b).into_bytes());
    for m in TEXT_MIMES {
        let c = c.clone();
        d = d.with(m, move || to_paths(&c).into_bytes());
    }
    d
}

/// What paste asks for, best first: the format that says cut or copy.
pub fn paste_mimes() -> Vec<&'static str> {
    [GNOME, URI_LIST].into_iter().chain(TEXT_MIMES).collect()
}

fn to_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The files named by clipboard text and the operation if the text said
/// one. `None` when no line is a `file://` URI or an absolute path.
pub fn parse(text: &str) -> Option<(Option<ClipOp>, Vec<PathBuf>)> {
    let mut op = None;
    let mut paths = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if i == 0 && line == "copy" {
            op = Some(ClipOp::Copy);
        } else if i == 0 && line == "cut" {
            op = Some(ClipOp::Cut);
        } else if let Some(rest) = line.strip_prefix("file://") {
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            if rest.starts_with('/') {
                paths.push(percent_decode_path(rest));
            } else {
                return None;
            }
        } else if line.starts_with('/') && !line.contains("://") {
            paths.push(PathBuf::from(line));
        } else {
            return None;
        }
    }
    (!paths.is_empty()).then_some((op, paths))
}

