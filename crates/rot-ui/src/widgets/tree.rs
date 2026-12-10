use std::collections::HashMap;

use super::table::{Cell, Expand, Table, TableModel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub key: u64,

    pub has_children: bool,
}

impl TreeNode {
    pub fn leaf(key: u64) -> TreeNode {
        TreeNode {
            key,
            has_children: false,
        }
    }
    pub fn branch(key: u64) -> TreeNode {
        TreeNode {
            key,
            has_children: true,
        }
    }
}

pub trait TreeCells: 'static {
    fn cell(&self, key: u64, column: usize) -> Cell<'_>;
}

struct Node {
    parent: Option<u64>,

    children: Option<Vec<u64>>,
    has_children: bool,
    expanded: bool,
}

pub struct TreeData<C: TreeCells> {
    cells: C,
    nodes: HashMap<u64, Node>,
    roots: Vec<u64>,
    flat: Vec<(u64, usize)>,
    index: HashMap<u64, usize>,
    touched: HashMap<u64, bool>,
}

pub type Tree<C> = Table<TreeData<C>>;

impl<C: TreeCells> TreeData<C> {
    pub fn new(cells: C) -> TreeData<C> {
        TreeData {
            cells,
            nodes: HashMap::new(),
            roots: Vec::new(),
            flat: Vec::new(),
            index: HashMap::new(),
            touched: HashMap::new(),
        }
    }

    pub fn cells(&self) -> &C {
        &self.cells
    }

    pub fn cells_mut(&mut self) -> &mut C {
        &mut self.cells
    }

    pub fn set_roots(&mut self, roots: &[TreeNode]) -> bool {
        if roots.is_empty() {
            self.touched.clear();
        }
        let same = self.roots.iter().eq(roots.iter().map(|n| &n.key))
            && roots.iter().all(|n| {
                self.nodes
                    .get(&n.key)
                    .is_some_and(|x| x.has_children == n.has_children)
            });
        if same {
            return false;
        }
        let mut old = std::mem::take(&mut self.nodes);
        self.roots = roots.iter().map(|n| n.key).collect();
        for n in roots {
            let mut node = old.remove(&n.key).unwrap_or(Node {
                parent: None,
                children: None,
                has_children: n.has_children,
                expanded: self.touched.get(&n.key).copied().unwrap_or(false),
            });
            node.parent = None;
            node.has_children = n.has_children;
            if !n.has_children {
                for k in node.children.take().unwrap_or_default() {
                    Self::drop_subtree(&mut old, k);
                }
                node.expanded = false;
            }
            let mut stack: Vec<u64> = node.children.clone().unwrap_or_default();
            self.nodes.insert(n.key, node);
            while let Some(k) = stack.pop() {
                if let Some(child) = old.remove(&k) {
                    stack.extend(child.children.iter().flatten().copied());
                    self.nodes.insert(k, child);
                }
            }
        }
        self.rebuild();
        true
    }

    pub fn set_children(&mut self, parent: u64, children: &[TreeNode]) -> bool {
        if !self.nodes.contains_key(&parent) {
            return false;
        }
        let same = self.nodes.get(&parent).is_some_and(|p| {
            p.has_children == !children.is_empty()
                && p.children
                    .as_ref()
                    .is_some_and(|c| c.iter().eq(children.iter().map(|n| &n.key)))
        }) && children.iter().all(|c| {
            self.nodes.get(&c.key).is_some_and(|n| {
                n.has_children == c.has_children
                    || n.children.as_ref().is_some_and(|k| !k.is_empty())
            })
        });
        if same {
            return false;
        }
        let old = self
            .nodes
            .get_mut(&parent)
            .and_then(|n| n.children.take())
            .unwrap_or_default();
        let keep: Vec<u64> = children.iter().map(|c| c.key).collect();
        for k in old {
            if !keep.contains(&k) {
                self.forget(k);
            }
        }
        for c in children {
            match self.nodes.get_mut(&c.key) {
                Some(n) => {
                    n.parent = Some(parent);
                    n.has_children =
                        c.has_children || n.children.as_ref().is_some_and(|c| !c.is_empty());
                }
                None => {
                    self.nodes.insert(
                        c.key,
                        Node {
                            parent: Some(parent),
                            children: None,
                            has_children: c.has_children,
                            expanded: c.has_children
                                && self.touched.get(&c.key).copied().unwrap_or(false),
                        },
                    );
                }
            }
        }
        if let Some(n) = self.nodes.get_mut(&parent) {
            n.has_children = !children.is_empty();
            n.children = Some(keep);
            if children.is_empty() {
                n.expanded = false;
            }
        }
        self.rebuild();
        true
    }

    fn drop_subtree(nodes: &mut HashMap<u64, Node>, key: u64) {
        let mut stack = vec![key];
        while let Some(k) = stack.pop() {
            if let Some(n) = nodes.remove(&k) {
                stack.extend(n.children.unwrap_or_default());
            }
        }
    }

    fn forget(&mut self, key: u64) {
        Self::drop_subtree(&mut self.nodes, key);
    }

    pub fn is_expanded(&self, key: u64) -> bool {
        self.nodes.get(&key).is_some_and(|n| n.expanded)
    }

    pub fn flat(&self) -> &[(u64, usize)] {
        &self.flat
    }

    pub fn set_expanded_key(&mut self, key: u64, expanded: bool) -> Expand {
        if self.touched.contains_key(&key) {
            return Expand::Unchanged;
        }
        self.apply_expanded(key, expanded)
    }

    fn apply_expanded(&mut self, key: u64, expanded: bool) -> Expand {
        let Some(n) = self.nodes.get_mut(&key) else {
            return Expand::Unchanged;
        };
        if !n.has_children || n.expanded == expanded {
            return Expand::Unchanged;
        }
        n.expanded = expanded;
        let needs = expanded && n.children.is_none();
        self.rebuild();
        if needs {
            Expand::NeedsChildren
        } else {
            Expand::Changed
        }
    }

    pub fn rebuild(&mut self) {
        self.flat.clear();
        let mut stack: Vec<(u64, usize)> = self.roots.iter().rev().map(|k| (*k, 0)).collect();
        while let Some((k, d)) = stack.pop() {
            self.flat.push((k, d));
            if let Some(n) = self.nodes.get(&k)
                && n.expanded
                && let Some(ch) = &n.children
            {
                stack.extend(ch.iter().rev().map(|c| (*c, d + 1)));
            }
        }
        self.index = self
            .flat
            .iter()
            .enumerate()
            .map(|(i, (k, _))| (*k, i))
            .collect();
    }
}

impl<C: TreeCells> TableModel for TreeData<C> {
    fn len(&self) -> usize {
        self.flat.len()
    }
    fn key(&self, row: usize) -> u64 {
        self.flat.get(row).map_or(0, |f| f.0)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        match self.flat.get(row) {
            Some(f) => self.cells.cell(f.0, column),
            None => Cell::default(),
        }
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.index.get(&key).copied()
    }
    fn is_tree(&self) -> bool {
        true
    }
    fn depth(&self, row: usize) -> usize {
        self.flat.get(row).map_or(0, |f| f.1)
    }
    fn expanded(&self, row: usize) -> Option<bool> {
        let n = self.nodes.get(&self.flat.get(row)?.0)?;
        n.has_children.then_some(n.expanded)
    }
    fn set_expanded(&mut self, row: usize, expanded: bool) -> Expand {
        let Some(key) = self.flat.get(row).map(|f| f.0) else {
            return Expand::Unchanged;
        };
        if self.nodes.get(&key).is_some_and(|n| n.has_children) {
            self.touched.insert(key, expanded);
        }
        self.apply_expanded(key, expanded)
    }
    fn parent_row(&self, row: usize) -> Option<usize> {
        let p = self.nodes.get(&self.flat.get(row)?.0)?.parent?;
        self.index.get(&p).copied()
    }
}
