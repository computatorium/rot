//! The sidebar's sources: well-known folders (`xdg-user-dirs`), mounted
//! filesystems (`/proc/self/mountinfo`) and GTK bookmarks, so bookmarks
//! are shared with GTK applications.

use std::path::{Path, PathBuf};

// ── user directories ────────────────────────────────────────────────────

/// `(label, path)` of Desktop, Documents, Downloads, Music, Pictures,
/// Videos as set in `user-dirs.dirs`, keeping only those that exist and are
/// not the home folder itself.
pub fn user_dirs(home: &Path, config_home: &Path) -> Vec<(&'static str, PathBuf)> {
    let text = std::fs::read_to_string(config_home.join("user-dirs.dirs")).unwrap_or_default();
    parse_user_dirs(&text, home)
        .into_iter()
        .filter(|(_, p)| p.is_dir())
        .collect()
}

pub const USER_DIRS: [(&str, &str); 6] = [
    ("XDG_DESKTOP_DIR", "Desktop"),
    ("XDG_DOCUMENTS_DIR", "Documents"),
    ("XDG_DOWNLOAD_DIR", "Downloads"),
    ("XDG_MUSIC_DIR", "Music"),
    ("XDG_PICTURES_DIR", "Pictures"),
    ("XDG_VIDEOS_DIR", "Videos"),
];

pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    for (var, label) in USER_DIRS {
        let Some(v) = text.lines().find_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix(var)?.trim_start().strip_prefix('=')?;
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
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let v = (u32::from(b[i + 1] - b'0') << 6)
                | (u32::from(b[i + 2] - b'0') << 3)
                | u32::from(b[i + 3] - b'0');
            out.push(v as u8);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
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
        let f: Vec<&str> = pre.split(' ').collect();
        if f.len() < 6 {
            continue;
        }
        let mut p = post.split(' ');
        let (Some(fstype), Some(source)) = (p.next(), p.next()) else {
            continue;
        };
        let (dev, root) = (f[2], unescape_octal(f[3]));
        let mp = unescape_octal(f[4]);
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
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|t| parse_mountinfo(&t, home))
        .unwrap_or_default()
}

// ── bookmarks ───────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub path: PathBuf,
    pub label: String,
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// Encode a path for a `file://` URI: unreserved characters and `/` stay.
pub fn percent_encode(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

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
        let path = PathBuf::from(percent_decode(rest));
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
    std::fs::read_to_string(bookmarks_path(config_home))
        .map(|t| parse_bookmarks(&t))
        .unwrap_or_default()
}

/// The file's text with `path` added (or removed), keeping every other
/// line (labels, foreign URIs, comments) as it was.
pub fn edit_bookmarks(text: &str, path: &Path, add: bool) -> String {
    let uri = format!("file://{}", percent_encode(&path.to_string_lossy()));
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

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTINFO: &str = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
23 22 0:21 / /proc rw,nosuid shared:12 - proc proc rw
24 22 0:22 / /sys rw,nosuid shared:2 - sysfs sysfs rw
30 22 259:1 / /boot rw,relatime shared:30 - vfat /dev/nvme0n1p1 rw
31 22 259:3 / /home rw,relatime shared:31 - ext4 /dev/nvme0n1p3 rw
40 22 0:30 / /run/user/1000 rw,nosuid - tmpfs tmpfs rw
41 22 8:17 / /run/media/me/USB\\040STICK rw,nosuid shared:41 - vfat /dev/sdb1 rw
42 22 7:0 / /snap/core/1 ro - squashfs /dev/loop0 ro
43 22 259:3 /data /srv/bind rw - ext4 /dev/nvme0n1p3 rw
44 22 0:40 / /mnt/nas rw - nfs4 server:/export rw
45 22 8:33 / /mnt/disk2 rw - ext4 /dev/sdc1 rw
46 22 8:33 / /mnt/disk2-again rw - ext4 /dev/sdc1 rw
47 22 0:41 / /tmp rw - tmpfs tmpfs rw
48 22 0:42 / /var/lib/docker/overlay2/x rw - overlay overlay rw
";

    #[test]
    fn mountinfo_keeps_real_devices_and_removable_media() {
        let m = parse_mountinfo(MOUNTINFO, Path::new("/home/me"));
        let points: Vec<_> = m
            .iter()
            .map(|m| m.mountpoint.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            points,
            [
                "/",
                "/home",
                "/mnt/disk2",
                "/mnt/nas",
                "/run/media/me/USB STICK"
            ]
        );
        assert_eq!(m[0].label, "File System");
        let usb = m.last().unwrap();
        assert_eq!(usb.label, "USB STICK");
        assert!(usb.removable);
        assert!(!m[0].removable);
    }

    #[test]
    fn the_home_mount_is_left_to_the_home_place() {
        let m = parse_mountinfo(MOUNTINFO, Path::new("/home"));
        assert!(m.iter().all(|m| m.mountpoint != Path::new("/home")));
    }

    #[test]
    fn user_dirs_follow_home_and_skip_unset_or_home() {
        let t = "\
# comment
XDG_DESKTOP_DIR=\"$HOME/Desktop\"
XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"
XDG_MUSIC_DIR=\"$HOME/\"
XDG_PICTURES_DIR=\"/data/pics\"
";
        let d = parse_user_dirs(t, Path::new("/home/me"));
        assert_eq!(
            d,
            vec![
                ("Desktop", PathBuf::from("/home/me/Desktop")),
                ("Downloads", PathBuf::from("/home/me/Downloads")),
                ("Pictures", PathBuf::from("/data/pics")),
            ]
        );
    }

    #[test]
    fn gtk_bookmarks_parse_labels_and_encoding() {
        let t = "\
file:///home/me/Projects
file:///home/me/My%20Stuff Stuff label
sftp://host/dir Remote
# note

file:///srv
";
        let b = parse_bookmarks(t);
        assert_eq!(
            b,
            vec![
                Bookmark {
                    path: "/home/me/Projects".into(),
                    label: "Projects".into()
                },
                Bookmark {
                    path: "/home/me/My Stuff".into(),
                    label: "Stuff label".into()
                },
                Bookmark {
                    path: "/srv".into(),
                    label: "srv".into()
                },
            ]
        );
    }

    #[test]
    fn editing_bookmarks_keeps_other_lines() {
        let t = "sftp://host/dir Remote\nfile:///a A\n";
        let added = edit_bookmarks(t, Path::new("/b c"), true);
        assert_eq!(
            added,
            "sftp://host/dir Remote\nfile:///a A\nfile:///b%20c b c\n"
        );
        assert_eq!(edit_bookmarks(&added, Path::new("/b c"), true), added);
        let removed = edit_bookmarks(&added, Path::new("/b c"), false);
        assert_eq!(removed, t);
        assert_eq!(edit_bookmarks("", Path::new("/x"), true), "file:///x x\n");
    }

    #[test]
    fn percent_round_trip() {
        let s = "/tmp/a b/ü#%";
        assert_eq!(percent_decode(&percent_encode(s)), s);
        assert_eq!(percent_encode("/a b"), "/a%20b");
    }
}
