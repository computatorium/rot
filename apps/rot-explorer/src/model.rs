//! Directory entries: stat, listing in chunks, sorting, and applying
//! batches of live changes.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::mime::MimeDb;

/// The MIME type whose icon chain every folder shows.
const DIR_MIME: &str = "inode/directory";

/// What the Trash view knows beyond the file itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    /// Where the file was before it was trashed.
    pub original: PathBuf,
    /// `DeletionDate` as written in the `.trashinfo`.
    pub deleted: String,
    /// The `.trashinfo` file.
    pub info: PathBuf,
}

/// The entries of the given trashes as Items (original names, the stored
/// file's size and type, deletion date).
pub fn list_trash(dirs: &[rot_desktop::trash::TrashDir], db: &MimeDb) -> Vec<Item> {
    rot_desktop::trash::entries(dirs)
        .into_iter()
        .filter_map(|e| {
            let mut it = Item::stat_named(&e.file, e.name, db).ok()?;
            it.trashed = Some(Trashed {
                original: e.original,
                deleted: e.deleted,
                info: e.info,
            });
            Some(it)
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    /// Lower-cased name for sorting.
    pub lname: String,
    pub path: PathBuf,
    /// A folder, or a link to one.
    pub is_dir: bool,
    pub is_link: bool,
    /// A link whose target is missing.
    pub broken: bool,
    pub exec: bool,
    pub size: u64,
    pub mtime: i64,
    pub mime: Arc<str>,
    /// Description of `mime` ("PNG image").
    pub kind: Arc<str>,
    pub trashed: Option<Trashed>,
}

impl Item {
    /// Stat `path` (links are not followed for the entry itself, only to
    /// learn whether it points at a folder).
    pub fn stat(path: &Path, db: &MimeDb) -> io::Result<Item> {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        Item::stat_named(path, name, db)
    }

    /// As [`Item::stat`], shown under `name` (the Trash view shows the
    /// original name of a file stored under another).
    pub fn stat_named(path: &Path, name: String, db: &MimeDb) -> io::Result<Item> {
        let lm = std::fs::symlink_metadata(path)?;
        let is_link = lm.file_type().is_symlink();
        let (m, broken) = if is_link {
            match std::fs::metadata(path) {
                Ok(m) => (m, false),
                Err(_) => (lm, true),
            }
        } else {
            (lm, false)
        };
        let is_dir = m.is_dir();
        let mime = if broken {
            Arc::from("inode/symlink")
        } else {
            db.type_of(&name, is_dir)
        };
        let kind = if broken {
            Arc::from("Broken link")
        } else {
            db.describe(&mime)
        };
        Ok(Item {
            lname: name.to_lowercase(),
            name,
            path: path.to_path_buf(),
            is_dir,
            is_link,
            broken,
            exec: !is_dir && m.permissions().mode() & 0o111 != 0,
            size: if is_dir { 0 } else { m.len() },
            mtime: m.mtime(),
            mime,
            kind,
            trashed: None,
        })
    }

    pub fn hidden(&self) -> bool {
        self.name.starts_with('.')
    }

    pub fn key(&self) -> u64 {
        key_of(&self.path)
    }

    /// The type column: the description, noting links and programs (the
    /// name stays what the file is called, so renaming edits it as it is).
    pub fn type_text(&self) -> String {
        if self.broken {
            self.kind.to_string()
        } else if self.is_link {
            format!("{} (link)", self.kind)
        } else if self.exec && !self.is_dir {
            format!("{} (program)", self.kind)
        } else {
            self.kind.to_string()
        }
    }
}

/// FNV-1a of the path bytes: the stable row key.
pub fn key_of(p: &Path) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in p.as_os_str().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ── sorting ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    /// 0 name, 1 size, 2 modified, 3 type.
    pub column: usize,
    pub desc: bool,
    pub folders_first: bool,
}

/// Compare names so that "file2" sorts before "file10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut dx = String::new();
                let mut dy = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    dx.push(c);
                    a.next();
                }
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    dy.push(c);
                    b.next();
                }
                let (tx, ty) = (dx.trim_start_matches('0'), dy.trim_start_matches('0'));
                let o = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.cmp(&y);
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

pub fn compare(a: &Item, b: &Item, s: SortSpec) -> Ordering {
    if s.folders_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let by_name = || {
        natural_cmp(&a.lname, &b.lname)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    };
    if let (Some(ta), Some(tb)) = (&a.trashed, &b.trashed)
        && s.column >= 2
    {
        // Trash view: column 2 is the deletion date, 3 the original place.
        let o = if s.column == 2 {
            ta.deleted.cmp(&tb.deleted)
        } else {
            ta.original.cmp(&tb.original)
        }
        .then_with(by_name);
        return if s.desc { o.reverse() } else { o };
    }
    let o = match s.column {
        1 => a.size.cmp(&b.size).then_with(by_name),
        2 => a.mtime.cmp(&b.mtime).then_with(by_name),
        3 => a
            .kind
            .to_lowercase()
            .cmp(&b.kind.to_lowercase())
            .then_with(by_name),
        _ => by_name(),
    };
    if s.desc { o.reverse() } else { o }
}

pub fn sort(items: &mut [Item], s: SortSpec) {
    items.sort_by(|a, b| compare(a, b, s));
}

// ── listing ─────────────────────────────────────────────────────────────

/// Entries per chunk handed to the UI while a folder is read.
pub const CHUNK: usize = 4096;

/// Read `dir`, calling `chunk` with batches of at most [`CHUNK`] items.
/// Entries that vanish or cannot be read are skipped. `stop` is polled
/// between entries.
pub fn list_dir(
    dir: &Path,
    db: &MimeDb,
    stop: &dyn Fn() -> bool,
    mut chunk: impl FnMut(Vec<Item>),
) -> io::Result<()> {
    let rd = std::fs::read_dir(dir)?;
    let mut batch = Vec::with_capacity(CHUNK);
    for e in rd {
        if stop() {
            return Ok(());
        }
        let Ok(e) = e else { continue };
        if let Ok(it) = Item::stat(&e.path(), db) {
            batch.push(it);
        }
        if batch.len() >= CHUNK {
            chunk(std::mem::replace(&mut batch, Vec::with_capacity(CHUNK)));
        }
    }
    if !batch.is_empty() {
        chunk(batch);
    }
    Ok(())
}

// ── the table's rows ────────────────────────────────────────────────────

/// All entries of the folder shown, sorted; `shown` indexes the rows that
/// pass the hidden-files and name filters. One `Rows` is shared by the
/// details table and the icon grid (`Rc<RefCell<Rows>>`).
#[derive(Default)]
pub struct Rows {
    pub all: Vec<Item>,
    pub show_hidden: bool,
    /// Lower-cased text a name must contain (empty: every name).
    filter: String,
    /// Indices into `all` of the visible rows (unused while `filtered` is
    /// false: every entry shows).
    shown: Vec<u32>,
    filtered: bool,
    hidden_n: usize,
    index: HashMap<u64, usize>,
    /// Icon name per MIME type (the theme is searched once per type).
    icons: RefCell<HashMap<Arc<str>, Arc<str>>>,
}

impl Rows {
    pub fn new(show_hidden: bool, filter: &str) -> Rows {
        Rows {
            show_hidden,
            filter: filter.to_lowercase(),
            ..Rows::default()
        }
    }

    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.to_lowercase();
        self.reindex();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn resort(&mut self, s: SortSpec) {
        sort(&mut self.all, s);
        self.reindex();
    }

    /// Recompute the visible rows after a change of `all` or of a filter.
    pub fn reindex(&mut self) {
        let passes = |it: &Item| {
            (self.show_hidden || !it.hidden())
                && (self.filter.is_empty() || it.lname.contains(&self.filter))
        };
        let shown: Vec<u32> = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, it)| passes(it))
            .map(|(i, _)| i as u32)
            .collect();
        self.hidden_n = if self.show_hidden {
            0
        } else {
            self.all.iter().filter(|i| i.hidden()).count()
        };
        self.filtered = shown.len() != self.all.len();
        self.index.clear();
        if self.filtered {
            for (row, i) in shown.iter().enumerate() {
                if let Some(it) = self.all.get(*i as usize) {
                    self.index.insert(it.key(), row);
                }
            }
            self.shown = shown;
        } else {
            self.shown.clear();
            self.index.reserve(self.all.len());
            for (i, it) in self.all.iter().enumerate() {
                self.index.insert(it.key(), i);
            }
        }
    }

    pub fn len(&self) -> usize {
        if self.filtered {
            self.shown.len()
        } else {
            self.all.len()
        }
    }

    /// Entries the hidden-files setting leaves out.
    pub fn hidden_count(&self) -> usize {
        self.hidden_n
    }

    pub fn get(&self, row: usize) -> Option<&Item> {
        if self.filtered {
            self.shown.get(row).and_then(|i| self.all.get(*i as usize))
        } else {
            self.all.get(row)
        }
    }

    pub fn row_of(&self, key: u64) -> Option<usize> {
        self.index.get(&key).copied()
    }

    pub fn item_of(&self, key: u64) -> Option<&Item> {
        self.row_of(key).and_then(|r| self.get(r))
    }

    /// Keys of every shown row.
    pub fn keys(&self) -> Vec<u64> {
        (0..self.len())
            .filter_map(|r| self.get(r).map(Item::key))
            .collect()
    }

    /// The icon of `it` as a fallback chain (`a;b;c`) of theme names: the
    /// toolkit resolves it off the UI thread and takes the first the theme
    /// has. The chain is built once per MIME type.
    pub fn icon(&self, it: &Item) -> Option<Arc<str>> {
        let mut cache = self.icons.try_borrow_mut().ok()?;
        let mime = if it.is_dir {
            Arc::from(DIR_MIME)
        } else {
            it.mime.clone()
        };
        let chain = cache
            .entry(mime)
            .or_insert_with_key(|mime| rot_desktop::icons::mime_icon_names(mime).join(";").into());
        Some(Arc::clone(chain))
    }

    /// Apply a batch of changes: `removed` names go, `upserts` replace or
    /// add. Re-sorts (the sort adapts to nearly sorted input).
    pub fn apply(&mut self, removed: &[PathBuf], upserts: Vec<Item>, s: SortSpec) {
        if !removed.is_empty() || !upserts.is_empty() {
            let mut gone: Vec<u64> = removed.iter().map(|p| key_of(p)).collect();
            gone.extend(upserts.iter().map(Item::key));
            gone.sort_unstable();
            self.all.retain(|i| gone.binary_search(&i.key()).is_err());
            self.all.extend(upserts);
            sort(&mut self.all, s);
        }
        self.reindex();
    }

    pub fn total_size(&self, keys: impl Iterator<Item = u64>) -> u64 {
        keys.filter_map(|k| self.item_of(k))
            .filter(|i| !i.is_dir)
            .map(|i| i.size)
            .sum()
    }
}

/// `name` as a path component only: no separators, not `.`/`..`, not empty.
pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("The name is empty.".into());
    }
    if name == "." || name == ".." {
        return Err(format!("\"{name}\" is not a usable name."));
    }
    if name.contains('/') || name.contains('\0') {
        return Err("A name cannot contain \"/\".".into());
    }
    if name.len() > 255 {
        return Err("The name is longer than 255 bytes.".into());
    }
    Ok(())
}

pub fn file_name(p: &Path) -> &OsStr {
    p.file_name().unwrap_or(p.as_os_str())
}

#[cfg(test)]
pub mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh directory under the system temp dir, removed on drop.
    pub struct Tmp(pub PathBuf);

    impl Tmp {
        pub fn new() -> Tmp {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "rot-explorer-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
        pub fn file(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            rot_sys::fsutil::atomic_write(&p, content.as_bytes(), 0o644).unwrap();
            p
        }
        pub fn dir(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::Tmp;
    use super::*;

    fn db() -> MimeDb {
        MimeDb::from_globs("50:text/plain:*.txt\n")
    }

    fn spec(column: usize, desc: bool) -> SortSpec {
        SortSpec {
            column,
            desc,
            folders_first: true,
        }
    }

    fn names(r: &Rows) -> Vec<String> {
        (0..r.len())
            .map(|i| r.get(i).unwrap().name.clone())
            .collect()
    }

    fn list(dir: &Path) -> Vec<Item> {
        let mut v = Vec::new();
        list_dir(dir, &db(), &|| false, |c| v.extend(c)).unwrap();
        v
    }

    #[test]
    fn natural_order_compares_digit_runs_as_numbers() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("a01", "a1"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "ab"), Ordering::Less);
        assert_eq!(natural_cmp("b", "a10"), Ordering::Greater);
    }

    #[test]
    fn listing_marks_types_and_sorts_folders_first() {
        let t = Tmp::new();
        t.file("b.txt", "bb");
        t.file("A.txt", "a");
        t.file("file10", "");
        t.file("file2", "");
        t.dir("zdir");
        t.dir(".hidden");
        std::os::unix::fs::symlink("b.txt", t.path().join("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", t.path().join("dangling")).unwrap();
        let mut rows = Rows::new(false, "");
        rows.all = list(t.path());
        rows.resort(spec(0, false));
        assert_eq!(
            names(&rows),
            [
                "zdir", "A.txt", "b.txt", "dangling", "file2", "file10", "link"
            ]
        );
        assert_eq!(rows.hidden_count(), 1);
        let dangling = rows.get(3).unwrap();
        assert!(dangling.broken && dangling.is_link);
        assert_eq!(dangling.type_text(), "Broken link");
        assert_eq!(
            rows.get(6).unwrap().type_text(),
            "application/octet-stream (link)"
        );
        assert_eq!(&*rows.get(1).unwrap().kind, "text/plain");
        // Hidden files on: the dotfolder joins the folders.
        rows.show_hidden = true;
        rows.reindex();
        assert_eq!(rows.get(0).unwrap().name, ".hidden");
        assert_eq!(rows.hidden_count(), 0);
    }

    #[test]
    fn size_and_modified_sorts_keep_folders_first_in_both_directions() {
        let t = Tmp::new();
        t.file("small", "1");
        t.file("big", "123456");
        t.dir("d");
        let mut rows = Rows::new(true, "");
        rows.all = list(t.path());
        rows.resort(spec(1, false));
        assert_eq!(names(&rows), ["d", "small", "big"]);
        rows.resort(spec(1, true));
        assert_eq!(names(&rows), ["d", "big", "small"]);
        let mut no_folders = spec(1, false);
        no_folders.folders_first = false;
        rows.resort(no_folders);
        assert_eq!(names(&rows), ["d", "small", "big"], "dirs have size 0");
    }

    #[test]
    fn live_changes_replace_remove_and_add_rows() {
        let t = Tmp::new();
        t.file("a", "1");
        t.file("b", "1");
        let mut rows = Rows::new(true, "");
        rows.all = list(t.path());
        rows.resort(spec(0, false));
        let kb = rows.get(1).unwrap().key();
        t.file("a", "longer");
        t.file("c", "1");
        let up = vec![
            Item::stat(&t.path().join("a"), &db()).unwrap(),
            Item::stat(&t.path().join("c"), &db()).unwrap(),
        ];
        rows.apply(&[t.path().join("b")], up, spec(0, false));
        assert_eq!(names(&rows), ["a", "c"]);
        assert_eq!(rows.get(0).unwrap().size, 6);
        assert_eq!(rows.row_of(kb), None);
        assert_eq!(rows.row_of(rows.get(1).unwrap().key()), Some(1));
    }

    #[test]
    fn the_name_filter_narrows_the_rows_and_counts_hidden_separately() {
        let t = Tmp::new();
        t.file("Report.txt", "1");
        t.file("notes.txt", "1");
        t.file(".report-old", "1");
        let mut rows = Rows::new(false, "");
        rows.all = list(t.path());
        rows.resort(spec(0, false));
        assert_eq!(names(&rows), ["notes.txt", "Report.txt"]);
        rows.set_filter("REPORT");
        assert_eq!(names(&rows), ["Report.txt"]);
        assert_eq!(rows.hidden_count(), 1);
        let k = rows.get(0).unwrap().key();
        assert_eq!(rows.row_of(k), Some(0));
        assert_eq!(rows.keys(), [k]);
        rows.show_hidden = true;
        rows.reindex();
        assert_eq!(names(&rows), [".report-old", "Report.txt"]);
        rows.set_filter("");
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn names_are_checked() {
        assert!(valid_name("ok.txt").is_ok());
        assert!(valid_name("").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("..").is_err());
    }

    #[test]
    fn hundred_thousand_entries_sort_quickly() {
        let items: Vec<Item> = (0..100_000)
            .map(|i| {
                let name = format!("file{}", (i * 7919) % 100_000);
                Item {
                    lname: name.clone(),
                    path: PathBuf::from("/x").join(&name),
                    name,
                    is_dir: i % 50 == 0,
                    is_link: false,
                    broken: false,
                    exec: false,
                    size: i as u64,
                    mtime: i as i64,
                    mime: Arc::from("text/plain"),
                    kind: Arc::from("Text"),
                    trashed: None,
                }
            })
            .collect();
        let mut rows = Rows::new(false, "");
        let t0 = std::time::Instant::now();
        rows.all = items;
        rows.resort(spec(0, false));
        assert_eq!(rows.len(), 100_000);
        assert!(rows.get(0).unwrap().is_dir);
        assert!(t0.elapsed().as_secs() < 5);
    }
}
