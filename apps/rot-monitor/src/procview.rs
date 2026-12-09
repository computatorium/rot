//! What the Processes table shows: the order of the rows (flat or by
//! parent), their cells, and the in-place update that touches only the
//! rows whose values changed.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::proc::{self, Forest, Proc, build_forest, matches_filter};
use rot_core::fmt::kib;
use rot_ui::{Cell, SortDir, TableModel, Tone, TreeCells, TreeData, TreeNode};

/// Rows of the table, in display order.
#[derive(Debug, PartialEq, Eq)]
pub enum Order {
    Flat(Vec<u32>),
    Tree(Forest),
}

/// Filter, sort and (when `tree` and no filter) arrange by parent.
pub fn order(procs: &[Proc], needle_lower: &str, sort: (usize, SortDir), tree: bool) -> Order {
    let cmp = |a: &Proc, b: &Proc| {
        let o = proc::compare(sort.0, a, b);
        if sort.1 == SortDir::Desc {
            o.reverse()
        } else {
            o
        }
    };
    if tree && needle_lower.is_empty() {
        return Order::Tree(build_forest(procs, &cmp));
    }
    let mut v: Vec<&Proc> = procs
        .iter()
        .filter(|p| matches_filter(p, needle_lower))
        .collect();
    v.sort_by(|a, b| cmp(a, b));
    Order::Flat(v.into_iter().map(|p| p.pid).collect())
}

/// `(pid, parent in the view)` for every row in display order including
/// the children of collapsed nodes: equal shapes mean the same rows in
/// the same places.
pub fn shape(o: &Order) -> Vec<(u32, u32)> {
    match o {
        Order::Flat(v) => v.iter().map(|p| (*p, 0)).collect(),
        Order::Tree(f) => {
            let mut out = Vec::new();
            let mut stack: Vec<(u32, u32)> = f.roots.iter().rev().map(|p| (*p, 0)).collect();
            while let Some((p, parent)) = stack.pop() {
                out.push((p, parent));
                if let Some(c) = f.children.get(&p) {
                    stack.extend(c.iter().rev().map(|x| (*x, p)));
                }
            }
            out
        }
    }
}

/// The cell text of the Processes table.
#[derive(Default)]
pub struct ProcCells {
    pub map: HashMap<u64, Proc>,
}

impl TreeCells for ProcCells {
    fn cell(&self, key: u64, column: usize) -> Cell<'_> {
        let Some(p) = self.map.get(&key) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(&*p.name),
            1 => Cell::number(p.pid),
            2 => Cell::text(&*p.user),
            3 => Cell::text(p.state.to_string()),
            4 => Cell::text(format!("{:.1}", p.cpu)),
            5 => Cell::text(kib(p.mem_kb)),
            6 => Cell::number(p.threads),
            _ => Cell::text(&*p.cmdline),
        };
        match p.state {
            'Z' | 'X' => c.tone(Tone::Urgent),
            'T' | 't' => c.tone(Tone::Warning),
            _ => c,
        }
    }
}

pub type Data = TreeData<ProcCells>;

/// Remember which branches the user collapsed (everything else is
/// expanded, new branches included).
pub fn learn_collapsed(td: &Data, collapsed: &mut HashSet<u64>) {
    for row in 0..td.len() {
        if let Some(open) = td.expanded(row) {
            let key = td.key(row);
            if open {
                collapsed.remove(&key);
            } else {
                collapsed.insert(key);
            }
        }
    }
}

/// Replace the hierarchy and the data.
pub fn fill(td: &mut Data, o: &Order, collapsed: &HashSet<u64>, map: HashMap<u64, Proc>) {
    td.cells_mut().map = map;
    match o {
        Order::Flat(v) => {
            let nodes: Vec<TreeNode> = v.iter().map(|p| TreeNode::leaf(*p as u64)).collect();
            td.set_roots(&nodes);
        }
        Order::Tree(f) => {
            let node = |p: u32| {
                if f.children.get(&p).is_some_and(|c| !c.is_empty()) {
                    TreeNode::branch(p as u64)
                } else {
                    TreeNode::leaf(p as u64)
                }
            };
            let roots: Vec<TreeNode> = f.roots.iter().map(|p| node(*p)).collect();
            td.set_roots(&roots);
            let mut queue: Vec<u32> = f.roots.clone();
            let mut branches = Vec::new();
            let mut i = 0;
            while let Some(&p) = queue.get(i) {
                i += 1;
                if let Some(c) = f.children.get(&p).filter(|c| !c.is_empty()) {
                    let kids: Vec<TreeNode> = c.iter().map(|x| node(*x)).collect();
                    td.set_children(p as u64, &kids);
                    branches.push(p as u64);
                    queue.extend(c);
                }
            }
            for b in branches {
                if !collapsed.contains(&b) {
                    td.set_expanded_key(b, true);
                }
            }
        }
    }
}

/// Visible rows whose values differ between the data now in the table and
/// `new`, as ranges.
pub fn changed_rows(td: &Data, new: &HashMap<u64, Proc>) -> Vec<Range<usize>> {
    let old = &td.cells().map;
    let mut out: Vec<Range<usize>> = Vec::new();
    for row in 0..td.len() {
        let k = td.key(row);
        if old.get(&k) != new.get(&k) {
            match out.last_mut() {
                Some(r) if r.end == row => r.end = row + 1,
                _ => out.push(row..row + 1),
            }
        }
    }
    out
}

