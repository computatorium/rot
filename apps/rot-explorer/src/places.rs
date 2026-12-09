//! The sidebar's sources: well-known folders (`xdg-user-dirs`), mounted
//! filesystems (`/proc/self/mountinfo`) and GTK bookmarks, so bookmarks
//! are shared with GTK applications.

use std::path::{Path, PathBuf};

// ── user directories ────────────────────────────────────────────────────

/// `(label, path)` of Desktop, Documents, Downloads, Music, Pictures,
/// Videos as set in `user-dirs.dirs`, keeping only those that exist and are
/// not the home folder itself.
pub fn user_dirs(home: &Path, config_home: &Path) -> Vec<(&'static str, PathBuf)> {
    let text = rot_sys::fsutil::read_capped(&config_home.join("user-dirs.dirs"), 1 << 20)
        .unwrap_or_default();
    parse_user_dirs(&text, home)
        .into_iter()
        .filter(|(_, p)| p.is_dir())
        .collect()
}

/// `user-dirs.dirs` keys (`XDG_<key>_DIR`) and the label of each folder.
pub const USER_DIRS: [(&str, &str); 6] = [
    ("DESKTOP", "Desktop"),
    ("DOCUMENTS", "Documents"),
    ("DOWNLOAD", "Downloads"),
    ("MUSIC", "Music"),
    ("PICTURES", "Pictures"),
    ("VIDEOS", "Videos"),
];

pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    for (key, label) in USER_DIRS {
        let var = format!("XDG_{key}_DIR");
        let Some(v) = text.lines().find_map(|l| {
            let l = l.trim();
            let rest = l
                .strip_prefix(var.as_str())?
                .trim_start()
                .strip_prefix('=')?;
            Some(rest.trim().trim_matches('"').to_string())
        }) else {
            continue;
        };
        let p = match v.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(&v),
        };
        if p.is_absolute() && p != home {
            out.push((label, p));
        }
    }
    out
}

// ── mounted filesystems ─────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub mountpoint: PathBuf,
    pub source: String,
    pub fstype: String,
    pub label: String,
    /// Under the usual removable-media mount directories.
    pub removable: bool,
}

const REAL_FS: &[&str] = &[
    "ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk",
    "iso9660", "udf", "zfs", "bcachefs", "reiserfs", "jfs", "hfsplus",
];

const NETWORK_FS: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "sshfs", "fuse.sshfs", "9p"];

/// Mount points that belong to the system, not to the user's files.
const SYSTEM_PREFIXES: &[&str] = &[
    "/boot",
    "/efi",
    "/var",
    "/snap",
    "/sys",
    "/proc",
    "/dev",
    "/usr",
    "/etc",
    "/opt",
    "/srv",
    "/.snapshots",
    "/tmp",
];

fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        match b.get(i..i + 4) {
            Some(&[b'\\', d1 @ b'0'..=b'7', d2 @ b'0'..=b'7', d3 @ b'0'..=b'7']) => {
                let v = (u32::from(d1 - b'0') << 6)
                    | (u32::from(d2 - b'0') << 3)
                    | u32::from(d3 - b'0');
                out.push(v as u8);
                i += 4;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mounts worth showing: real block devices and network filesystems
/// at user-visible places plus anything under the removable-media
/// directories; system mounts, loop devices, pseudo filesystems and bind
/// mounts of the same device tree are left out. The root filesystem comes
/// first as "File System".
pub fn parse_mountinfo(text: &str, home: &Path) -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let Some((pre, post)) = line.split_once(" - ") else {
            continue;
        };
        let fields: Vec<&str> = pre.split(' ').collect();
        let [_, _, dev, root, mount_point, _, ..] = fields.as_slice() else {
            continue;
        };
        let mut p = post.split(' ');
        let (Some(fstype), Some(source)) = (p.next(), p.next()) else {
            continue;
        };
        let root = unescape_octal(root);
        let mp = unescape_octal(mount_point);
        let mountpoint = PathBuf::from(&mp);
        let removable = ["/run/media/", "/media/", "/mnt/"]
            .iter()
            .any(|d| mp.starts_with(d));
        let block = source.starts_with("/dev/")
            && !source.starts_with("/dev/loop")
            && !source.starts_with("/dev/ram")
            && !source.starts_with("/dev/zram")
            && REAL_FS.contains(&fstype);
        let network = NETWORK_FS.contains(&fstype);
        if !(block || network || (removable && !fstype.starts_with("fuse.") && fstype != "tmpfs")) {
            continue;
        }
        if mountpoint == home {
            continue;
        }
        if mp != "/"
            && !removable
            && SYSTEM_PREFIXES
                .iter()
                .any(|s| mp == *s || mp.starts_with(&format!("{s}/")))
        {
            continue;
        }
        // Several mounts of one device tree (btrfs subvolumes, bind
        // mounts): the first mount point listed stands for it.
        let id = (dev.to_string(), root);
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let label = if mp == "/" {
            "File System".to_string()
        } else {
            Path::new(&mp)
                .file_name()
                .map_or_else(|| mp.clone(), |n| n.to_string_lossy().into_owned())
        };
        out.push(Mount {
            mountpoint,
            source: source.to_string(),
            fstype: fstype.to_string(),
            label,
            removable,
        });
    }
    out.sort_by_key(|m| (m.mountpoint != Path::new("/"), m.mountpoint.clone()));
    out
}

pub fn read_mounts(home: &Path) -> Vec<Mount> {
    rot_sys::fsutil::read_capped(std::path::Path::new("/proc/self/mountinfo"), 1 << 20)
        .map(|t| parse_mountinfo(&t, home))
        .unwrap_or_default()
}

// ── bookmarks ───────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub path: PathBuf,
    pub label: String,
}

pub use rot_desktop::percent_decode_path;

/// `~/.config/gtk-3.0/bookmarks`: one `file:///path [label]` per line.
/// Other URI schemes (sftp, smb…) are not handled by Explorer and are
/// skipped.
pub fn parse_bookmarks(text: &str) -> Vec<Bookmark> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (uri, label) = match line.split_once(' ') {
            Some((u, l)) => (u, Some(l.trim())),
            None => (line, None),
        };
        let Some(rest) = uri.strip_prefix("file://") else {
            continue;
        };
        let path = percent_decode_path(rest);
        if !path.is_absolute() {
            continue;
        }
        let label = label.filter(|l| !l.is_empty()).map_or_else(
            || {
                path.file_name()
                    .map_or_else(|| "/".to_string(), |n| n.to_string_lossy().into_owned())
            },
            str::to_string,
        );
        out.push(Bookmark { path, label });
    }
    out
}

pub fn bookmarks_path(config_home: &Path) -> PathBuf {
    config_home.join("gtk-3.0/bookmarks")
}

pub fn read_bookmarks(config_home: &Path) -> Vec<Bookmark> {
    rot_sys::fsutil::read_capped(&bookmarks_path(config_home), 1 << 20)
        .map(|t| parse_bookmarks(&t))
        .unwrap_or_default()
}

/// The file's text with `path` added (or removed), keeping every other
/// line (labels, foreign URIs, comments) as it was.
pub fn edit_bookmarks(text: &str, path: &Path, add: bool) -> String {
    let uri = rot_desktop::file_uri(path);
    let mut lines: Vec<&str> = text.lines().collect();
    let is_it = |l: &&str| l.split(' ').next() == Some(uri.as_str());
    if add {
        if !lines.iter().any(is_it) {
            let line = format!("{uri} {}", label_of(path));
            let mut s = lines.join("\n");
            if !s.is_empty() {
                s.push('\n');
            }
            s.push_str(&line);
            s.push('\n');
            return s;
        }
    } else {
        lines.retain(|l| !is_it(l));
    }
    let mut s = lines.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn label_of(p: &Path) -> String {
    p.file_name()
        .map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
}

pub fn write_bookmarks(config_home: &Path, text: &str) -> anyhow::Result<()> {
    rot_sys::fsutil::atomic_write(&bookmarks_path(config_home), text.as_bytes(), 0o644)
}

