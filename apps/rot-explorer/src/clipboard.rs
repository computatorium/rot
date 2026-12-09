//! What copy and cut put on the clipboard and what paste accepts.
//!
//! File managers exchange `text/uri-list` (RFC 2483: `file://` URIs, CRLF)
//! and GNOME's `x-special/gnome-copied-files` (`copy` or `cut`, then one URI
//! per line, LF, no trailing newline). rot-ui's clipboard carries text only
//! (ROT-GAP(ui-clipboard-mime)), so Explorer offers the URI list as the text
//! and accepts either format, or plain absolute paths, as text.

use std::path::{Path, PathBuf};

use crate::places::{percent_decode, percent_encode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipOp {
    Copy,
    Cut,
}

pub fn uri_of(p: &Path) -> String {
    format!("file://{}", percent_encode(&p.to_string_lossy()))
}

/// `text/uri-list`.
pub fn to_uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| format!("{}\r\n", uri_of(p))).collect()
}

/// `x-special/gnome-copied-files`; offered once the clipboard can carry
/// several formats.
#[cfg_attr(not(test), allow(dead_code))]
pub fn to_gnome(op: ClipOp, paths: &[PathBuf]) -> String {
    let mut s = match op {
        ClipOp::Copy => "copy".to_string(),
        ClipOp::Cut => "cut".to_string(),
    };
    for p in paths {
        s.push('\n');
        s.push_str(&uri_of(p));
    }
    s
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
                paths.push(PathBuf::from(percent_decode(rest)));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn uri_list_is_percent_encoded_with_crlf() {
        let t = to_uri_list(&[p("/home/me/a b.txt"), p("/tmp/ü")]);
        assert_eq!(t, "file:///home/me/a%20b.txt\r\nfile:///tmp/%C3%BC\r\n");
    }

    #[test]
    fn gnome_format_leads_with_the_operation() {
        assert_eq!(
            to_gnome(ClipOp::Cut, &[p("/a"), p("/b c")]),
            "cut\nfile:///a\nfile:///b%20c"
        );
        assert_eq!(to_gnome(ClipOp::Copy, &[p("/a")]), "copy\nfile:///a");
    }

    #[test]
    fn both_formats_and_plain_paths_parse_back() {
        let files = vec![p("/home/me/a b.txt"), p("/tmp/ü#x")];
        assert_eq!(parse(&to_uri_list(&files)), Some((None, files.clone())));
        assert_eq!(
            parse(&to_gnome(ClipOp::Cut, &files)),
            Some((Some(ClipOp::Cut), files.clone()))
        );
        assert_eq!(parse("/x/y\n/z"), Some((None, vec![p("/x/y"), p("/z")])));
        assert_eq!(
            parse("# comment\nfile://localhost/etc/hosts\n"),
            Some((None, vec![p("/etc/hosts")]))
        );
    }

    #[test]
    fn other_text_is_not_a_file_list() {
        assert_eq!(parse("hello world"), None);
        assert_eq!(parse("https://example.org/x"), None);
        assert_eq!(parse("file://host/etc/hosts"), None);
        assert_eq!(parse("copy"), None);
        assert_eq!(parse(""), None);
    }
}
