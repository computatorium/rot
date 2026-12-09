use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rot_ui::{Cell, TreeCells, TreeNode};

#[derive(Default)]
pub struct Entries {
    paths: Vec<PathBuf>,
    keys: HashMap<PathBuf, u64>,
}

impl Entries {
    pub fn key_of(&mut self, path: &Path) -> u64 {
        if let Some(k) = self.keys.get(path) {
            return *k;
        }
        let k = self.paths.len() as u64;
        self.paths.push(path.to_path_buf());
        self.keys.insert(path.to_path_buf(), k);
        k
    }

    pub fn path(&self, key: u64) -> Option<&Path> {
        self.paths
            .get(usize::try_from(key).ok()?)
            .map(PathBuf::as_path)
    }
}

impl TreeCells for Entries {
    fn cell(&self, key: u64, _column: usize) -> Cell<'_> {
        let name = self
            .path(key)
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Cell::text(name)
    }
}

pub fn list(dir: &Path, entries: &mut Entries) -> Vec<TreeNode> {
    let mut found: Vec<(PathBuf, bool)> = ignore::WalkBuilder::new(dir)
        .max_depth(Some(1))
        .build()
        .flatten()
        .filter(|e| e.depth() == 1)
        .map(|e| {
            let dir = e.file_type().is_some_and(|t| t.is_dir());
            (e.into_path(), dir)
        })
        .collect();
    found.sort_by(|a, b| {
        b.1.cmp(&a.1).then_with(|| {
            let (x, y) = (a.0.file_name(), b.0.file_name());
            x.map(|n| n.to_ascii_lowercase())
                .cmp(&y.map(|n| n.to_ascii_lowercase()))
        })
    });
    found
        .into_iter()
        .map(|(p, is_dir)| {
            let k = entries.key_of(&p);
            if is_dir {
                TreeNode::branch(k)
            } else {
                TreeNode::leaf(k)
            }
        })
        .collect()
}
