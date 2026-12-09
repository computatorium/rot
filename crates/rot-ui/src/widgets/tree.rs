//! Tree table: the table core over a hierarchy.
//!
//! [`TreeData`] keeps the nodes (key, parent, children, expanded flag) and
//! flattens the expanded part into the rows a [`super::Table`] shows. The
//! first column is indented with a disclosure triangle; Left/Right
//! collapse/expand, Left on a collapsed node goes to its parent. Children
//! are lazy: a node created with `has_children` and no children loaded
//! asks the app for them when first expanded
//! ([`crate::Event::TreeExpandRequested`]); the app answers with
//! [`TreeData::set_children`] (through `Table::update`).

use std::collections::HashMap;

use super::table::{Cell, Expand, Table, TableModel};

/// A node the app hands to the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub key: u64,
    /// Shows a disclosure triangle even before the children are loaded.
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

/// The cell text of nodes, owned by the app.
pub trait TreeCells: 'static {
    fn cell(&self, key: u64, column: usize) -> Cell<'_>;
}

struct Node {
    parent: Option<u64>,
    /// `None` until the app supplied them.
    children: Option<Vec<u64>>,
    has_children: bool,
    expanded: bool,
}

/// Hierarchy plus its flattened visible rows; the [`TableModel`] of a
/// [`Tree`].
pub struct TreeData<C: TreeCells> {
    cells: C,
    nodes: HashMap<u64, Node>,
    roots: Vec<u64>,
    flat: Vec<(u64, usize)>,
    index: HashMap<u64, usize>,
}

/// A tree table: [`Table`] over [`TreeData`].
pub type Tree<C> = Table<TreeData<C>>;

impl<C: TreeCells> TreeData<C> {
    pub fn new(cells: C) -> TreeData<C> {
        TreeData {
            cells,
            nodes: HashMap::new(),
            roots: Vec::new(),
            flat: Vec::new(),
            index: HashMap::new(),
        }
    }

    pub fn cells(&self) -> &C {
        &self.cells
    }

    pub fn cells_mut(&mut self) -> &mut C {
        &mut self.cells
    }

    /// Replace the whole hierarchy by these top-level nodes.
    pub fn set_roots(&mut self, roots: &[TreeNode]) {
        self.nodes.clear();
        self.roots = roots.iter().map(|n| n.key).collect();
        for n in roots {
            self.nodes.insert(
                n.key,
                Node {
                    parent: None,
                    children: None,
                    has_children: n.has_children,
                    expanded: false,
                },
            );
        }
        self.rebuild();
    }

    /// Supply (or replace) the children of `parent`. Nodes that stay keep
    /// their expanded state and subtree; removed ones are forgotten.
    pub fn set_children(&mut self, parent: u64, children: &[TreeNode]) {
        if !self.nodes.contains_key(&parent) {
            return;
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
                            expanded: false,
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
    }

    fn forget(&mut self, key: u64) {
        let mut stack = vec![key];
        while let Some(k) = stack.pop() {
            if let Some(n) = self.nodes.remove(&k) {
                stack.extend(n.children.unwrap_or_default());
            }
        }
    }

    pub fn is_expanded(&self, key: u64) -> bool {
        self.nodes.get(&key).is_some_and(|n| n.expanded)
    }

    /// Visible rows as `(key, depth)`.
    pub fn flat(&self) -> &[(u64, usize)] {
        &self.flat
    }

    /// Expand or collapse by key (programmatic; call `Table::refresh`
    /// after).
    pub fn set_expanded_key(&mut self, key: u64, expanded: bool) -> Expand {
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

    /// Recompute the visible rows from the expanded flags.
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
        self.set_expanded_key(key, expanded)
    }
    fn parent_row(&self, row: usize) -> Option<usize> {
        let p = self.nodes.get(&self.flat.get(row)?.0)?.parent?;
        self.index.get(&p).copied()
    }
}
