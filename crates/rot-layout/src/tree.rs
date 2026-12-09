//! Manual i3/sway-style layout trees.
//!
//! A [`Tree`] is a root [`Node`]; leaves are windows, containers are
//! weighted splits, tabs or stacks. Operations act relative to the tree's
//! focused leaf. Invariant after [`Tree::remove`]: no container on the
//! affected path is left with fewer than two children (single-child
//! containers created explicitly by [`Tree::split`] are kept until then).

use crate::WindowId;
use crate::geom::{Dir, Edges, Orient, PxRect, Rect};
use crate::layout::{Frame, NOGAP_BOTTOM, NOGAP_LEFT, NOGAP_RIGHT, NOGAP_TOP};

/// Minimum weight share a child keeps when resizing.
const MIN_SHARE: f64 = 0.05;

/// What a container does with its children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ContainerKind {
    /// Children share the area along the orientation, by weight.
    Split(Orient),
    /// One child visible; a strip of tab headers side by side on top.
    Tabbed,
    /// One child visible; one header row per child on top.
    Stacked,
}

impl ContainerKind {
    /// The axis along which directional moves walk this container's children.
    fn axis(self) -> Orient {
        match self {
            ContainerKind::Split(o) => o,
            ContainerKind::Tabbed => Orient::H,
            ContainerKind::Stacked => Orient::V,
        }
    }
}

/// A tree node.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A window.
    Leaf(WindowId),
    /// A container of at least one child.
    Container {
        /// Layout of the children.
        kind: ContainerKind,
        /// Children with their relative weights (splits only).
        children: Vec<(Node, f64)>,
        /// Index of the active child (shown in tabbed/stacked containers).
        active: usize,
    },
}

/// The first `depth` steps of `path` (all of it if `depth` is larger).
fn prefix(path: &[usize], depth: usize) -> &[usize] {
    path.get(..depth).unwrap_or(path)
}

impl Node {
    fn container(kind: ContainerKind, children: Vec<(Node, f64)>) -> Node {
        Node::Container {
            kind,
            children,
            active: 0,
        }
    }

    /// The leaf a header for this node names: the active descendant.
    fn active_leaf(&self) -> Option<WindowId> {
        match self {
            Node::Leaf(id) => Some(*id),
            Node::Container {
                children, active, ..
            } => children
                .get(*active)
                .or(children.last())?
                .0
                .active_leaf(),
        }
    }

    fn collect(&self, out: &mut Vec<WindowId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Container { children, .. } => children.iter().for_each(|c| c.0.collect(out)),
        }
    }

    fn find(&self, id: WindowId, path: &mut Vec<usize>) -> bool {
        match self {
            Node::Leaf(l) => *l == id,
            Node::Container { children, .. } => {
                for (i, c) in children.iter().enumerate() {
                    path.push(i);
                    if c.0.find(id, path) {
                        return true;
                    }
                    path.pop();
                }
                false
            }
        }
    }

    /// The node at `path`; `None` if the path leaves the tree.
    fn at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        match (path.split_first(), self) {
            (None, n) => Some(n),
            (Some((i, rest)), Node::Container { children, .. }) => {
                children.get_mut(*i)?.0.at_mut(rest)
            }
            (Some(_), _) => None,
        }
    }

    fn at(&self, path: &[usize]) -> Option<&Node> {
        match (path.split_first(), self) {
            (None, n) => Some(n),
            (Some((i, rest)), Node::Container { children, .. }) => children.get(*i)?.0.at(rest),
            (Some(_), _) => None,
        }
    }
}

/// Geometry parameters for arranging a tree.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct TreeParams {
    /// Gap between neighbouring cells, logical px.
    pub gaps_inner: f64,
    /// Gap at the area edge, logical px.
    pub gaps_outer: f64,
    /// No gaps when the tree has a single window.
    pub smart_gaps: bool,
    /// Height of a tab/stack header row, logical px.
    pub header_height: f64,
}

impl Default for TreeParams {
    fn default() -> Self {
        Self {
            gaps_inner: 3.0,
            gaps_outer: 3.0,
            smart_gaps: true,
            header_height: 20.0,
        }
    }
}

/// One window's cell in an arranged tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeWindow<R> {
    /// The window.
    pub id: WindowId,
    /// Its content rectangle (below any header strip).
    pub rect: R,
    /// False for inactive tabs/stack entries.
    pub visible: bool,
}

/// A tab or stack header to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header<R> {
    /// Header rectangle.
    pub rect: R,
    /// The window whose title the header shows (active leaf of that child).
    pub window: WindowId,
    /// True for the active tab/entry.
    pub active: bool,
    /// False when the header's container itself is hidden.
    pub visible: bool,
}

/// Result of [`Tree::arrange`]: windows in leaf order, then headers.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeLayout<R> {
    /// One entry per leaf, in tree order.
    pub windows: Vec<TreeWindow<R>>,
    /// Headers of tabbed and stacked containers.
    pub headers: Vec<Header<R>>,
}

/// An i3/sway-style manual layout tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    root: Option<Node>,
    focus: Option<WindowId>,
}

impl Tree {
    /// An empty tree.
    pub fn new() -> Self {
        Self::default()
    }

    /// The root node, if any.
    pub fn root(&self) -> Option<&Node> {
        self.root.as_ref()
    }

    /// The focused leaf (insertion and container operations act on it).
    pub fn focus(&self) -> Option<WindowId> {
        self.focus
    }

    /// Focus a leaf and make it the active child along its path.
    /// Returns false if `id` is not in the tree.
    pub fn set_focus(&mut self, id: WindowId) -> bool {
        let Some(path) = self.path(id) else {
            return false;
        };
        self.focus = Some(id);
        self.activate(&path);
        true
    }

    /// All leaves in tree order.
    pub fn leaves(&self) -> Vec<WindowId> {
        let mut out = Vec::new();
        if let Some(r) = &self.root {
            r.collect(&mut out);
        }
        out
    }

    /// True if `id` is a leaf of this tree.
    pub fn contains(&self, id: WindowId) -> bool {
        self.path(id).is_some()
    }

    fn path(&self, id: WindowId) -> Option<Vec<usize>> {
        let mut p = Vec::new();
        self.root.as_ref()?.find(id, &mut p).then_some(p)
    }

    fn activate(&mut self, path: &[usize]) {
        let Some(root) = self.root.as_mut() else {
            return;
        };
        for (d, &i) in path.iter().enumerate() {
            if let Some(Node::Container { active, .. }) = root.at_mut(prefix(path, d)) {
                *active = i;
            }
        }
    }

    /// Insert `id` after the focused leaf, in the same container, and focus
    /// it. An empty tree gets a leaf root; a lone leaf root becomes a
    /// horizontal split. No-op if already present.
    pub fn insert(&mut self, id: WindowId) {
        if self.contains(id) {
            return;
        }
        let leaf = Node::Leaf(id);
        let focus_path = self.focus.and_then(|f| self.path(f));
        match (self.root.take(), focus_path) {
            (None, _) => self.root = Some(leaf),
            (Some(Node::Leaf(old)), _) => {
                self.root = Some(Node::container(
                    ContainerKind::Split(Orient::H),
                    vec![(Node::Leaf(old), 1.0), (leaf, 1.0)],
                ));
            }
            (Some(mut root), path) => {
                let (parent, idx) = match path.as_deref().and_then(<[usize]>::split_last) {
                    Some((last, parent)) => (parent, last + 1),
                    None => (&[][..], usize::MAX),
                };
                if let Some(Node::Container { children, .. }) = root.at_mut(parent) {
                    let w = children.iter().map(|c| c.1).sum::<f64>() / children.len() as f64;
                    let at = idx.min(children.len());
                    children.insert(at, (leaf, if w > 0.0 { w } else { 1.0 }));
                }
                self.root = Some(root);
            }
        }
        self.set_focus(id);
    }

    /// Remove `id`, collapsing containers left with one child (and dropping
    /// empty ones). Focus moves to the nearest sibling. Returns false if absent.
    pub fn remove(&mut self, id: WindowId) -> bool {
        let Some(path) = self.path(id) else {
            return false;
        };
        self.detach(&path);
        if self.focus == Some(id) {
            self.focus = None;
            if let Some(root) = &self.root {
                // Nearest surviving node at the old position: the previous
                // sibling, else the next one.
                let mut node = root;
                for (d, &i) in path.iter().enumerate() {
                    let Node::Container { children, .. } = node else {
                        break;
                    };
                    let j = if d + 1 == path.len() {
                        i.saturating_sub(1)
                    } else {
                        i
                    };
                    let Some(next) = children.get(j).or(children.last()) else {
                        break;
                    };
                    node = &next.0;
                }
                if let Some(leaf) = node.active_leaf() {
                    self.set_focus(leaf);
                }
            }
        }
        true
    }

    /// Remove the node at `path`, collapsing upwards.
    fn detach(&mut self, path: &[usize]) -> Option<(Node, f64)> {
        if path.is_empty() {
            return self.root.take().map(|n| (n, 1.0));
        }
        let root = self.root.as_mut()?;
        let (&last, parent) = path.split_last()?;
        let mut parent = parent.to_vec();
        let removed = match root.at_mut(&parent)? {
            Node::Container {
                children, active, ..
            } => {
                let r = children.remove(last);
                if *active > last || *active >= children.len() {
                    *active = active.saturating_sub(1);
                }
                r
            }
            Node::Leaf(_) => return None,
        };
        loop {
            let root = self.root.as_mut()?;
            let Some(node) = root.at_mut(&parent) else {
                break;
            };
            let count = match node {
                Node::Container { children, .. } => children.len(),
                Node::Leaf(_) => break,
            };
            if count >= 2 {
                break;
            }
            if count == 1 {
                if let Node::Container { children, .. } = node
                    && let Some((only, _)) = children.pop()
                {
                    *node = only;
                }
                break;
            }
            // Empty container: remove it from its parent too.
            if parent.is_empty() {
                self.root = None;
                break;
            }
            let Some(idx) = parent.pop() else { break };
            if let Some(Node::Container {
                children, active, ..
            }) = root.at_mut(&parent)
            {
                children.remove(idx);
                *active = (*active).min(children.len().saturating_sub(1));
            }
        }
        Some(removed)
    }

    /// Move the focused leaf one step in `dir`: swap with its sibling if its
    /// container runs along that axis, otherwise move it out into the
    /// nearest ancestor that does, or wrap the root in a new split.
    /// Returns false when nothing changed.
    pub fn move_dir(&mut self, dir: Dir) -> bool {
        let Some(id) = self.focus else {
            return false;
        };
        let Some(path) = self.path(id) else {
            return false;
        };
        let (axis, fwd) = (dir.orient(), dir.forward());
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        for (depth, &idx) in path.iter().enumerate().rev() {
            let Some(Node::Container { kind, children, .. }) = root.at_mut(prefix(&path, depth))
            else {
                continue;
            };
            if kind.axis() != axis {
                continue;
            }
            let len = children.len();
            let target = if fwd { idx + 1 } else { idx.wrapping_sub(1) };
            if depth + 1 == path.len() {
                if target < len {
                    children.swap(idx, target);
                    self.set_focus(id);
                    return true;
                }
                continue;
            }
            // Leaf is nested under child `idx`: lift it out next to that child.
            let anc = prefix(&path, depth).to_vec();
            let before = len;
            let Some((leaf, _)) = self.detach(&path) else {
                return false;
            };
            // The ancestor survives the detach (it has another child).
            let Some(root) = self.root.as_mut() else {
                self.root = Some(leaf);
                self.set_focus(id);
                return true;
            };
            if let Some(Node::Container { children, .. }) = root.at_mut(&anc) {
                let shift = before - children.len();
                let pos = if fwd { idx + 1 - shift } else { idx };
                let w = children.iter().map(|c| c.1).sum::<f64>() / children.len() as f64;
                children.insert(pos.min(children.len()), (leaf, w));
            }
            self.set_focus(id);
            return true;
        }
        // No ancestor runs along the axis: wrap the root.
        if path.is_empty() {
            return false;
        }
        if let Some(Node::Container { kind, .. }) = &self.root
            && kind.axis() == axis
        {
            return false; // already at the edge of a matching root
        }
        let Some((leaf, _)) = self.detach(&path) else {
            return false;
        };
        let Some(old) = self.root.take() else {
            // It was the only window: nothing to wrap.
            self.root = Some(leaf);
            return false;
        };
        let children = if fwd {
            vec![(old, 1.0), (leaf, 1.0)]
        } else {
            vec![(leaf, 1.0), (old, 1.0)]
        };
        self.root = Some(Node::container(ContainerKind::Split(axis), children));
        self.set_focus(id);
        true
    }

    /// Prepare the focused leaf for a split along `orient`: if it is the
    /// only child of its container the container's orientation changes,
    /// otherwise the leaf is wrapped in a new single-child split so the next
    /// insert lands beside it.
    pub fn split(&mut self, orient: Orient) {
        self.change_parent(ContainerKind::Split(orient), true);
    }

    /// Change the kind (split orientation, tabbed, stacked) of the focused
    /// leaf's container.
    pub fn set_kind(&mut self, kind: ContainerKind) {
        self.change_parent(kind, false);
    }

    fn change_parent(&mut self, new_kind: ContainerKind, wrap: bool) {
        let Some(path) = self.focus.and_then(|f| self.path(f)) else {
            return;
        };
        let Some(root) = self.root.as_mut() else {
            return;
        };
        if let Some((_, parent)) = path.split_last()
            && let Some(Node::Container { kind, children, .. }) = root.at_mut(parent)
            && (!wrap || children.len() == 1)
        {
            *kind = new_kind;
            return;
        }
        let Some(node) = root.at_mut(&path) else {
            return;
        };
        let leaf = std::mem::replace(node, Node::Leaf(WindowId(0)));
        *node = Node::container(new_kind, vec![(leaf, 1.0)]);
    }

    /// Grow (positive `delta`) or shrink the focused leaf's nearest ancestor
    /// along `orient` by `delta` of that container's size, taking the space
    /// from the next sibling (the previous one for the last child). Each
    /// child keeps at least 5%. Returns false if no such container exists.
    pub fn resize(&mut self, orient: Orient, delta: f64) -> bool {
        let Some(path) = self.focus.and_then(|f| self.path(f)) else {
            return false;
        };
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        for (depth, &idx) in path.iter().enumerate().rev() {
            if let Some(Node::Container { kind, children, .. }) = root.at_mut(prefix(&path, depth))
                && *kind == ContainerKind::Split(orient)
                && children.len() > 1
            {
                let total: f64 = children.iter().map(|c| c.1).sum();
                let other = if idx + 1 < children.len() {
                    idx + 1
                } else {
                    idx - 1
                };
                let min = total * MIN_SHARE;
                let (Some(&(_, other_share)), Some(&(_, idx_share))) =
                    (children.get(other), children.get(idx))
                else {
                    continue;
                };
                let d = (delta * total)
                    .min(other_share - min)
                    .max(min - idx_share);
                if let Some(c) = children.get_mut(idx) {
                    c.1 += d;
                }
                if let Some(c) = children.get_mut(other) {
                    c.1 -= d;
                }
                return true;
            }
        }
        false
    }

    /// Arrange in logical coordinates.
    pub fn arrange(&self, area: Rect, params: &TreeParams) -> TreeLayout<Rect> {
        let frame = self.frame(area, params);
        self.walk_all(params, frame, |e, ng| frame.logical(e, ng))
    }

    /// Arrange in physical pixels at `scale` (see [`crate::arrange_px`]).
    pub fn arrange_px(&self, area: Rect, params: &TreeParams, scale: f64) -> TreeLayout<PxRect> {
        let frame = self.frame(area, params);
        self.walk_all(params, frame, |e, ng| frame.px(e, ng, scale))
    }

    pub(crate) fn frame(&self, area: Rect, params: &TreeParams) -> Frame {
        let single = matches!(self.root, Some(Node::Leaf(_)));
        if params.smart_gaps && single {
            Frame::new(area, 0.0, 0.0)
        } else {
            Frame::new(area, params.gaps_outer.max(0.0), params.gaps_inner.max(0.0))
        }
    }

    pub(crate) fn walk_all<R>(
        &self,
        params: &TreeParams,
        frame: Frame,
        finish: impl Fn(Edges, u8) -> R,
    ) -> TreeLayout<R> {
        let mut out = TreeLayout {
            windows: Vec::new(),
            headers: Vec::new(),
        };
        if let Some(root) = &self.root {
            let mut sink = |item: Item| match item {
                Item::Window(id, e, ng, visible) => out.windows.push(TreeWindow {
                    id,
                    rect: finish(e, ng),
                    visible,
                }),
                Item::Header(window, e, ng, active, visible) => out.headers.push(Header {
                    rect: finish(e, ng),
                    window,
                    active,
                    visible,
                }),
            };
            walk(
                root,
                frame.inner,
                None,
                true,
                params.header_height.max(0.0),
                &mut sink,
            );
        }
        out
    }
}

pub(crate) enum Item {
    Window(WindowId, Edges, u8, bool),
    Header(WindowId, Edges, u8, bool, bool),
}

/// Emit cells for `node` within `e`. `attach` is a y edge that abuts a
/// header above (no gap there).
fn walk(
    node: &Node,
    e: Edges,
    attach: Option<f64>,
    visible: bool,
    hh: f64,
    sink: &mut impl FnMut(Item),
) {
    let top = |c: &Edges| if attach == Some(c.y0) { NOGAP_TOP } else { 0 };
    match node {
        Node::Leaf(id) => sink(Item::Window(*id, e, top(&e), visible)),
        Node::Container {
            kind: ContainerKind::Split(o),
            children,
            ..
        } => {
            let total: f64 = children.iter().map(|c| c.1.max(0.0)).sum();
            let mut acc = 0.0;
            for (i, (child, w)) in children.iter().enumerate() {
                let from = acc;
                acc += w.max(0.0);
                let to = if i + 1 == children.len() { total } else { acc };
                let c = e.slice_weighted(*o, from, to, total);
                walk(child, c, attach, visible, hh, sink);
            }
        }
        Node::Container {
            kind,
            children,
            active,
        } => {
            let n = children.len();
            let active = (*active).min(n - 1);
            let rows = if *kind == ContainerKind::Stacked {
                n
            } else {
                1
            };
            let strip_bottom = (e.y0 + hh * rows as f64).min(e.y1);
            let (strip, content) = e.split_at(Orient::V, strip_bottom);
            for (i, (child, _)) in children.iter().enumerate() {
                let (cell, mut ng) = if *kind == ContainerKind::Tabbed {
                    let mut ng = NOGAP_BOTTOM;
                    if i > 0 {
                        ng |= NOGAP_LEFT;
                    }
                    if i + 1 < n {
                        ng |= NOGAP_RIGHT;
                    }
                    (strip.slice(Orient::H, i, n), ng)
                } else {
                    let mut ng = NOGAP_BOTTOM;
                    if i > 0 {
                        ng |= NOGAP_TOP;
                    }
                    (strip.slice(Orient::V, i, n), ng)
                };
                ng |= top(&cell);
                if let Some(leaf) = child.active_leaf() {
                    sink(Item::Header(leaf, cell, ng, i == active, visible));
                }
            }
            for (i, (child, _)) in children.iter().enumerate() {
                walk(
                    child,
                    content,
                    Some(strip_bottom),
                    visible && i == active,
                    hh,
                    sink,
                );
            }
        }
    }
}

impl Tree {
    /// Number of leaves.
    pub fn len(&self) -> usize {
        self.leaves().len()
    }

    /// True if the tree has no leaves.
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// The node at a path of child indices (for inspection and tests).
    pub fn node(&self, path: &[usize]) -> Option<&Node> {
        self.root.as_ref()?.at(path)
    }
}
