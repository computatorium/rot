use std::collections::HashMap;
use std::ops::Range;

use crate::proc::{self, Forest, Proc, build_forest};
use rot_core::fmt::kib;
use rot_ui::{Cell, Field, Finder, SortDir, TableModel, Tone, TreeCells, TreeData, TreeNode};

#[derive(Debug, PartialEq, Eq)]
pub enum Order {
    Flat(Vec<u32>),
    Tree(Forest),
}

pub type Marks = HashMap<u64, Vec<Range<usize>>>;

pub fn order(procs: &[Proc], query: &str, sort: (usize, SortDir), tree: bool) -> (Order, Marks) {
    let cmp = |a: &Proc, b: &Proc| {
        let o = proc::compare(sort.0, a, b);
        if sort.1 == SortDir::Desc {
            o.reverse()
        } else {
            o
        }
    };
    if tree && !Finder::is_query(query) {
        return (Order::Tree(build_forest(procs, &cmp)), Marks::new());
    }
    let mut finder = Finder::new();
    for p in procs {
        let pid = p.pid.to_string();
        finder.add([
            (Field::Title, &*p.name),
            (Field::Keywords, &*p.user),
            (Field::Keywords, pid.as_str()),
            (Field::Description, &*p.cmdline),
        ]);
    }
    let mut marks = Marks::new();
    let mut v: Vec<&Proc> = Vec::new();
    for f in finder.run(query) {
        if let Some(p) = procs.get(f.item) {
            if !f.marks.is_empty() {
                marks.insert(p.pid as u64, f.marks);
            }
            v.push(p);
        }
    }
    v.sort_by(|a, b| cmp(a, b));
    (Order::Flat(v.into_iter().map(|p| p.pid).collect()), marks)
}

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

#[derive(Default)]
pub struct ProcCells {
    pub map: HashMap<u64, Proc>,
    pub marks: Marks,
}

impl TreeCells for ProcCells {
    fn cell(&self, key: u64, column: usize) -> Cell<'_> {
        let Some(p) = self.map.get(&key) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(&*p.name).marks(self.marks.get(&key).cloned().unwrap_or_default()),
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

pub fn fill(td: &mut Data, o: &Order, map: HashMap<u64, Proc>, marks: Marks) {
    td.cells_mut().map = map;
    td.cells_mut().marks = marks;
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
                td.set_expanded_key(b, true);
            }
        }
    }
}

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
