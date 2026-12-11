use std::fmt;
use std::path::{Path, PathBuf};

use rot_ui::Paper;
use rot_ui::{HtmlError, RichDocument, RichText, from_html, to_html};

const EXT: &str = "html";
const MAX_NOTE: u64 = 16 * 1024 * 1024;
const TITLE_CHARS: usize = 60;

const PAPER: &str = "rot:paper";
const FLOAT: &str = "rot:float";
const COLLAPSED: &str = "rot:collapsed";
const TRANSLUCENT: &str = "rot:translucent";
const PLACE: &str = "rot:place";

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Place {
    fn parse(s: &str) -> Option<(String, Place)> {
        let mut it = s.splitn(5, ' ');
        let mut num = || it.next()?.parse::<i64>().ok();
        let (x, y, w, h) = (num()?, num()?, num()?, num()?);
        let output = it.next()?.to_string();
        Some((
            output,
            Place {
                x: i32::try_from(x).ok()?,
                y: i32::try_from(y).ok()?,
                w: u32::try_from(w).ok()?,
                h: u32::try_from(h).ok()?,
            },
        ))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: NoteId,
    pub paper: Paper,
    pub float: bool,
    pub collapsed: bool,
    pub translucent: bool,
    pub places: Vec<(String, Place)>,
    pub body: RichText,
}

impl Note {
    pub fn new(paper: Paper, float: bool, translucent: bool) -> Note {
        Note {
            id: NoteId::fresh(),
            paper,
            float,
            collapsed: false,
            translucent,
            places: Vec::new(),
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

    pub fn place_on(&self, output: &str) -> Option<Place> {
        self.places
            .iter()
            .find(|(o, _)| o == output)
            .map(|(_, p)| *p)
    }

    pub fn set_place(&mut self, output: &str, p: Place) {
        match self.places.iter_mut().find(|(o, _)| o == output) {
            Some((_, q)) => *q = p,
            None => self.places.push((output.to_string(), p)),
        }
    }

    pub fn document(&self) -> RichDocument {
        let flag = |b: bool| if b { "true" } else { "false" }.to_string();
        let mut meta = vec![
            (PAPER.to_string(), self.paper.as_str().to_string()),
            (FLOAT.to_string(), flag(self.float)),
            (COLLAPSED.to_string(), flag(self.collapsed)),
            (TRANSLUCENT.to_string(), flag(self.translucent)),
        ];
        meta.extend(self.places.iter().map(|(o, p)| {
            (
                PLACE.to_string(),
                format!("{} {} {} {} {o}", p.x, p.y, p.w, p.h),
            )
        }));
        RichDocument {
            title: self.title(),
            meta,
            body: self.body.clone(),
        }
    }

    fn from_document(id: NoteId, doc: RichDocument) -> Note {
        let flag = |k: &str| doc.meta(k).next() == Some("true");
        let paper = doc
            .meta(PAPER)
            .next()
            .and_then(|p| p.parse().ok())
            .unwrap_or_default();
        let (float, collapsed, translucent) = (flag(FLOAT), flag(COLLAPSED), flag(TRANSLUCENT));
        let places = doc.meta(PLACE).filter_map(Place::parse).collect();
        Note {
            id,
            paper,
            float,
            collapsed,
            translucent,
            places,
            body: doc.body,
        }
    }
}

pub struct Store {
    dir: PathBuf,
    trash: PathBuf,
}

impl Store {
    pub fn open() -> Result<Store, StoreError> {
        let dir = rot_sys::fsutil::xdg_data_home()
            .map_err(StoreError::NoDir)?
            .join("rot/sticky");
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

    pub fn load_all(&self) -> (Vec<Note>, Vec<StoreError>) {
        let (mut notes, mut errors) = (Vec::new(), Vec::new());
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) => return (notes, vec![io(&self.dir)(e)]),
        };
        for path in entries.flatten().map(|e| e.path()) {
            let id = path
                .extension()
                .filter(|e| *e == EXT)
                .and_then(|_| path.file_stem()?.to_str())
                .and_then(NoteId::parse);
            if let Some(id) = id {
                match Store::read(&path, id) {
                    Ok(n) => notes.push(n),
                    Err(e) => errors.push(e),
                }
            }
        }
        notes.sort_by_key(|n| n.id.0);
        (notes, errors)
    }

    pub fn save(&self, note: &Note) -> Result<(), StoreError> {
        let path = note.id.file(&self.dir);
        rot_sys::fsutil::atomic_write(&path, to_html(&note.document()).as_bytes(), 0o600)
            .map_err(|source| StoreError::Write { path, source })
    }

    pub fn trash(&self, id: NoteId) -> Result<(), StoreError> {
        let from = id.file(&self.dir);
        std::fs::rename(&from, id.file(&self.trash)).map_err(io(&from))
    }

    pub fn restore(&self, id: NoteId) -> Result<Note, StoreError> {
        let from = id.file(&self.trash);
        let to = id.file(&self.dir);
        std::fs::rename(&from, &to).map_err(io(&from))?;
        Store::read(&to, id)
    }

    pub fn empty_trash(&self) -> Vec<StoreError> {
        let Ok(entries) = std::fs::read_dir(&self.trash) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter_map(|p| std::fs::remove_file(&p).err().map(|e| io(&p)(e)))
            .collect()
    }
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
