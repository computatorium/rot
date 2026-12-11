use std::path::{Path, PathBuf};

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, run_tool as run};
use rot_sys::secret::Secret;

pub fn user_dirs(home: &Path, config_home: &Path) -> Vec<(&'static str, PathBuf)> {
    let text = rot_sys::fsutil::read_capped(&config_home.join("user-dirs.dirs"), 1 << 20)
        .unwrap_or_default();
    parse_user_dirs(&text, home)
        .into_iter()
        .filter(|(_, p)| p.is_dir())
        .collect()
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub mountpoint: PathBuf,
    pub source: String,
    pub fstype: String,
    pub label: String,

    pub removable: bool,
}

const REAL_FS: &[&str] = &[
    "ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk",
    "iso9660", "udf", "zfs", "bcachefs", "reiserfs", "jfs", "hfsplus",
];

const NETWORK_FS: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "sshfs",
    "fuse.sshfs",
    "fuse.rclone",
    "9p",
];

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

        let id = (dev.to_string(), root);
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let label = if mp == "/" {
            "File system".to_string()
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub path: PathBuf,
    pub label: String,
}

pub use rot_desktop::percent_decode_path;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub label: String,
    pub size: String,
    pub locked: bool,
}

fn unescape_hex(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let hex = b
            .get(i + 2..i + 4)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (c, b.get(i + 1), hex) {
            (b'\\', Some(b'x'), Some(v)) => {
                out.push(v);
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

fn pairs(line: &str) -> Vec<(&str, String)> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some((key, after)) = rest.split_once("=\"") {
        let Some((value, tail)) = after.split_once('"') else {
            break;
        };
        out.push((key.trim(), unescape_hex(value)));
        rest = tail;
    }
    out
}

pub fn parse_devices(text: &str) -> Vec<Device> {
    let rows: Vec<Vec<(&str, String)>> = text.lines().map(pairs).collect();
    let field = |f: &'_ [(&str, String)], k: &str| {
        f.iter()
            .find(|(n, _)| *n == k)
            .map_or(String::new(), |(_, v)| v.clone())
    };
    let hotplug = |name: &str| {
        rows.iter()
            .any(|f| field(f, "NAME") == name && field(f, "HOTPLUG") == "1")
    };
    let unlocked = |name: &str| {
        rows.iter()
            .any(|f| field(f, "TYPE") == "crypt" && field(f, "PKNAME") == name)
    };
    let mut out = Vec::new();
    for f in &rows {
        let get = |k: &str| field(f, k);
        let fstype = get("FSTYPE");
        let kind = get("TYPE");
        let locked = fstype == "crypto_LUKS";
        let usable = !fstype.is_empty()
            && !["swap", "LVM2_member", "linux_raid_member"].contains(&fstype.as_str());
        let removable = match kind.as_str() {
            "part" | "disk" | "rom" => get("HOTPLUG") == "1" && !(locked && unlocked(&get("NAME"))),
            "crypt" => hotplug(&get("PKNAME")),
            _ => false,
        };
        if get("MOUNTPOINT").is_empty() && removable && usable {
            let path = get("PATH");
            let label = match get("LABEL") {
                l if l.is_empty() => path.rsplit('/').next().unwrap_or("").to_string(),
                l => l,
            };
            out.push(Device {
                path,
                label,
                size: get("SIZE"),
                locked,
            });
        }
    }
    out
}

pub fn list_devices() -> Vec<Device> {
    run(
        "lsblk",
        &[
            "-P",
            "-n",
            "-o",
            "NAME,PKNAME,PATH,LABEL,FSTYPE,MOUNTPOINT,HOTPLUG,TYPE,SIZE",
        ],
    )
    .map(|t| parse_devices(&t))
    .unwrap_or_default()
}

pub fn mount_device(path: &str) -> Result<PathBuf, String> {
    let out = run("udisksctl", &["mount", "-b", path])
        .map_err(|e| format!("{e} Install udisks2 to mount drives."))?;
    out.rsplit_once(" at ")
        .map(|(_, p)| PathBuf::from(p.trim().trim_end_matches('.')))
        .ok_or_else(|| format!("{path} was mounted but its location is unknown."))
}

pub fn unlock_and_mount(path: &str, passphrase: &Secret) -> Result<PathBuf, String> {
    let cmd = Cmd::tool("udisksctl")
        .map_err(|e| format!("{e:#} Install udisks2 to unlock drives."))?
        .args(["unlock", "-b", path, "--key-file", "/dev/stdin"])
        .env("LC_ALL", "C")
        .stdin_secret(passphrase.clone());
    let done = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("{e:#}"))?;
    if !done.success() {
        return Err(done.describe_failure("udisksctl unlock"));
    }
    let out = done.stdout_str();
    let clear = out
        .rsplit_once(" as ")
        .map(|(_, p)| p.trim().trim_end_matches('.').to_string())
        .ok_or_else(|| format!("{path} was unlocked but its new device is unknown."))?;
    mount_device(&clear)
}

pub fn unmount(m: &Mount) -> Result<String, String> {
    if m.fstype == "gvfs" || m.fstype.starts_with("fuse.") || m.fstype == "cifs" {
        crate::connect::disconnect(m)?;
        return Ok(format!("{} was disconnected.", m.label));
    }
    let mountpoint = m.mountpoint.to_string_lossy();
    run("udisksctl", &["unmount", "-b", &m.source])
        .or_else(|first| run("umount", &[&mountpoint]).map_err(|_| first))?;
    if m.removable {
        let mut device = m.source.clone();
        if let Ok(info) = run("lsblk", &["-dnro", "TYPE,PKNAME", &device])
            && let Some(("crypt", parent)) = info.trim().split_once(' ')
        {
            device = format!("/dev/{parent}");
            let _ = run("udisksctl", &["lock", "-b", &device]);
        }
        if let Ok(disk) = run("lsblk", &["-dnro", "PKNAME", &device])
            && !disk.trim().is_empty()
        {
            let _ = run(
                "udisksctl",
                &["power-off", "-b", &format!("/dev/{}", disk.trim())],
            );
        }
    }
    Ok(format!("{} can be removed.", m.label))
}
