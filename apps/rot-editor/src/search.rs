use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rot_ui::{Cell, FindOpts, Matcher, TableModel, Waker, glob_match};

const MAX_HITS: usize = 20_000;
const MAX_FILE_BYTES: u64 = 16 << 20;
const BATCH: usize = 200;
const SHOWN_CHARS: usize = 300;

#[derive(Clone, Debug)]
pub struct Query {
    pub text: String,
    pub opts: FindOpts,
    pub root: PathBuf,
    pub globs: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub text: String,
}

pub struct Batch {
    pub run: u64,
    pub hits: Vec<Hit>,
}

pub struct Done {
    pub run: u64,
    pub files: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

pub fn globs(text: &str) -> Vec<String> {
    text.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn spawn(waker: &Waker, run: u64, q: Query, cancel: Arc<AtomicBool>) -> std::io::Result<()> {
    let w = waker.clone();
    waker.spawn_job("editor-search", move || work(&w, run, &q, &cancel))
}

fn work(w: &Waker, run: u64, q: &Query, cancel: &AtomicBool) -> Done {
    let matcher = match Matcher::new(&q.text, q.opts) {
        Ok(m) if !m.is_empty() => m,
        Ok(_) => {
            return Done {
                run,
                files: 0,
                truncated: false,
                error: Some("Nothing to search for.".into()),
            };
        }
        Err(e) => {
            return Done {
                run,
                files: 0,
                truncated: false,
                error: Some(e),
            };
        }
    };
    let mut files = 0usize;
    let mut total = 0usize;
    let mut batch: Vec<Hit> = Vec::new();
    for entry in ignore::WalkBuilder::new(&q.root).build().flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if !q.globs.is_empty() && !q.globs.iter().any(|g| glob_match(g, &name)) {
            continue;
        }
        if entry.metadata().is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        let Ok(bytes) = rot_sys::fsutil::read_bytes_capped(entry.path(), MAX_FILE_BYTES) else {
            continue;
        };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            continue;
        }
        files += 1;
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            for m in matcher.find_iter(line) {
                let shown: String = line.trim_end().chars().take(SHOWN_CHARS).collect();
                batch.push(Hit {
                    path: entry.path().to_path_buf(),
                    line: i,
                    col: m.start,
                    len: m.len(),
                    text: shown,
                });
                total += 1;
                if total >= MAX_HITS {
                    break;
                }
            }
            if total >= MAX_HITS {
                break;
            }
        }
        if batch.len() >= BATCH
            && !w.send(Batch {
                run,
                hits: std::mem::take(&mut batch),
            })
        {
            break;
        }
        if total >= MAX_HITS {
            break;
        }
    }
    if !batch.is_empty() {
        w.send(Batch { run, hits: batch });
    }
    Done {
        run,
        files,
        truncated: total >= MAX_HITS,
        error: None,
    }
}

#[derive(Default)]
pub struct Hits {
    pub rows: Vec<Hit>,
    pub root: PathBuf,
}

impl TableModel for Hits {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn row_of_key(&self, key: u64) -> Option<usize> {
        let r = usize::try_from(key).ok()?;
        (r < self.rows.len()).then_some(r)
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(h) = self.rows.get(row) else {
            return Cell::text("");
        };
        match column {
            0 => Cell::text(
                h.path
                    .strip_prefix(&self.root)
                    .unwrap_or(&h.path)
                    .display()
                    .to_string(),
            ),
            1 => Cell::number(h.line + 1),
            _ => Cell::text(h.text.trim_start().to_string()),
        }
    }
}
