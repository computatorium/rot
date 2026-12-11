use rot_base::Lru;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::entry::{Entry, current_desktops, data_dirs, load_id};

const DESCRIBED_MAX: usize = 2048;

pub const DIRECTORY: &str = "inode/directory";
pub const OCTET: &str = "application/octet-stream";
pub const TEXT: &str = "text/plain";

pub struct MimeDb {
    literal: HashMap<String, (u32, Arc<str>)>,

    suffix: HashMap<String, (u32, Arc<str>)>,

    parents: HashMap<String, Vec<String>>,

    aliases: HashMap<String, String>,
    dirs: Vec<PathBuf>,
    described: Mutex<Lru<Arc<str>, Arc<str>>>,
    folder: Arc<str>,
    octet: Arc<str>,
}

impl MimeDb {
    pub fn load_system() -> MimeDb {
        MimeDb::load(&data_dirs())
    }

    pub fn load(dirs: &[PathBuf]) -> MimeDb {
        let mut db = MimeDb::empty(dirs.to_vec());
        let read = |d: &PathBuf, f: &str| {
            rot_sys::fsutil::read_capped(&d.join("mime").join(f), 1 << 20).ok()
        };
        for d in dirs {
            if let Some(t) = read(d, "globs2") {
                db.add_globs(&t);
            }
            for (a, b) in read(d, "subclasses").iter().flat_map(|t| pairs(t)) {
                let v = db.parents.entry(a).or_default();
                if !v.contains(&b) {
                    v.push(b);
                }
            }
            for (a, b) in read(d, "aliases").iter().flat_map(|t| pairs(t)) {
                db.aliases.entry(a).or_insert(b);
            }
        }
        db
    }

    pub fn from_globs(text: &str) -> MimeDb {
        let mut db = MimeDb::empty(Vec::new());
        db.add_globs(text);
        db
    }

    fn empty(dirs: Vec<PathBuf>) -> MimeDb {
        MimeDb {
            literal: HashMap::new(),
            suffix: HashMap::new(),
            parents: HashMap::new(),
            aliases: HashMap::new(),
            dirs,
            described: Mutex::new(Lru::new(DESCRIBED_MAX)),
            folder: Arc::from(DIRECTORY),
            octet: Arc::from(OCTET),
        }
    }

    fn intern(&self, t: &str) -> Arc<str> {
        match t {
            DIRECTORY => self.folder.clone(),
            OCTET => self.octet.clone(),
            _ => self
                .literal
                .values()
                .chain(self.suffix.values())
                .find(|(_, m)| &**m == t)
                .map_or_else(|| Arc::from(t), |(_, m)| m.clone()),
        }
    }

    fn add_globs(&mut self, text: &str) {
        let mut interned: HashMap<String, Arc<str>> = HashMap::new();
        for line in text.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let mut f = line.split(':');
            let (Some(w), Some(mime), Some(glob)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            let Ok(weight) = w.parse::<u32>() else {
                continue;
            };
            let glob = glob.to_lowercase();
            let table = if let Some(rest) = glob.strip_prefix('*') {
                if rest.contains(['*', '?', '[']) || rest.is_empty() {
                    continue;
                }
                (&mut self.suffix, rest.to_string())
            } else if glob.contains(['*', '?', '[']) {
                continue;
            } else {
                (&mut self.literal, glob)
            };
            let m = interned
                .entry(mime.to_string())
                .or_insert_with(|| Arc::from(mime))
                .clone();
            let slot = table.0.entry(table.1).or_insert((0, m.clone()));
            if weight > slot.0 || (slot.0 == 0 && &*slot.1 != mime) {
                *slot = (weight, m);
            }
        }
    }

    pub fn guess(&self, name: &str) -> Option<Arc<str>> {
        let l = name.to_lowercase();
        if let Some((_, m)) = self.literal.get(&l) {
            return Some(m.clone());
        }

        for (i, _) in l.match_indices('.') {
            if let Some((_, m)) = self.suffix.get(&l[i..]) {
                return Some(m.clone());
            }
        }
        None
    }

    pub fn type_of(&self, name: &str, is_dir: bool) -> Arc<str> {
        if is_dir {
            return self.folder.clone();
        }
        self.guess(name).unwrap_or_else(|| self.octet.clone())
    }

    pub fn type_of_path(&self, path: &Path, is_dir: bool) -> Arc<str> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let t = self.type_of(&name, is_dir);
        if *t != *OCTET {
            return t;
        }
        let mut buf = [0u8; 1024];
        let n = sniff(path, &mut buf);
        let head = buf.get(..n).unwrap_or_default();
        if !head.is_empty() && !head.contains(&0) && std::str::from_utf8(head).is_ok() {
            return self.intern(TEXT);
        }
        t
    }

    pub fn describe(&self, mime: &Arc<str>) -> Arc<str> {
        if &**mime == DIRECTORY {
            return Arc::from("Folder");
        }
        if let Ok(mut c) = self.described.lock()
            && let Some(d) = c.get(mime)
        {
            return d.clone();
        }
        let text = self.dirs.iter().find_map(|d| {
            rot_sys::fsutil::read_capped(&d.join("mime").join(format!("{mime}.xml")), 1 << 20).ok()
        });
        let d: Arc<str> = text
            .and_then(|t| comment(&t))
            .map_or_else(|| mime.clone(), |c| Arc::from(c.as_str()));
        if let Ok(mut c) = self.described.lock() {
            c.insert(mime.clone(), d.clone(), 1);
        }
        d
    }

    pub fn system() -> &'static MimeDb {
        static DB: std::sync::OnceLock<MimeDb> = std::sync::OnceLock::new();
        DB.get_or_init(MimeDb::load_system)
    }

    pub fn name_is_a(&self, name: &str, want: &str) -> bool {
        let Some(have) = self.guess(name) else {
            return false;
        };
        match want.strip_suffix("/*") {
            Some(group) => have
                .split_once('/')
                .is_some_and(|(g, _)| g.eq_ignore_ascii_case(group)),
            None => {
                let want = self.canonical(want);
                self.lineage(&have).iter().any(|m| m == want)
            }
        }
    }

    pub fn canonical<'a>(&'a self, mime: &'a str) -> &'a str {
        self.aliases.get(mime).map_or(mime, String::as_str)
    }

    pub fn lineage(&self, mime: &str) -> Vec<String> {
        let mut out = vec![self.canonical(mime).to_string()];
        let mut i = 0;
        while let Some(cur) = out.get(i).cloned() {
            for p in self.parents.get(&cur).into_iter().flatten() {
                let p = self.canonical(p).to_string();
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            i += 1;
        }
        let first = out.first().cloned().unwrap_or_default();
        if first.starts_with("text/") && !out.iter().any(|t| t == TEXT) {
            out.push(TEXT.into());
        }
        let contents = !first.starts_with("inode/") && !first.starts_with("x-scheme-handler/");
        if contents && !out.iter().any(|t| t == OCTET) {
            out.push(OCTET.into());
        }
        out
    }
}

fn pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (a, b) = l.trim().split_once(' ')?;
            Some((a.to_string(), b.trim().to_string()))
        })
        .collect()
}

fn sniff(path: &Path, buf: &mut [u8]) -> usize {
    let Ok(real) = std::fs::canonicalize(path) else {
        return 0;
    };
    let Ok(mut f) = rot_sys::fsutil::open_probe(&real) else {
        return 0;
    };
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return 0;
    }
    f.read(buf).unwrap_or(0)
}

fn comment(xml: &str) -> Option<String> {
    let start = xml.find("<comment>")? + "<comment>".len();
    let end = start + xml[start..].find("</comment>")?;
    let t = xml[start..end].trim();
    (!t.is_empty()).then(|| {
        t.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct List {
    default: HashMap<String, Vec<String>>,
    added: HashMap<String, Vec<String>>,
    removed: HashMap<String, Vec<String>>,
}

fn parse_list(text: &str) -> List {
    let mut l = List::default();
    let mut group: Option<&mut HashMap<String, Vec<String>>> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(g) = line.strip_prefix('[').and_then(|g| g.strip_suffix(']')) {
            group = match g {
                "Default Applications" => Some(&mut l.default),
                "Added Associations" => Some(&mut l.added),
                "Removed Associations" => Some(&mut l.removed),
                _ => None,
            };
            continue;
        }
        let (Some(table), Some((k, v))) = (group.as_deref_mut(), line.split_once('=')) else {
            continue;
        };
        let ids = v
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        table.entry(k.trim().to_string()).or_default().extend(ids);
    }
    l
}

pub fn user_list() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("mimeapps.list"))
}

pub fn list_files() -> Vec<PathBuf> {
    let desktops: Vec<String> = current_desktops()
        .iter()
        .map(|d| d.to_lowercase())
        .collect();
    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.extend(rot_sys::fsutil::xdg_config_home().ok());
    dirs.extend(rot_sys::fsutil::xdg_config_dirs());
    dirs.extend(data_dirs().into_iter().map(|d| d.join("applications")));
    let mut out = Vec::new();
    for d in dirs {
        for desk in &desktops {
            out.push(d.join(format!("{desk}-mimeapps.list")));
        }
        out.push(d.join("mimeapps.list"));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Associations {
    lists: Vec<List>,
}

impl Associations {
    pub fn load() -> Associations {
        let texts: Vec<String> = list_files()
            .iter()
            .filter_map(|p| rot_sys::fsutil::read_capped(p, 1 << 20).ok())
            .collect();
        Associations::from_texts(&texts)
    }

    pub fn from_texts(texts: &[impl AsRef<str>]) -> Associations {
        Associations {
            lists: texts.iter().map(|t| parse_list(t.as_ref())).collect(),
        }
    }

    pub fn default_id(&self, mime: &str, installed: &dyn Fn(&str) -> bool) -> Option<String> {
        self.lists
            .iter()
            .flat_map(|l| l.default.get(mime).into_iter().flatten())
            .find(|id| installed(id))
            .cloned()
    }

    fn associations(&self, mime: &str) -> (Vec<String>, Vec<String>) {
        let (mut added, mut removed) = (Vec::<String>::new(), Vec::<String>::new());
        for l in &self.lists {
            for id in l.added.get(mime).into_iter().flatten() {
                if !removed.contains(id) && !added.contains(id) {
                    added.push(id.clone());
                }
            }
            removed.extend(l.removed.get(mime).into_iter().flatten().cloned());
        }
        (added, removed)
    }
}

fn declares(e: &Entry, mime: &str) -> bool {
    let major = mime.split('/').next().unwrap_or("");
    e.mime_types.iter().any(|m| {
        m == mime || m.strip_suffix("/*").is_some_and(|mj| mj == major) || m == "*/*" || m == "*"
    })
}

fn associated<'a>(assoc: &Associations, apps: &'a [Entry], mime: &str) -> Vec<&'a Entry> {
    let (added, removed) = assoc.associations(mime);
    let mut out: Vec<&Entry> = added
        .iter()
        .filter_map(|id| apps.iter().find(|e| &e.id == id))
        .collect();
    let mut declared: Vec<&Entry> = apps
        .iter()
        .filter(|e| declares(e, mime) && !removed.contains(&e.id))
        .collect();
    declared.sort_by_cached_key(|e| (e.name.to_lowercase(), e.id.clone()));
    for e in declared {
        if !out.iter().any(|o| o.id == e.id) {
            out.push(e);
        }
    }
    out
}

pub fn default_app(db: &MimeDb, assoc: &Associations, apps: &[Entry], mime: &str) -> Option<Entry> {
    let find = |id: &str| {
        apps.iter()
            .find(|e| e.id == id)
            .cloned()
            .or_else(|| load_id(id))
    };
    let installed = |id: &str| apps.iter().any(|e| e.id == id) || load_id(id).is_some();
    for t in db.lineage(mime) {
        if let Some(id) = assoc.default_id(&t, &installed) {
            return find(&id);
        }
        if let Some(e) = associated(assoc, apps, &t).first() {
            return Some((*e).clone());
        }
    }
    None
}

pub fn candidates<'a>(
    db: &MimeDb,
    assoc: &Associations,
    apps: &'a [Entry],
    mime: &str,
) -> Vec<&'a Entry> {
    let mut out: Vec<&Entry> = Vec::new();
    for t in db.lineage(mime) {
        for e in associated(assoc, apps, &t) {
            if !out.iter().any(|o| o.id == e.id) {
                out.push(e);
            }
        }
    }
    out
}

fn with_default(text: &str, id: &str, mimes: &[&str]) -> String {
    const GROUPS: [&str; 3] = [
        "Default Applications",
        "Added Associations",
        "Removed Associations",
    ];

    let mut groups: Vec<(Option<String>, Vec<String>)> = vec![(None, Vec::new())];
    for line in text.lines() {
        let t = line.trim();
        if let Some(g) = t.strip_prefix('[').and_then(|g| g.strip_suffix(']')) {
            groups.push((Some(g.to_string()), Vec::new()));
        } else if let Some(last) = groups.last_mut() {
            last.1.push(line.to_string());
        }
    }
    for g in GROUPS {
        if !groups.iter().any(|(n, _)| n.as_deref() == Some(g)) && g != "Removed Associations" {
            groups.push((Some(g.to_string()), Vec::new()));
        }
    }
    let key_of = |l: &str| l.split_once('=').map(|(k, _)| k.trim().to_string());
    for (name, lines) in &mut groups {
        let Some(name) = name.as_deref() else {
            continue;
        };
        for m in mimes {
            let pos = lines.iter().position(|l| key_of(l).as_deref() == Some(m));
            let mut ids: Vec<String> = pos
                .map(|i| {
                    lines
                        .get(i)
                        .and_then(|l| l.split_once('='))
                        .map(|(_, v)| v)
                        .unwrap_or("")
                        .split(';')
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != id)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            match name {
                "Default Applications" => ids = vec![id.to_string()],
                "Added Associations" => ids.insert(0, id.to_string()),
                "Removed Associations" => {}
                _ => continue,
            }
            let line = format!("{m}={};", ids.join(";"));
            match (pos, ids.is_empty()) {
                (Some(i), true) => {
                    lines.remove(i);
                }
                (Some(i), false) => {
                    if let Some(l) = lines.get_mut(i) {
                        *l = line;
                    }
                }
                (None, false) => {
                    let at = lines
                        .iter()
                        .rposition(|l| !l.trim().is_empty())
                        .map_or(0, |i| i + 1);
                    lines.insert(at, line);
                }
                (None, true) => {}
            }
        }
    }
    let mut out = String::new();
    for (i, (name, lines)) in groups.into_iter().enumerate() {
        if let Some(n) = name {
            if i > 1 && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(&format!("[{n}]\n"));
        }
        for l in lines {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

pub fn set_default(id: &str, mimes: &[&str]) -> Result<()> {
    if id.is_empty() || id.contains(['/', ';', '\n', '=']) || !id.ends_with(".desktop") {
        anyhow::bail!("{id:?} is not a desktop file id such as \"org.example.App.desktop\"");
    }
    let file = user_list()?;
    let text = rot_sys::fsutil::read_opt(&file)?.unwrap_or_default();
    rot_sys::fsutil::atomic_write(&file, with_default(&text, id, mimes).as_bytes(), 0o644)
        .with_context(|| format!("cannot save the default application in {}", file.display()))
}
