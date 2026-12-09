//! File types and the applications that open them.
//!
//! - [`MimeDb`]: shared-mime-info `globs2` (names to types), `subclasses`
//!   and `aliases` (type inheritance) and the `<type>.xml` comments
//!   (descriptions). Content sniffing is limited to a text/binary check
//!   and only for single files (never while listing).
//! - [`Associations`]: the `mimeapps.list` files of the XDG MIME
//!   Applications Associations specification, read and written directly
//!   (no `xdg-mime`).
//! - [`default_app`], [`candidates`], [`set_default`]: what opens a type,
//!   what could, and choosing.
//!
//! Spec: <https://specifications.freedesktop.org/mime-apps-spec/latest/>

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::entry::{Entry, current_desktops, data_dirs, load_id};

pub const DIRECTORY: &str = "inode/directory";
pub const OCTET: &str = "application/octet-stream";
pub const TEXT: &str = "text/plain";

pub struct MimeDb {
    /// Whole-name globs (`Makefile`), lower-cased.
    literal: HashMap<String, (u32, Arc<str>)>,
    /// `*.ext` globs by the text after `*` (`.tar.gz`), lower-cased.
    suffix: HashMap<String, (u32, Arc<str>)>,
    /// Type → its direct parents (`subclasses`).
    parents: HashMap<String, Vec<String>>,
    /// Alias → canonical type (`aliases`).
    aliases: HashMap<String, String>,
    dirs: Vec<PathBuf>,
    described: Mutex<HashMap<Arc<str>, Arc<str>>>,
    folder: Arc<str>,
    octet: Arc<str>,
}

impl MimeDb {
    /// Read every `<dir>/mime/{globs2,subclasses,aliases}` of
    /// [`data_dirs`]; earlier directories win on equal weight.
    pub fn load_system() -> MimeDb {
        MimeDb::load(&data_dirs())
    }

    /// [`MimeDb::load_system`] over explicit data directories.
    pub fn load(dirs: &[PathBuf]) -> MimeDb {
        let mut db = MimeDb::empty(dirs.to_vec());
        let read = |d: &PathBuf, f: &str| std::fs::read_to_string(d.join("mime").join(f)).ok();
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

    /// A database from `globs2` text alone (tests).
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
            described: Mutex::new(HashMap::new()),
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

    /// The type a file name suggests, if any glob matches.
    pub fn guess(&self, name: &str) -> Option<Arc<str>> {
        let l = name.to_lowercase();
        if let Some((_, m)) = self.literal.get(&l) {
            return Some(m.clone());
        }
        // Longest suffix first: "a.tar.gz" tries ".tar.gz", then ".gz".
        for (i, _) in l.match_indices('.') {
            if let Some((_, m)) = self.suffix.get(&l[i..]) {
                return Some(m.clone());
            }
        }
        None
    }

    /// Type of a listed entry: folders, name globs, else unknown.
    pub fn type_of(&self, name: &str, is_dir: bool) -> Arc<str> {
        if is_dir {
            return self.folder.clone();
        }
        self.guess(name).unwrap_or_else(|| self.octet.clone())
    }

    /// Type of one file, looking at the first bytes when the name says
    /// nothing: text without NUL bytes is `text/plain`.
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

    /// "PNG image" for `image/png`, from the shared-mime-info comment; the
    /// type itself when there is none.
    pub fn describe(&self, mime: &Arc<str>) -> Arc<str> {
        if &**mime == DIRECTORY {
            return Arc::from("Folder");
        }
        if let Ok(c) = self.described.lock()
            && let Some(d) = c.get(mime)
        {
            return d.clone();
        }
        let text = self
            .dirs
            .iter()
            .find_map(|d| std::fs::read_to_string(d.join("mime").join(format!("{mime}.xml"))).ok());
        let d: Arc<str> = text
            .and_then(|t| comment(&t))
            .map_or_else(|| mime.clone(), |c| Arc::from(c.as_str()));
        if let Ok(mut c) = self.described.lock() {
            c.insert(mime.clone(), d.clone());
        }
        d
    }

    /// The canonical name of `mime` (aliases resolved).
    pub fn canonical<'a>(&'a self, mime: &'a str) -> &'a str {
        self.aliases.get(mime).map_or(mime, String::as_str)
    }

    /// `mime` (canonical) and every type it inherits from, nearest first:
    /// `subclasses`, then `text/plain` for `text/*`, then
    /// `application/octet-stream` for file contents (not `inode/*` or
    /// `x-scheme-handler/*`).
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

/// Two-column lines (`a b`), comments skipped.
fn pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (a, b) = l.trim().split_once(' ')?;
            Some((a.to_string(), b.trim().to_string()))
        })
        .collect()
}

/// Read the first bytes of a regular file. Anything else (a FIFO, a device,
/// a socket) is never read: opening a FIFO would block, and a device can
/// have side effects. The file is opened without blocking and without
/// following a link (a link is resolved first), and the opened handle, not
/// the path, is checked to be a regular file.
fn sniff(path: &Path, buf: &mut [u8]) -> usize {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(real) = std::fs::canonicalize(path) else {
        return 0;
    };
    let Ok(mut f) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(real)
    else {
        return 0;
    };
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return 0;
    }
    f.read(buf).unwrap_or(0)
}

/// The untranslated `<comment>` of a shared-mime-info type file.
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

// ── mimeapps.list ───────────────────────────────────────────────────────

/// One `mimeapps.list`: type → desktop file ids, per group.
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

/// The user's `mimeapps.list`, where [`set_default`] writes.
pub fn user_list() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("mimeapps.list"))
}

/// Every `mimeapps.list` in precedence order (spec, "File name and
/// location"): `$desktop-mimeapps.list` then `mimeapps.list` in
/// `$XDG_CONFIG_HOME`, `$XDG_CONFIG_DIRS`, then (deprecated)
/// `applications/` of `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`.
pub fn list_files() -> Vec<PathBuf> {
    let desktops: Vec<String> = current_desktops()
        .iter()
        .map(|d| d.to_lowercase())
        .collect();
    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.extend(rot_sys::fsutil::xdg_config_home().ok());
    let config_dirs = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    dirs.extend(
        config_dirs
            .split(':')
            .filter(|d| d.starts_with('/'))
            .map(PathBuf::from),
    );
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

/// The parsed `mimeapps.list` files, highest precedence first.
#[derive(Clone, Debug, Default)]
pub struct Associations {
    lists: Vec<List>,
}

impl Associations {
    /// Read [`list_files`]; missing or unreadable files count as empty.
    pub fn load() -> Associations {
        let texts: Vec<String> = list_files()
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .collect();
        Associations::from_texts(&texts)
    }

    /// From file contents, highest precedence first.
    pub fn from_texts(texts: &[impl AsRef<str>]) -> Associations {
        Associations {
            lists: texts.iter().map(|t| parse_list(t.as_ref())).collect(),
        }
    }

    /// The configured default for exactly `mime`: the first installed id
    /// of the first file that names one.
    pub fn default_id(&self, mime: &str, installed: &dyn Fn(&str) -> bool) -> Option<String> {
        self.lists
            .iter()
            .flat_map(|l| l.default.get(mime).into_iter().flatten())
            .find(|id| installed(id))
            .cloned()
    }

    /// Added associations for `mime`, in precedence order, and the ids
    /// removed for it (which also hide the desktop entries' own claims).
    /// A removal hides additions from its own and lower-precedence files.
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

/// Does `e` declare `mime` (exactly, or as `major/*`)?
fn declares(e: &Entry, mime: &str) -> bool {
    let major = mime.split('/').next().unwrap_or("");
    e.mime_types.iter().any(|m| {
        m == mime || m.strip_suffix("/*").is_some_and(|mj| mj == major) || m == "*/*" || m == "*"
    })
}

/// Applications for exactly `mime`: added associations, then the entries
/// declaring it by name, minus removed associations.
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

/// The application that opens `mime`: per type of its [`MimeDb::lineage`]
/// (the type, then what it inherits from), the configured default, else
/// the most preferred associated application. `apps` are the menu
/// entries ([`crate::load_apps`]); a default hidden from menus
/// (`NoDisplay`) is read on demand.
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

/// Applications that can open `mime`, best first: for each type of its
/// lineage the associated applications (added, then declaring it by
/// name), without repeats. The "Open with" list; every application
/// (`apps`) is the "Open with other…" list.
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

/// `text` (a `mimeapps.list`) with `id` as the default for every type in
/// `mimes`, first among the added associations and no longer removed.
/// Other lines are kept as they are.
fn with_default(text: &str, id: &str, mimes: &[&str]) -> String {
    const GROUPS: [&str; 3] = [
        "Default Applications",
        "Added Associations",
        "Removed Associations",
    ];
    // (group name, lines) with a nameless head for lines before any group.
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
                    // Before trailing blank lines, so groups stay apart.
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
            // A blank line between groups (not after the head comments).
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

/// Make desktop file `id` the default application for every type in
/// `mimes`, in the user's `mimeapps.list` (written atomically).
pub fn set_default(id: &str, mimes: &[&str]) -> Result<()> {
    if id.is_empty() || id.contains(['/', ';', '\n', '=']) || !id.ends_with(".desktop") {
        anyhow::bail!("{id:?} is not a desktop file id such as \"org.example.App.desktop\"");
    }
    let file = user_list()?;
    let text = rot_sys::fsutil::read_opt(&file)?.unwrap_or_default();
    rot_sys::fsutil::atomic_write(&file, with_default(&text, id, mimes).as_bytes(), 0o644)
        .with_context(|| format!("cannot save the default application in {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing_never_blocks_on_a_fifo_and_reads_regular_files() {
        let dir = std::env::temp_dir().join(format!("rot-mime-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("pipe");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let mut buf = [0u8; 16];
        assert_eq!(sniff(&fifo, &mut buf), 0);
        let db = MimeDb::from_globs("");
        assert_eq!(&*db.type_of_path(&fifo, false), OCTET);
        let f = dir.join("plain");
        std::fs::write(&f, "hello").unwrap();
        assert_eq!(sniff(&f, &mut buf), 5);
        let l = dir.join("link");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        assert_eq!(&*db.type_of_path(&l, false), "text/plain");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const GLOBS: &str = "\
# Generated
50:text/plain:*.txt
50:application/gzip:*.gz
50:application/x-compressed-tar:*.tar.gz
50:text/x-makefile:Makefile
10:image/png:*.png
50:image/png:*.PNG
50:text/x-c++src:*.[Cc]pp
";

    #[test]
    fn names_map_to_types_by_longest_suffix_and_literal() {
        let db = MimeDb::from_globs(GLOBS);
        assert_eq!(&*db.guess("notes.TXT").unwrap(), "text/plain");
        assert_eq!(
            &*db.guess("a.tar.gz").unwrap(),
            "application/x-compressed-tar"
        );
        assert_eq!(&*db.guess("a.gz").unwrap(), "application/gzip");
        assert_eq!(&*db.guess("makefile").unwrap(), "text/x-makefile");
        assert_eq!(&*db.guess("x.png").unwrap(), "image/png");
        assert!(db.guess("noextension").is_none());
        assert!(db.guess("a.cpp").is_none(), "bracket globs are skipped");
        assert_eq!(&*db.type_of("dir.txt", true), DIRECTORY);
        assert_eq!(&*db.type_of("blob.bin", false), OCTET);
    }

    #[test]
    fn comments_come_from_the_type_xml() {
        let xml = "<mime-type><comment>PNG image</comment><comment xml:lang=\"de\">PNG-Bild</comment></mime-type>";
        assert_eq!(comment(xml).as_deref(), Some("PNG image"));
        assert_eq!(comment("<x/>"), None);
    }

    #[test]
    fn text_is_told_from_binary_in_a_temp_file() {
        let d = std::env::temp_dir().join(format!("rot-desktop-mime-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("note"), "hello\n").unwrap();
        std::fs::write(d.join("blob"), [0u8, 1, 2]).unwrap();
        let db = MimeDb::from_globs("");
        assert_eq!(&*db.type_of_path(&d.join("note"), false), "text/plain");
        assert_eq!(&*db.type_of_path(&d.join("blob"), false), OCTET);
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn db_with_inheritance() -> MimeDb {
        let mut db = MimeDb::from_globs("");
        db.parents.insert(
            "application/x-shellscript".into(),
            vec!["text/x-script".into()],
        );
        db.parents
            .insert("text/x-script".into(), vec!["text/plain".into()]);
        db.aliases.insert(
            "application/x-sh".into(),
            "application/x-shellscript".into(),
        );
        db
    }

    #[test]
    fn lineage_follows_aliases_subclasses_and_the_implicit_parents() {
        let db = db_with_inheritance();
        assert_eq!(
            db.lineage("application/x-sh"),
            [
                "application/x-shellscript",
                "text/x-script",
                "text/plain",
                OCTET
            ]
        );
        assert_eq!(db.lineage("text/x-rust"), ["text/x-rust", TEXT, OCTET]);
        assert_eq!(db.lineage(DIRECTORY), [DIRECTORY]);
        assert_eq!(
            db.lineage("x-scheme-handler/http"),
            ["x-scheme-handler/http"]
        );
    }

    fn entry(id: &str, name: &str, mimes: &[&str]) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            mime_types: mimes.iter().map(|s| s.to_string()).collect(),
            exec: vec![id.into()],
            ..Entry::default()
        }
    }

    fn apps() -> Vec<Entry> {
        vec![
            entry("zed.desktop", "Zed", &["text/plain"]),
            entry("edit.desktop", "Edit", &["text/plain", "text/x-c"]),
            entry("img.desktop", "Img", &["image/*"]),
            entry("hex.desktop", "Hex", &[OCTET]),
            entry("foot.desktop", "foot", &[]),
        ]
    }

    #[test]
    fn candidates_come_by_type_then_parents_without_removed_ones() {
        let db = db_with_inheritance();
        let apps = apps();
        let ids = |assoc: &Associations, m: &str| -> Vec<String> {
            candidates(&db, assoc, &apps, m)
                .iter()
                .map(|e| e.id.clone())
                .collect()
        };
        let none = Associations::default();
        assert_eq!(
            ids(&none, "text/x-c"),
            ["edit.desktop", "zed.desktop", "hex.desktop"]
        );
        assert_eq!(ids(&none, "image/png"), ["img.desktop", "hex.desktop"]);
        let assoc = Associations::from_texts(&[
            "[Added Associations]\ntext/plain=foot.desktop;\n[Removed Associations]\ntext/plain=edit.desktop;\n",
        ]);
        assert_eq!(
            ids(&assoc, "text/plain"),
            ["foot.desktop", "zed.desktop", "hex.desktop"]
        );
    }

    #[test]
    fn the_default_is_the_first_installed_configured_one_else_the_best_candidate() {
        let db = db_with_inheritance();
        let apps = apps();
        let assoc = Associations::from_texts(&[
            "[Default Applications]\ntext/plain=gone.desktop;zed.desktop;\n",
            "[Default Applications]\ntext/plain=edit.desktop\nimage/png=hex.desktop\n",
        ]);
        let id = |m: &str| default_app(&db, &assoc, &apps, m).map(|e| e.id);
        assert_eq!(id("text/plain").as_deref(), Some("zed.desktop"));
        // Inherited: text/x-c has no default of its own; its own
        // associations come before the parent's default.
        assert_eq!(id("text/x-c").as_deref(), Some("edit.desktop"));
        assert_eq!(
            id("application/x-shellscript").as_deref(),
            Some("zed.desktop")
        );
        assert_eq!(id("image/png").as_deref(), Some("hex.desktop"));
        assert_eq!(id(DIRECTORY), None);
    }

    #[test]
    fn setting_a_default_keeps_everything_else() {
        let before = "# mine\n[Default Applications]\ntext/plain=old.desktop;\nimage/png=img.desktop;\n\n[Added Associations]\ntext/plain=old.desktop;\n\n[Removed Associations]\ntext/plain=new.desktop;other.desktop;\n";
        let after = with_default(before, "new.desktop", &["text/plain", "text/html"]);
        let l = parse_list(&after);
        assert_eq!(l.default["text/plain"], ["new.desktop"]);
        assert_eq!(l.default["text/html"], ["new.desktop"]);
        assert_eq!(l.default["image/png"], ["img.desktop"]);
        assert_eq!(l.added["text/plain"], ["new.desktop", "old.desktop"]);
        assert_eq!(l.added["text/html"], ["new.desktop"]);
        assert_eq!(l.removed["text/plain"], ["other.desktop"]);
        assert!(after.starts_with("# mine\n[Default Applications]\n"));
        // From nothing.
        let l = parse_list(&with_default("", "a.desktop", &["x/y"]));
        assert_eq!(l.default["x/y"], ["a.desktop"]);
        assert!(set_default("../evil", &["x/y"]).is_err());
    }
}
