//! `file://` URIs and percent-encoding: the one implementation every
//! Rot component uses (desktop entries, drag and drop, the clipboard, the
//! trash, opening links).

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// `file://` URI of an absolute path (RFC 3986: unreserved characters and
/// `/` stay, the rest is percent-encoded byte by byte).
pub fn file_uri(p: &Path) -> String {
    format!("file://{}", percent_encode_bytes(p.as_os_str().as_bytes()))
}

/// Encode a path for a `file://` URI.
pub fn percent_encode(p: &str) -> String {
    percent_encode_bytes(p.as_bytes())
}

/// Byte-wise [`percent_encode`]: a path that is not UTF-8 survives.
pub fn percent_encode_bytes(p: &[u8]) -> String {
    let mut out = String::with_capacity(p.len());
    for &b in p {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode `%XX` escapes to the bytes they stand for (malformed escapes stay
/// as they are).
pub fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let mut rest = s.as_bytes();
    let mut out = Vec::with_capacity(rest.len());
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while let Some((&c, tail)) = rest.split_first() {
        if c == b'%'
            && let [h, l, ..] = *tail
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            out.push(h * 16 + l);
            rest = tail.get(2..).unwrap_or_default();
        } else {
            out.push(c);
            rest = tail;
        }
    }
    out
}

/// The path a `file://` URI's escaped part names (bytes, not necessarily UTF-8).
pub fn percent_decode_path(s: &str) -> PathBuf {
    PathBuf::from(OsString::from_vec(percent_decode_bytes(s)))
}

/// The scheme of `uri` in lower case (`https`, `mailto`, `file`), if it has
/// one (RFC 3986: a letter, then letters, digits, `+`, `-`, `.`).
pub fn scheme(uri: &str) -> Option<String> {
    let (s, _) = uri.split_once(':')?;
    let mut c = s.chars();
    (c.next()?.is_ascii_alphabetic() && c.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
        .then(|| s.to_ascii_lowercase())
}

/// The local path a `file:` URI names: `file:///a%20b`, `file://localhost/a`
/// and `file:/a` do; a URI for another host or without an absolute path
/// does not.
pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    if scheme(uri)? != "file" {
        return None;
    }
    let rest = &uri["file:".len()..];
    let path = match rest.strip_prefix("//") {
        Some(after) => {
            let (host, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
                return None;
            }
            path
        }
        None => rest,
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.starts_with('/').then(|| percent_decode_path(path))
}

/// The local files of a `text/uri-list` (RFC 2483: one URI per line, `#`
/// comments, CRLF); other schemes and remote hosts are skipped.
pub fn uri_list_paths(bytes: &[u8]) -> Vec<PathBuf> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(file_uri_path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_paths_round_trip_through_file_uris() {
        let p = PathBuf::from(OsString::from_vec(b"/tmp/caf\xe9 \xff.txt".to_vec()));
        let uri = file_uri(&p);
        assert_eq!(uri, "file:///tmp/caf%E9%20%FF.txt");
        assert_eq!(file_uri_path(&uri), Some(p));
    }

    #[test]
    fn file_uris_name_local_paths_only() {
        for (u, want) in [
            ("file:///a%20b/c", Some("/a b/c")),
            ("file://localhost/a", Some("/a")),
            ("file:/a", Some("/a")),
            ("FILE:///x", Some("/x")),
            ("file://nas/share/a", None),
            ("file:relative", None),
            ("https://example.org/a", None),
            ("/plain/path", None),
        ] {
            assert_eq!(file_uri_path(u), want.map(PathBuf::from), "{u}");
        }
    }

    #[test]
    fn schemes_are_recognized() {
        assert_eq!(scheme("HTTPS://x").as_deref(), Some("https"));
        assert_eq!(scheme("mailto:a@b").as_deref(), Some("mailto"));
        assert_eq!(scheme("git+ssh://h").as_deref(), Some("git+ssh"));
        assert_eq!(scheme("1http://x"), None);
        assert_eq!(scheme("no scheme"), None);
        assert_eq!(scheme("a b:c"), None);
    }

    #[test]
    fn uri_lists_keep_local_files_in_order() {
        let l = b"# dropped from a file manager\r\nfile:///home/me/a%20b.png\r\n\r\nhttps://x.org/p\r\nfile://other/h\r\nfile:///tmp/c\r\n";
        assert_eq!(
            uri_list_paths(l),
            [PathBuf::from("/home/me/a b.png"), PathBuf::from("/tmp/c")]
        );
        assert!(uri_list_paths(b"").is_empty());
    }

    #[test]
    fn malformed_escapes_stay_literal() {
        assert_eq!(percent_decode_bytes("100%"), b"100%");
        assert_eq!(percent_decode_bytes("%zz%41"), b"%zzA");
    }
}
