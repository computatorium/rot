//! File types: shared-mime-info `globs2` (names to MIME types) and the
//! `<type>.xml` comments (descriptions). Content sniffing is limited to a
//! text/binary check and only for single files (never while listing).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const DIRECTORY: &str = "inode/directory";
pub const OCTET: &str = "application/octet-stream";

pub struct MimeDb {
    /// Whole-name globs (`Makefile`), lower-cased.
    literal: HashMap<String, (u32, Arc<str>)>,
    /// `*.ext` globs by the text after `*` (`.tar.gz`), lower-cased.
    suffix: HashMap<String, (u32, Arc<str>)>,
    dirs: Vec<PathBuf>,
    described: Mutex<HashMap<Arc<str>, Arc<str>>>,
    folder: Arc<str>,
    octet: Arc<str>,
}

/// `$XDG_DATA_HOME` then `$XDG_DATA_DIRS`: the directories that may hold a
/// `mime/` tree.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        Some(d) => v.push(PathBuf::from(d)),
        None => {
            if let Some(h) = std::env::var_os("HOME") {
                v.push(PathBuf::from(h).join(".local/share"));
            }
        }
    }
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    v.extend(
        dirs.split(':')
            .filter(|d| d.starts_with('/'))
            .map(PathBuf::from),
    );
    v
}

impl MimeDb {
    /// Read every `<dir>/mime/globs2`; earlier directories win on equal
    /// weight.
    pub fn load(dirs: &[PathBuf]) -> MimeDb {
        let mut db = MimeDb::empty(dirs.to_vec());
        for d in dirs {
            if let Ok(t) = std::fs::read_to_string(d.join("mime/globs2")) {
                db.add_globs(&t);
            }
        }
        db
    }

    #[cfg(test)]
    pub fn from_globs(text: &str) -> MimeDb {
        let mut db = MimeDb::empty(Vec::new());
        db.add_globs(text);
        db
    }

    fn empty(dirs: Vec<PathBuf>) -> MimeDb {
        MimeDb {
            literal: HashMap::new(),
            suffix: HashMap::new(),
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
        if n > 0 && !buf[..n].contains(&0) && std::str::from_utf8(&buf[..n]).is_ok() {
            return self.intern("text/plain");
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
        let d = std::env::temp_dir().join(format!("rot-explorer-mime-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("note"), "hello\n").unwrap();
        std::fs::write(d.join("blob"), [0u8, 1, 2]).unwrap();
        let db = MimeDb::from_globs("");
        assert_eq!(&*db.type_of_path(&d.join("note"), false), "text/plain");
        assert_eq!(&*db.type_of_path(&d.join("blob"), false), OCTET);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
