use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub id: u64,
    pub name: String,
    pub dir: bool,
    pub size: u64,

    pub modified: i64,
}

#[derive(Clone, Copy)]
pub struct ListOpts<'a> {
    pub hidden: bool,

    pub filter: Option<&'a Filter>,

    pub dirs_only: bool,
}

pub fn read_entries(dir: &Path, opts: ListOpts<'_>) -> std::io::Result<(Vec<FileEntry>, bool)> {
    let mut out = Vec::new();
    let mut truncated = false;
    for (n, e) in std::fs::read_dir(dir)?.enumerate() {
        let Ok(e) = e else { continue };
        if n >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !opts.hidden && name.starts_with('.') {
            continue;
        }

        let md = e
            .metadata()
            .or_else(|_| std::fs::symlink_metadata(e.path()));
        let (is_dir, size, modified) = match &md {
            Ok(m) => (
                m.is_dir()
                    || (m.file_type().is_symlink()
                        && std::fs::metadata(e.path()).is_ok_and(|t| t.is_dir())),
                if m.is_dir() { 0 } else { m.len() },
                m.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64),
            ),
            Err(_) => (false, 0, 0),
        };
        if !is_dir && (opts.dirs_only || opts.filter.is_some_and(|f| !f.matches(&name))) {
            continue;
        }
        out.push(FileEntry {
            id: out.len() as u64,
            name,
            dir: is_dir,
            size,
            modified,
        });
    }
    Ok((out, truncated))
}

pub fn sort_entries(v: &mut [FileEntry], column: usize, dir: SortDir) {
    let by_name = |a: &FileEntry, b: &FileEntry| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    v.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| {
            let o = match column {
                1 if !a.dir => a.size.cmp(&b.size).then_with(|| by_name(a, b)),
                2 => a.modified.cmp(&b.modified).then_with(|| by_name(a, b)),
                _ => by_name(a, b),
            };
            if dir == SortDir::Desc { o.reverse() } else { o }
        })
    });
}

pub struct FileModel {
    pub(super) entries: Vec<FileEntry>,

    texts: Vec<(String, String)>,
    index: HashMap<u64, usize>,
}

impl FileModel {
    pub(super) fn new() -> FileModel {
        FileModel {
            entries: Vec::new(),
            texts: Vec::new(),
            index: HashMap::new(),
        }
    }
    pub(super) fn set(&mut self, entries: Vec<FileEntry>) {
        self.entries = entries;
        self.reindex();
    }

    pub(super) fn reindex(&mut self) {
        self.index = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id, i))
            .collect();
        self.texts = self
            .entries
            .iter()
            .map(|e| {
                let size = if e.dir {
                    String::new()
                } else {
                    rot_core::fmt::bytes(e.size)
                };
                let when = if e.modified == 0 {
                    String::new()
                } else {
                    rot_core::fmt::datetime(e.modified)
                };
                (size, when)
            })
            .collect();
    }
    pub(super) fn get(&self, key: u64) -> Option<&FileEntry> {
        self.index.get(&key).and_then(|i| self.entries.get(*i))
    }
}

impl TableModel for FileModel {
    fn len(&self) -> usize {
        self.entries.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.entries.get(row).map_or(0, |e| e.id)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.index.get(&key).copied()
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let (Some(e), Some((size, when))) = (self.entries.get(row), self.texts.get(row)) else {
            return Cell::default();
        };
        match column {
            0 => Cell::text(e.name.as_str()),
            1 => Cell::text(size.as_str()),
            _ => Cell::text(when.as_str()),
        }
    }
    fn icon(&self, row: usize) -> Option<Cow<'_, str>> {
        let dir = self.entries.get(row)?.dir;
        Some(Cow::Borrowed(if dir { "folder" } else { "text-x-generic" }))
    }
}
