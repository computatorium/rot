use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rot_ui::Paper;
use rot_ui::{HtmlError, RichDocument, RichText, from_html, import_html, to_html};

const EXT: &str = "html";
const MAX_NOTE: u64 = 16 * 1024 * 1024;
const TITLE_CHARS: usize = 60;

const PAPER: &str = "rot:paper";
const TRANSLUCENT: &str = "rot:translucent";
const TAG_PREFIX: &str = "note-";
const KEPT: &str = ".unreadable";
const KEEP_DELETED_SECS: i64 = 30 * 24 * 60 * 60;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no data directory: {0:#}")]
    NoDir(anyhow::Error),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {source:#}")]
    Read {
        path: PathBuf,
        source: anyhow::Error,
    },
    #[error("{path}: {source}")]
    Parse { path: PathBuf, source: HtmlError },
    #[error("{path}: {source:#}")]
    Write {
        path: PathBuf,
        source: anyhow::Error,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteId(u64);

impl NoteId {
    pub fn fresh() -> NoteId {
        let mut b = [0u8; 8];
        if getrandom::fill(&mut b).is_err() {
            let secs = rot_core::fmt::now().unsigned_abs();
            return NoteId(secs << 20 ^ u64::from(std::process::id()));
        }
        NoteId(u64::from_le_bytes(b))
    }

    fn parse(stem: &str) -> Option<NoteId> {
        if stem.len() != 16 {
            return None;
        }
        u64::from_str_radix(stem, 16).ok().map(NoteId)
    }

    fn file(self, dir: &Path) -> PathBuf {
        dir.join(format!("{self}.{EXT}"))
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: NoteId,
    pub paper: Paper,
    pub translucent: bool,
    pub body: RichText,
}

impl Note {
    pub fn new(id: NoteId, paper: Paper, translucent: bool) -> Note {
        Note {
            id,
            paper,
            translucent,
            body: RichText::plain(""),
        }
    }

    pub fn title(&self) -> String {
        let line = self
            .body
            .text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default();
        let mut t: String = line.chars().take(TITLE_CHARS).collect();
        if line.chars().nth(TITLE_CHARS).is_some() {
            t.push('\u{2026}');
        }
        t
    }

    pub fn tag(&self) -> String {
        format!("{TAG_PREFIX}{}", self.id)
    }

    pub fn document(&self) -> RichDocument {
        let flag = |b: bool| if b { "true" } else { "false" }.to_string();
        RichDocument {
            title: self.title(),
            meta: vec![
                (PAPER.to_string(), self.paper.as_str().to_string()),
                (TRANSLUCENT.to_string(), flag(self.translucent)),
            ],
            body: self.body.clone(),
        }
    }

    fn from_document(id: NoteId, doc: RichDocument) -> Note {
        let paper = doc
            .meta(PAPER)
            .next()
            .and_then(|p| p.parse().ok())
            .unwrap_or_default();
        let translucent = doc.meta(TRANSLUCENT).next() == Some("true");
        Note {
            id,
            paper,
            translucent,
            body: doc.body,
        }
    }
}

#[derive(Debug)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: StoreError,
}

pub struct Deleted {
    pub id: NoteId,
    pub title: String,
    pub when: i64,
}

pub struct Loaded {
    pub notes: Vec<Note>,
    pub unreadable: Vec<Unreadable>,
}

pub struct Store {
    dir: PathBuf,
    trash: PathBuf,
}

fn note_dir() -> Result<PathBuf, StoreError> {
    Ok(rot_sys::fsutil::xdg_data_home()
        .map_err(StoreError::NoDir)?
        .join("rot/sticky"))
}

fn note_files(dir: &Path) -> std::io::Result<impl Iterator<Item = (NoteId, PathBuf)> + use<>> {
    Ok(std::fs::read_dir(dir)?.flatten().filter_map(|e| {
        let path = e.path();
        let id = path
            .extension()
            .filter(|e| *e == EXT)
            .and_then(|_| path.file_stem()?.to_str())
            .and_then(NoteId::parse)?;
        Some((id, path))
    }))
}

impl Store {
    pub fn any_notes() -> bool {
        note_dir()
            .ok()
            .and_then(|d| note_files(&d).ok())
            .is_some_and(|mut it| it.next().is_some())
    }

    pub fn open() -> Result<Store, StoreError> {
        let dir = note_dir()?;
        let trash = rot_sys::fsutil::xdg_state_home()
            .map_err(StoreError::NoDir)?
            .join("rot/sticky-trash");
        for d in [&dir, &trash] {
            std::fs::create_dir_all(d).map_err(io(d))?;
        }
        Ok(Store { dir, trash })
    }

    fn read(path: &Path, id: NoteId) -> Result<Note, StoreError> {
        let text =
            rot_sys::fsutil::read_capped(path, MAX_NOTE).map_err(|source| StoreError::Read {
                path: path.to_path_buf(),
                source,
            })?;
        let doc = from_html(&text).map_err(|source| StoreError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Note::from_document(id, doc))
    }

    pub fn load_all(&self) -> Result<Loaded, StoreError> {
        let mut out = Loaded {
            notes: Vec::new(),
            unreadable: Vec::new(),
        };
        for (id, path) in note_files(&self.dir).map_err(io(&self.dir))? {
            match Store::read(&path, id) {
                Ok(n) => out.notes.push(n),
                Err(error) => out.unreadable.push(Unreadable { path, error }),
            }
        }
        out.notes.sort_by_key(|n| n.id.0);
        out.unreadable.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    pub fn fresh_id(&self) -> NoteId {
        loop {
            let id = NoteId::fresh();
            if !id.file(&self.dir).exists() && !id.file(&self.trash).exists() {
                return id;
            }
        }
    }

    pub fn save(&self, note: &Note) -> Result<(), StoreError> {
        let path = note.id.file(&self.dir);
        rot_sys::fsutil::atomic_write(&path, to_html(&note.document()).as_bytes(), 0o600)
            .map_err(|source| StoreError::Write { path, source })
    }

    pub fn recover(&self, bad: &Unreadable) -> Result<Note, StoreError> {
        let bytes =
            rot_sys::fsutil::read_bytes_capped(&bad.path, MAX_NOTE).map_err(io(&bad.path))?;
        let mut note = Note::new(self.fresh_id(), Paper::default(), false);
        note.body = import_html(&String::from_utf8_lossy(&bytes));
        self.save(&note)?;
        let mut kept = bad.path.clone().into_os_string();
        kept.push(KEPT);
        rot_sys::fsutil::rename_noreplace(&bad.path, Path::new(&kept)).map_err(io(&bad.path))?;
        Ok(note)
    }

    pub fn trash(&self, id: NoteId) -> Result<(), StoreError> {
        let (from, to) = (id.file(&self.dir), id.file(&self.trash));
        std::fs::rename(&from, &to).map_err(io(&from))?;
        let now = UNIX_EPOCH + Duration::from_secs(rot_core::fmt::now().unsigned_abs());
        std::fs::File::options()
            .write(true)
            .open(&to)
            .and_then(|f| f.set_modified(now))
            .map_err(io(&to))
    }

    pub fn restore(&self, id: NoteId) -> Result<Note, StoreError> {
        let (from, to) = (id.file(&self.trash), id.file(&self.dir));
        let note = Store::read(&from, id)?;
        rot_sys::fsutil::rename_noreplace(&from, &to).map_err(io(&from))?;
        Ok(note)
    }

    pub fn deleted(&self) -> Result<Vec<Deleted>, StoreError> {
        let mut out = Vec::new();
        for (id, path) in note_files(&self.trash).map_err(io(&self.trash))? {
            let when = deleted_at(&path);
            let title = Store::read(&path, id)
                .map(|n| n.title())
                .unwrap_or_default();
            out.push(Deleted { id, title, when });
        }
        out.sort_by_key(|d| std::cmp::Reverse(d.when));
        Ok(out)
    }

    pub fn expire(&self) -> Vec<StoreError> {
        let cutoff = rot_core::fmt::now() - KEEP_DELETED_SECS;
        let Ok(files) = note_files(&self.trash) else {
            return Vec::new();
        };
        files
            .filter(|(_, p)| deleted_at(p) < cutoff)
            .filter_map(|(_, p)| std::fs::remove_file(&p).err().map(|e| io(&p)(e)))
            .collect()
    }
}

fn deleted_at(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Text,
    Rich,
}

impl Export {
    pub fn extension(self) -> &'static str {
        match self {
            Export::Text => "txt",
            Export::Rich => EXT,
        }
    }

    pub fn write(self, note: &Note, path: &Path) -> Result<(), StoreError> {
        let bytes = match self {
            Export::Text => note.body.text.clone().into_bytes(),
            Export::Rich => to_html(&RichDocument {
                title: note.title(),
                meta: Vec::new(),
                body: note.body.clone(),
            })
            .into_bytes(),
        };
        rot_sys::fsutil::atomic_write(path, &bytes, 0o644).map_err(|source| StoreError::Write {
            path: path.to_path_buf(),
            source,
        })
    }
}
