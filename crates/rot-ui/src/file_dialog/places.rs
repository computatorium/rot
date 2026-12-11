use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub icon: &'static str,
    pub path: PathBuf,
}

const USER_PLACES: [(&str, &str, &str); 6] = [
    ("DESKTOP", "Desktop", "user-desktop"),
    ("DOCUMENTS", "Documents", "folder-documents"),
    ("DOWNLOAD", "Downloads", "folder-download"),
    ("MUSIC", "Music", "folder-music"),
    ("PICTURES", "Pictures", "folder-pictures"),
    ("VIDEOS", "Videos", "folder-videos"),
];

pub fn user_places(home: &Path) -> Vec<Place> {
    let dirs = rot_sys::fsutil::user_dirs(home);
    USER_PLACES
        .iter()
        .filter_map(|(key, name, icon)| {
            let (_, p) = dirs.iter().find(|(k, _)| k == key)?;
            (p != home && p.is_dir()).then(|| Place {
                name: (*name).into(),
                icon,
                path: p.clone(),
            })
        })
        .collect()
}

fn places(home: &Path, media: &[PathBuf]) -> Vec<Place> {
    let mut v = vec![Place {
        name: "Home".into(),
        icon: "user-home",
        path: home.to_path_buf(),
    }];
    v.extend(user_places(home));
    v.push(Place {
        name: "File system".into(),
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
    places(home, &media_mounts())
}
