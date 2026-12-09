use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub mtime: i64,
    pub size: u64,
}

impl Entry {
    pub fn probe(path: &Path) -> Option<Entry> {
        let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        Some(Entry {
            name: path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            path: path.to_path_buf(),
            mtime: m.mtime(),
            size: m.len(),
        })
    }

    pub fn key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.path.hash(&mut h);
        h.finish()
    }

    pub fn cache_key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        (&self.path, self.mtime, self.size).hash(&mut h);
        h.finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Name,
    Modified,
    Size,
}

impl Sort {
    pub fn parse(s: &str) -> Sort {
        match s {
            "modified" => Sort::Modified,
            "size" => Sort::Size,
            _ => Sort::Name,
        }
    }
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(rot_codec::supported_extension)
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(ch) = it.next_if(char::is_ascii_digit) {
                        s.push(ch);
                    }
                    s.trim_start_matches('0').to_string()
                };
                let (na, nb) = (run(&mut x), run(&mut y));
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(&nb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Dir(PathBuf),
    Files,
}

pub struct Folder {
    pub entries: Vec<Entry>,
    pub source: Source,
    sort: Sort,
    desc: bool,
}

impl Folder {
    pub fn new(source: Source, sort: Sort, desc: bool) -> Folder {
        Folder {
            entries: Vec::new(),
            source,
            sort,
            desc,
        }
    }

    pub fn sort_by(&self) -> (Sort, bool) {
        (self.sort, self.desc)
    }

    pub fn set_sort(&mut self, sort: Sort, desc: bool) {
        self.sort = sort;
        self.desc = desc;
        self.resort();
    }

    pub fn resort(&mut self) {
        let (sort, desc) = (self.sort, self.desc);
        self.entries.sort_by(|a, b| {
            let o = match sort {
                Sort::Name => natural_cmp(&a.name, &b.name),
                Sort::Modified => a.mtime.cmp(&b.mtime),
                Sort::Size => a.size.cmp(&b.size),
            }
            .then_with(|| natural_cmp(&a.name, &b.name))
            .then_with(|| a.path.cmp(&b.path));
            if desc { o.reverse() } else { o }
        });
    }

    pub fn replace(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.resort();
    }

    pub fn position(&self, path: &Path) -> Option<usize> {
        self.entries.iter().position(|e| e.path == path)
    }

    pub fn entry_for(&self, path: &Path) -> Option<Entry> {
        self.entries.iter().find(|e| e.path == path).cloned()
    }

    pub fn get(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn upsert(&mut self, e: Entry) {
        match self.position(&e.path) {
            Some(i) => {
                if let Some(slot) = self.entries.get_mut(i) {
                    *slot = e;
                }
            }
            None => self.entries.push(e),
        }
        self.resort();
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        self.entries.len() != before
    }

    pub fn row_of_key(&self, key: u64) -> Option<usize> {
        self.entries.iter().position(|e| e.key() == key)
    }
}

pub fn scan(dir: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| is_image(p))
        .filter_map(|p| Entry::probe(&p))
        .collect()
}
