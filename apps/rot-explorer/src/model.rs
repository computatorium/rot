use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rot_ui::{Field, Finder};

use crate::mime::MimeDb;

const DIR_MIME: &str = "inode/directory";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    pub original: PathBuf,

    pub deleted: String,

    pub info: PathBuf,
}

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

    pub lname: String,
    pub path: PathBuf,

    pub is_dir: bool,
    pub is_link: bool,

    pub broken: bool,
    pub exec: bool,
    pub size: u64,
    pub mtime: i64,
    pub mime: Arc<str>,

    pub kind: Arc<str>,
    pub mode: u32,
    pub uid: u32,
    pub trashed: Option<Trashed>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Group {
    #[default]
    None,
    Type,
    Date,
    Size,
}

impl Group {
    pub fn id(self) -> &'static str {
        match self {
            Group::None => "none",
            Group::Type => "type",
            Group::Date => "date",
            Group::Size => "size",
        }
    }

    pub fn parse(s: &str) -> Group {
        match s {
            "type" => Group::Type,
            "date" => Group::Date,
            "size" => Group::Size,
            _ => Group::None,
        }
    }
}

const SIZE_STEPS: [(u64, &str); 5] = [
    (16 << 10, "Tiny (under 16 KiB)"),
    (1 << 20, "Small (under 1 MiB)"),
    (128 << 20, "Medium (under 128 MiB)"),
    (1 << 30, "Large (under 1 GiB)"),
    (u64::MAX, "Huge (1 GiB and over)"),
];

const DATE_STEPS: [(i64, &str); 4] = [
    (0, "Today"),
    (1, "Yesterday"),
    (7, "Last 7 days"),
    (30, "Last 30 days"),
];

pub fn today() -> i64 {
    day_of(rot_core::fmt::now())
}

fn day_of(secs: i64) -> i64 {
    let text = rot_core::fmt::date(secs);
    let mut it = text.split('-').map(str::parse::<i64>);
    let (y, m, d) = (it.next(), it.next(), it.next());
    match (y, m, d) {
        (Some(Ok(y)), Some(Ok(m)), Some(Ok(d))) => u8::try_from(m)
            .ok()
            .zip(u8::try_from(d).ok())
            .and_then(|(m, d)| rot_core::locale::CivilDate::new(y as i32, m, d))
            .map_or(0, rot_core::locale::CivilDate::days),
        _ => 0,
    }
}

impl Item {
    pub fn stat(path: &Path, db: &MimeDb) -> io::Result<Item> {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        Item::stat_named(path, name, db)
    }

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
            mode: m.permissions().mode(),
            uid: m.uid(),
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

    pub fn bucket(&self, group: Group, today: i64) -> Option<(u8, String)> {
        if self.trashed.is_some() {
            return None;
        }
        match group {
            Group::None => None,
            Group::Type => Some((u8::from(!self.is_dir), self.kind.to_string())),
            Group::Size if self.is_dir => Some((0, "Folders".to_string())),
            Group::Size => Some(match self.size {
                0 => (1, "Empty".to_string()),
                n => {
                    let i = SIZE_STEPS.iter().position(|(max, _)| n < *max).unwrap_or(4);
                    (
                        i as u8 + 2,
                        SIZE_STEPS
                            .get(i)
                            .map_or_else(String::new, |(_, l)| (*l).to_string()),
                    )
                }
            }),
            Group::Date => {
                let age = (today - day_of(self.mtime)).max(0);
                let i = DATE_STEPS.iter().position(|(max, _)| age <= *max);
                Some(match i {
                    Some(i) => (
                        i as u8,
                        DATE_STEPS
                            .get(i)
                            .map_or_else(String::new, |(_, l)| (*l).to_string()),
                    ),
                    None if age <= 365 => (4, "Earlier this year".to_string()),
                    None => (5, "Older".to_string()),
                })
            }
        }
    }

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

pub fn key_of(p: &Path) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in p.as_os_str().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub column: usize,
    pub desc: bool,
    pub folders_first: bool,
    pub group: Group,
    pub today: i64,
}

pub fn compare(a: &Item, b: &Item, s: SortSpec) -> Ordering {
    if s.group != Group::None {
        let key = |i: &Item| {
            i.bucket(s.group, s.today)
                .map(|(n, l)| (n, l.to_lowercase()))
        };
        let o = key(a).cmp(&key(b));
        if o != Ordering::Equal {
            return o;
        }
    }
    if s.folders_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let by_name = || {
        rot_base::natural_cmp(&a.lname, &b.lname)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    };
    if let (Some(ta), Some(tb)) = (&a.trashed, &b.trashed)
        && s.column >= 2
    {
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
        4 => (a.mode & 0o7777).cmp(&(b.mode & 0o7777)).then_with(by_name),
        5 => a.uid.cmp(&b.uid).then_with(by_name),
        _ => by_name(),
    };
    if s.desc { o.reverse() } else { o }
}

pub fn sort(items: &mut [Item], s: SortSpec) {
    items.sort_by(|a, b| compare(a, b, s));
}

pub const CHUNK: usize = 4096;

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

#[derive(Default)]
pub struct Rows {
    pub all: Vec<Item>,
    pub show_hidden: bool,

    filter: String,
    marks: HashMap<u64, Vec<std::ops::Range<usize>>>,
    group: Group,
    today: i64,

    shown: Vec<u32>,
    filtered: bool,
    hidden_n: usize,
    index: HashMap<u64, usize>,

    icons: RefCell<HashMap<Arc<str>, Arc<str>>>,
}

impl Rows {
    pub fn new(show_hidden: bool, filter: &str) -> Rows {
        Rows {
            show_hidden,
            filter: filter.to_owned(),
            ..Rows::default()
        }
    }

    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.to_owned();
        self.reindex();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn marks(&self, it: &Item) -> Vec<std::ops::Range<usize>> {
        self.marks.get(&it.key()).cloned().unwrap_or_default()
    }

    pub fn group_label(&self, it: &Item) -> Option<String> {
        it.bucket(self.group, self.today).map(|(_, l)| l)
    }

    pub fn resort(&mut self, s: SortSpec) {
        self.group = s.group;
        self.today = s.today;
        sort(&mut self.all, s);
        self.reindex();
    }

    pub fn reindex(&mut self) {
        let eligible: Vec<usize> = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, it)| self.show_hidden || !it.hidden())
            .map(|(i, _)| i)
            .collect();
        self.marks.clear();
        let shown: Vec<u32> = if Finder::is_query(&self.filter) {
            let mut finder = Finder::new();
            for i in &eligible {
                if let Some(it) = self.all.get(*i) {
                    finder.add([(Field::Title, it.name.as_str())]);
                }
            }
            let mut hits: Vec<(usize, Vec<std::ops::Range<usize>>)> = finder
                .run(&self.filter)
                .into_iter()
                .map(|f| (f.item, f.marks))
                .collect();
            hits.sort_by_key(|(pos, _)| *pos);
            hits.into_iter()
                .filter_map(|(pos, marks)| {
                    let i = *eligible.get(pos)?;
                    let key = self.all.get(i)?.key();
                    self.marks.insert(key, marks);
                    Some(i as u32)
                })
                .collect()
        } else {
            eligible.iter().map(|i| *i as u32).collect()
        };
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

    pub fn keys(&self) -> Vec<u64> {
        (0..self.len())
            .filter_map(|r| self.get(r).map(Item::key))
            .collect()
    }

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

    pub fn apply(&mut self, removed: &[PathBuf], upserts: Vec<Item>, s: SortSpec) {
        self.group = s.group;
        self.today = s.today;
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
