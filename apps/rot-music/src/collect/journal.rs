use std::path::{Path, PathBuf};

use rot_sys::fsutil;
use serde::{Deserialize, Serialize};

const KEEP: usize = 5;
const CAP: u64 = 16 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Op {
    Restore { path: PathBuf, backup: PathBuf },
    Move { from: PathBuf, to: PathBuf },
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Batch {
    pub label: String,
    pub ops: Vec<Op>,
}

pub struct Journal {
    id: String,
    dir: PathBuf,
    batch: Batch,
}

fn root() -> std::io::Result<PathBuf> {
    fsutil::xdg_data_home()
        .map(|d| d.join("rot/music/undo"))
        .map_err(|e| std::io::Error::other(e.to_string()))
}

impl Journal {
    pub fn begin(label: &str) -> std::io::Result<Journal> {
        let id = format!("{:020}", rot_core::fmt::now());
        let dir = root()?.join(&id);
        std::fs::create_dir_all(&dir)?;
        Ok(Journal {
            id,
            dir,
            batch: Batch {
                label: label.to_owned(),
                ops: Vec::new(),
            },
        })
    }

    pub fn backup(&mut self, path: &Path) -> std::io::Result<()> {
        let to = self.dir.join(self.batch.ops.len().to_string());
        std::fs::copy(path, &to)?;
        self.batch.ops.push(Op::Restore {
            path: path.to_path_buf(),
            backup: to,
        });
        Ok(())
    }

    pub fn moved(&mut self, from: &Path, to: &Path) {
        self.batch.ops.push(Op::Move {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        });
    }

    pub fn finish(self) -> anyhow::Result<()> {
        let file = root()?.join(format!("{}.json", self.id));
        fsutil::atomic_write(&file, &serde_json::to_vec(&self.batch)?, 0o644)?;
        prune();
        Ok(())
    }
}

fn batches() -> Vec<PathBuf> {
    let Ok(dir) = root() else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    v.sort();
    v
}

fn prune() {
    let all = batches();
    let drop = all.len().saturating_sub(KEEP);
    for f in all.into_iter().take(drop) {
        let _ = std::fs::remove_dir_all(f.with_extension(""));
        let _ = std::fs::remove_file(f);
    }
}

pub struct Undone {
    pub moves: Vec<(PathBuf, PathBuf)>,
    pub restored: usize,
    pub failed: Vec<String>,
}

pub fn undo_last() -> anyhow::Result<Option<Undone>> {
    let Some(file) = batches().pop() else {
        return Ok(None);
    };
    let batch: Batch = serde_json::from_str(&fsutil::read_capped(&file, CAP)?)?;
    let mut out = Undone {
        moves: Vec::new(),
        restored: 0,
        failed: Vec::new(),
    };
    for op in batch.ops.iter().rev() {
        let r = match op {
            Op::Restore { path, backup } => {
                let tmp = path.with_extension("rot-undo");
                std::fs::copy(backup, &tmp)
                    .and_then(|_| std::fs::rename(&tmp, path))
                    .inspect(|()| out.restored += 1)
            }
            Op::Move { from, to } => {
                super::rename::relocate(to, from).inspect(|()| out.moves.push((to.clone(), from.clone())))
            }
        };
        if let Err(e) = r {
            out.failed.push(e.to_string());
        }
    }
    let _ = std::fs::remove_dir_all(file.with_extension(""));
    let _ = std::fs::remove_file(&file);
    Ok(Some(out))
}
