use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

pub fn parse_user_dirs(text: &str, home: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once('=')?;
            let key = k.trim().strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            let v = v.trim().trim_matches('"');
            let path = match v.strip_prefix("$HOME") {
                Some("") => home.to_path_buf(),
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None if v.starts_with('/') => PathBuf::from(v),
                None => return None,
            };
            Some((key.to_string(), path))
        })
        .collect()
}

pub fn places(home: &Path, user_dirs: &[(String, PathBuf)], media: &[PathBuf]) -> Vec<Place> {
    let mut v = vec![Place {
        name: "Home".into(),
        icon: "user-home",
        path: home.to_path_buf(),
    }];
    for (key, name, icon) in [
        ("DESKTOP", "Desktop", "user-desktop"),
        ("DOCUMENTS", "Documents", "folder-documents"),
        ("DOWNLOAD", "Downloads", "folder-download"),
        ("MUSIC", "Music", "folder-music"),
        ("PICTURES", "Pictures", "folder-pictures"),
        ("VIDEOS", "Videos", "folder-videos"),
    ] {
        if let Some((_, p)) = user_dirs.iter().find(|(k, _)| k == key)
            && p != home
            && p.is_dir()
        {
            v.push(Place {
                name: name.into(),
                icon,
                path: p.clone(),
            });
        }
    }
    v.push(Place {
        name: "File System".into(),
        icon: "drive-harddisk-symbolic;drive-harddisk",
        path: PathBuf::from("/"),
    });
    for m in media {
        let name = m.file_name().map_or_else(
            || m.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        v.push(Place {
            name,
            icon: "drive-removable-media-symbolic;drive-removable-media",
            path: m.clone(),
        });
    }
    v
}

pub(super) fn media_mounts() -> Vec<PathBuf> {
    let Some(user) = std::env::var_os("USER").or_else(|| std::env::var_os("LOGNAME")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for root in ["/run/media", "/media"] {
        let Ok(rd) = std::fs::read_dir(Path::new(root).join(&user)) else {
            continue;
        };
        let mut v: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

pub(super) fn home_dir() -> PathBuf {
    rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"))
}

pub(super) fn system_places(home: &Path) -> Vec<Place> {
    let cfg = rot_sys::fsutil::xdg_config_home().unwrap_or_else(|_| home.join(".config"));
    let text =
        rot_sys::fsutil::read_capped(&cfg.join("user-dirs.dirs"), 1 << 20).unwrap_or_default();
    places(home, &parse_user_dirs(&text, home), &media_mounts())
}
