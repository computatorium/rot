use rot_base::Lru;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rot_theme::Overrides;
use serde::Deserialize;

pub const DEFAULT_THEME: &str = "Adwaita";

const CACHE_MAX: usize = 1024;
const THEMES_MAX: usize = 32;
const EXTENSIONS: [&str; 2] = ["png", "svg"];

pub fn theme_name() -> String {
    let check = |t: &toml::Table| match Overrides::deserialize(toml::Value::Table(t.clone())) {
        Ok(_) => vec![],
        Err(e) => vec![("*".to_string(), e.message().to_string())],
    };
    rot_core::config::load(Some(&check))
        .ok()
        .and_then(|c| Overrides::deserialize(toml::Value::Table(c.appearance)).ok())
        .and_then(|o| o.icon_theme)
        .unwrap_or_else(|| DEFAULT_THEME.to_string())
}

pub fn base_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let data = crate::entry::data_dirs();

    let mut it = data.into_iter();
    v.extend(it.next().map(|d| d.join("icons")));
    v.extend(rot_sys::fsutil::home().ok().map(|h| h.join(".icons")));
    v.extend(it.map(|d| d.join("icons")));
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Dir {
    name: String,
    size: i32,
    scale: i32,
    kind: Kind,
    min: i32,
    max: i32,
    threshold: i32,
}

impl Dir {
    fn matches(&self, size: i32, scale: i32) -> bool {
        if self.scale != scale {
            return false;
        }
        match self.kind {
            Kind::Fixed => self.size == size,
            Kind::Scalable => (self.min..=self.max).contains(&size),
            Kind::Threshold => {
                (self.size - self.threshold..=self.size + self.threshold).contains(&size)
            }
        }
    }

    fn distance(&self, size: i32, scale: i32) -> i32 {
        let want = size * scale;
        let (lo, hi) = match self.kind {
            Kind::Fixed => (self.size, self.size),
            Kind::Scalable => (self.min, self.max),
            Kind::Threshold => (self.size - self.threshold, self.size + self.threshold),
        };
        let (lo, hi) = (lo * self.scale, hi * self.scale);
        if want < lo {
            lo - want
        } else if want > hi {
            want - hi
        } else {
            0
        }
    }
}

fn parse_index(text: &str) -> (Vec<String>, Vec<Dir>) {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.to_string(), Vec::new()));
        } else if let Some((k, v)) = line.split_once('=')
            && let Some(s) = sections.last_mut()
        {
            s.1.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get =
        |s: &[(String, String)], k: &str| s.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let list = |v: Option<String>| -> Vec<String> {
        v.map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
    };
    let Some((_, main)) = sections.iter().find(|(n, _)| n == "Icon Theme") else {
        return (Vec::new(), Vec::new());
    };
    let inherits = list(get(main, "Inherits"));
    let mut names = list(get(main, "Directories"));
    names.extend(list(get(main, "ScaledDirectories")));
    let mut dirs = Vec::new();
    for name in names {
        let Some((_, s)) = sections.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        let num = |k: &str| get(s, k).and_then(|v| v.parse::<i32>().ok());
        let Some(size) = num("Size") else { continue };
        dirs.push(Dir {
            kind: match get(s, "Type").as_deref() {
                Some("Fixed") => Kind::Fixed,
                Some("Scalable") => Kind::Scalable,
                _ => Kind::Threshold,
            },
            scale: num("Scale").unwrap_or(1).max(1),
            min: num("MinSize").unwrap_or(size),
            max: num("MaxSize").unwrap_or(size),
            threshold: num("Threshold").unwrap_or(2),
            name,
            size,
        });
    }
    (inherits, dirs)
}

#[derive(Debug)]
struct Theme {
    roots: Vec<PathBuf>,
    inherits: Vec<String>,
    dirs: Vec<Dir>,
}

type Key = (String, u32, u32, Option<PathBuf>);

type Themed = Option<Arc<Theme>>;

pub struct Icons {
    theme: String,
    bases: Vec<PathBuf>,
    pixmaps: Vec<PathBuf>,
    themes: Mutex<Lru<(String, Vec<PathBuf>), Themed>>,
    cache: Mutex<Lru<Key, Option<PathBuf>>>,
}

impl Icons {
    pub fn new(theme: &str, bases: Vec<PathBuf>, pixmaps: Vec<PathBuf>) -> Icons {
        Icons {
            theme: theme.to_string(),
            bases,
            pixmaps,
            themes: Mutex::new(Lru::new(THEMES_MAX)),
            cache: Mutex::new(Lru::new(CACHE_MAX)),
        }
    }

    pub fn system() -> Icons {
        Icons::new(
            &theme_name(),
            base_dirs(),
            vec![PathBuf::from("/usr/share/pixmaps")],
        )
    }

    pub fn lookup(
        &self,
        name: &str,
        size: u32,
        scale: u32,
        extra: Option<&Path>,
    ) -> Option<PathBuf> {
        if name.is_empty() || name.contains('\0') {
            return None;
        }
        if name.starts_with('/') {
            return Path::new(name).is_file().then(|| PathBuf::from(name));
        }
        if name.contains('/') || name == "." || name == ".." {
            return None;
        }
        let key = (name.to_string(), size, scale, extra.map(Path::to_path_buf));
        if let Some(hit) = self
            .cache
            .lock()
            .ok()
            .and_then(|mut c| c.get(&key).cloned())
        {
            return hit;
        }
        let found = self.find(name, size.max(1) as i32, scale.max(1) as i32, extra);
        if let Ok(mut c) = self.cache.lock() {
            c.insert(key, found.clone(), 1);
        }
        found
    }

    fn find(&self, name: &str, size: i32, scale: i32, extra: Option<&Path>) -> Option<PathBuf> {
        let flat = |dirs: &[PathBuf]| {
            dirs.iter()
                .flat_map(|d| EXTENSIONS.map(|x| d.join(format!("{name}.{x}"))))
                .find(|p| p.is_file())
        };
        let extra: Vec<PathBuf> = extra.map(Path::to_path_buf).into_iter().collect();
        if let Some(p) = flat(&extra) {
            return Some(p);
        }
        let bases: Vec<PathBuf> = extra.iter().chain(&self.bases).cloned().collect();
        let mut seen: Vec<String> = Vec::new();
        let mut queue: Vec<String> = vec![self.theme.clone()];
        loop {
            while !queue.is_empty() {
                let t = queue.remove(0);
                if seen.contains(&t) {
                    continue;
                }
                seen.push(t.clone());
                let Some(theme) = self.theme(&t, &bases) else {
                    continue;
                };
                if let Some(p) = lookup_in(&theme, name, size, scale) {
                    return Some(p);
                }

                for (i, p) in theme.inherits.iter().enumerate() {
                    queue.insert(i, p.clone());
                }
            }
            if seen.iter().any(|s| s == "hicolor") {
                break;
            }
            queue.push("hicolor".into());
        }
        flat(&bases).or_else(|| flat(&self.pixmaps))
    }

    fn theme(&self, name: &str, bases: &[PathBuf]) -> Option<Arc<Theme>> {
        if name.is_empty() || name.contains(['/', '\0']) || name == "." || name == ".." {
            return None;
        }
        let key = (name.to_string(), bases.to_vec());
        if let Some(t) = self
            .themes
            .lock()
            .ok()
            .and_then(|mut m| m.get(&key).cloned())
        {
            return t;
        }
        let roots: Vec<PathBuf> = bases
            .iter()
            .map(|b| b.join(name))
            .filter(|d| d.is_dir())
            .collect();
        let t = roots
            .iter()
            .find_map(|r| rot_sys::fsutil::read_capped(&r.join("index.theme"), 1 << 20).ok())
            .map(|text| {
                let (inherits, dirs) = parse_index(&text);
                Arc::new(Theme {
                    roots: roots.clone(),
                    inherits,
                    dirs,
                })
            });
        if let Ok(mut m) = self.themes.lock() {
            m.insert(key, t.clone(), 1);
        }
        t
    }
}

fn lookup_in(theme: &Theme, name: &str, size: i32, scale: i32) -> Option<PathBuf> {
    let file = |d: &Dir| {
        theme
            .roots
            .iter()
            .flat_map(|r| EXTENSIONS.map(|x| r.join(&d.name).join(format!("{name}.{x}"))))
            .find(|p| p.is_file())
    };
    for d in theme.dirs.iter().filter(|d| d.matches(size, scale)) {
        if let Some(p) = file(d) {
            return Some(p);
        }
    }
    let mut best: Option<(i32, PathBuf)> = None;
    for d in &theme.dirs {
        let dist = d.distance(size, scale);
        if best.as_ref().is_some_and(|(b, _)| dist >= *b) {
            continue;
        }
        if let Some(p) = file(d) {
            best = Some((dist, p));
        }
    }
    best.map(|(_, p)| p)
}

pub fn lookup(name: &str, size: u32, scale: u32) -> Option<PathBuf> {
    system().lookup(name, size, scale, None)
}

pub fn mime_icon_names(mime: &str) -> Vec<String> {
    if mime == "inode/directory" {
        return vec!["folder".to_string()];
    }
    let major = mime.split('/').next().unwrap_or("application");
    let mut v = vec![mime.replace('/', "-")];
    if !matches!(major, "inode" | "x-scheme-handler") {
        v.push(format!("{major}-x-generic"));
    }
    v.push("text-x-generic".to_string());
    v
}

pub fn mime_icon(mime: &str, size: u32) -> Option<String> {
    mime_icon_names(mime)
        .into_iter()
        .find(|n| lookup(n, size, 1).is_some())
}

static SYSTEM: Mutex<Option<Arc<Icons>>> = Mutex::new(None);

pub fn system() -> Arc<Icons> {
    let Ok(mut slot) = SYSTEM.lock() else {
        return Arc::new(Icons::system());
    };
    Arc::clone(slot.get_or_insert_with(|| Arc::new(Icons::system())))
}

pub fn reload() -> bool {
    let wanted = theme_name();
    let Ok(mut slot) = SYSTEM.lock() else {
        return false;
    };
    if slot.as_ref().is_some_and(|i| i.theme == wanted) {
        return false;
    }
    *slot = Some(Arc::new(Icons::new(
        &wanted,
        base_dirs(),
        vec![PathBuf::from("/usr/share/pixmaps")],
    )));
    true
}
