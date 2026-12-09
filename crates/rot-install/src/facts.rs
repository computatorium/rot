//! [`Facts`] from the live system: supported locales, time zones, console
//! keymaps and the platform. Read-only; never fails on a missing source
//! (the set is then empty and validation says so).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::hw::system;
use rot_sys::process::Cmd;

use crate::config::Facts;

pub const SUPPORTED_LOCALES: &str = "/usr/share/i18n/SUPPORTED";
pub const ZONEINFO: &str = "/usr/share/zoneinfo";
pub const KEYMAPS: &str = "/usr/share/kbd/keymaps";

/// Gather everything from the running system.
pub fn gather() -> Facts {
    let (_, known) = system::system_string();
    let platform = system::platform(known, &system::machine_info())
        .map(|p| p.id().to_string())
        .unwrap_or_default();
    let supported = rot_sys::fsutil::read_capped(std::path::Path::new(SUPPORTED_LOCALES), 1 << 20)
        .unwrap_or_default();
    Facts {
        platform,
        locales: parse_supported(&supported),
        charsets: parse_charsets(&supported),
        timezones: zones(Path::new(ZONEINFO)),
        keymaps: keymaps(),
    }
}

/// Locale names from glibc's `SUPPORTED` (`en_US.UTF-8 UTF-8` per line).
pub fn parse_supported(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|n| !n.contains('/') && !n.contains('\\'))
        .map(str::to_string)
        .collect()
}

/// Locale name to charset from `SUPPORTED` (`de_DE@euro ISO-8859-15`).
pub fn parse_charsets(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?.to_string(), w.next()?.to_string()))
        })
        .collect()
}

/// IANA zone names: regular files under `dir` that are TZif data, without
/// the `posix/` and `right/` copies.
pub fn zones(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(rel) = p.strip_prefix(dir) else {
                continue;
            };
            let name = rel.to_string_lossy().to_string();
            if name == "posix" || name == "right" || name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if is_tzif(&p) {
                out.insert(name);
            }
        }
    }
    out
}

fn is_tzif(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open(p)
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok()
        && &b == b"TZif"
}

/// Console keymaps: `localectl list-keymaps`, else the `.map.gz` files under
/// /usr/share/kbd/keymaps.
pub fn keymaps() -> BTreeSet<String> {
    let listed = Cmd::tool("localectl")
        .and_then(|c| {
            c.args(["list-keymaps", "--no-pager"])
                .run_checked(&CancelToken::new(), "localectl")
        })
        .map(|o| {
            o.stdout_str()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    if !listed.is_empty() {
        return listed;
    }
    let mut out = BTreeSet::new();
    let mut stack = vec![Path::new(KEYMAPS).to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Some(n) = p.file_name().and_then(|n| n.to_str())
                && let Some(base) = n.strip_suffix(".map.gz").or_else(|| n.strip_suffix(".map"))
            {
                out.insert(base.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_locales() {
        let s = parse_supported("aa_DJ.UTF-8 UTF-8\nen_US.UTF-8 UTF-8\nen_US ISO-8859-1\n#x\n");
        assert!(s.contains("en_US.UTF-8") && s.contains("en_US") && s.len() == 3);
        let c = parse_charsets("de_DE@euro ISO-8859-15\nen_US.UTF-8 UTF-8\n#x y\n");
        assert_eq!(c["de_DE@euro"], "ISO-8859-15");
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn zone_walk_skips_posix_and_non_tzif() {
        let base = std::env::temp_dir().join(format!("rot-zones-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["Europe", "posix/Europe", "right"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        rot_sys::fsutil::atomic_write(&base.join("Europe/Berlin"), b"TZif2...", 0o644).unwrap();
        rot_sys::fsutil::atomic_write(&base.join("posix/Europe/Berlin"), b"TZif2...", 0o644)
            .unwrap();
        rot_sys::fsutil::atomic_write(&base.join("UTC"), b"TZif2...", 0o644).unwrap();
        rot_sys::fsutil::atomic_write(&base.join("zone.tab"), b"# text", 0o644).unwrap();
        let z = zones(&base);
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(z.into_iter().collect::<Vec<_>>(), ["Europe/Berlin", "UTC"]);
    }
}
