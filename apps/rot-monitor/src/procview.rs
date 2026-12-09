//! What the Processes table shows: the order of the rows (flat or by
//! parent), their cells, and the in-place update that touches only the
//! rows whose values changed.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use rot_ui::{Cell, Rgba, SortDir, TableModel, TreeCells, TreeData, TreeNode};

use crate::fmt::kib;
use crate::proc::{self, Forest, Proc, build_forest, matches_filter};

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
pub struct ProcCells {
    pub map: HashMap<u64, Proc>,
    pub warning: Rgba,
    pub urgent: Rgba,
}

impl TreeCells for ProcCells {
    fn cell(&self, key: u64, column: usize) -> Cell {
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
            'Z' | 'X' => c.fg(self.urgent),
            'T' | 't' => c.fg(self.warning),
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
            while i < queue.len() {
                let p = queue[i];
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn p(pid: u32, ppid: u32, name: &str, cpu: f32) -> Proc {
        Proc {
            pid,
            start: 1,
            ppid,
            name: Arc::from(name),
            user: Arc::from("u"),
            uid: 1000,
            state: 'S',
            cpu,
            mem_kb: 100,
            pss: false,
            threads: 1,
            cmdline: Arc::from(name),
        }
    }

    fn sample() -> Vec<Proc> {
        vec![
            p(1, 0, "init", 0.0),
            p(2, 1, "alpha", 5.0),
            p(3, 1, "beta", 9.0),
            p(4, 2, "child", 1.0),
        ]
    }

    fn cells() -> ProcCells {
        ProcCells {
            map: HashMap::new(),
            warning: Rgba::rgb(0, 0, 0),
            urgent: Rgba::rgb(0, 0, 0),
        }
    }

    fn map(v: &[Proc]) -> HashMap<u64, Proc> {
        v.iter().map(|p| (p.pid as u64, p.clone())).collect()
    }

    #[test]
    fn flat_order_follows_sort_and_filter() {
        let v = sample();
        assert_eq!(
            order(&v, "", (4, SortDir::Desc), false),
            Order::Flat(vec![3, 2, 4, 1])
        );
        assert_eq!(
            order(&v, "", (0, SortDir::Asc), false),
            Order::Flat(vec![2, 3, 4, 1])
        );
        // A filter flattens the tree.
        assert_eq!(
            order(&v, "al", (1, SortDir::Asc), true),
            Order::Flat(vec![2])
        );
    }

    #[test]
    fn tree_shape_lists_children_after_their_parent() {
        let v = sample();
        let o = order(&v, "", (4, SortDir::Desc), true);
        assert_eq!(shape(&o), vec![(1, 0), (3, 1), (2, 1), (4, 2)]);
    }

    #[test]
    fn collapsed_branches_survive_a_rebuild_and_new_ones_open() {
        let v = sample();
        let o = order(&v, "", (1, SortDir::Asc), true);
        let mut td = Data::new(cells());
        let mut collapsed = HashSet::new();
        fill(&mut td, &o, &collapsed, map(&v));
        // init, alpha, child, beta: everything expanded.
        assert_eq!(td.len(), 4);
        // The user collapses alpha (pid 2).
        td.set_expanded_key(2, false);
        learn_collapsed(&td, &mut collapsed);
        assert_eq!(collapsed, HashSet::from([2]));
        assert_eq!(td.len(), 3);
        // A rebuild with a new process under init keeps alpha collapsed.
        let mut v2 = v.clone();
        v2.push(p(5, 1, "gamma", 0.0));
        fill(
            &mut td,
            &order(&v2, "", (1, SortDir::Asc), true),
            &collapsed,
            map(&v2),
        );
        assert_eq!(td.len(), 5 - 1);
        assert_eq!(td.expanded(td.row_of_key(2).unwrap()), Some(false));
        assert_eq!(td.expanded(td.row_of_key(1).unwrap()), Some(true));
    }

    #[test]
    fn only_changed_rows_are_reported_as_ranges() {
        let v = sample();
        let o = order(&v, "", (1, SortDir::Asc), false);
        let mut td = Data::new(cells());
        fill(&mut td, &o, &HashSet::new(), map(&v));
        let mut v2 = v.clone();
        assert!(changed_rows(&td, &map(&v2)).is_empty());
        v2[1].cpu = 50.0; // pid 2: row 1
        v2[2].mem_kb = 7; // pid 3: row 2
        v2[0].threads = 9; // pid 1: row 0
        assert_eq!(changed_rows(&td, &map(&v2)), vec![0..3]);
        v2[3].cpu = 3.0; // pid 4: row 3
        v2[2].mem_kb = 100;
        assert_eq!(changed_rows(&td, &map(&v2)), vec![0..2, 3..4]);
    }

    #[test]
    fn cells_show_the_values_and_colour_stopped_processes() {
        let mut c = cells();
        c.warning = Rgba {
            r: 1,
            g: 2,
            b: 3,
            a: 255,
        };
        let mut stopped = p(9, 1, "stopped", 12.34);
        stopped.state = 'T';
        stopped.mem_kb = 2048;
        c.map.insert(9, stopped);
        assert_eq!(c.cell(9, 0).text, "stopped");
        assert_eq!(c.cell(9, 4).text, "12.3");
        assert_eq!(c.cell(9, 5).text, "2.00 MiB");
        assert_eq!(c.cell(9, 3).fg, Some(c.warning));
        assert_eq!(c.cell(404, 0).text, "");
    }
}
