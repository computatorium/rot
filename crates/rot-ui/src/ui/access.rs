use super::*;

#[derive(Default)]
pub(super) struct AccessQueue {
    nodes: Vec<WidgetId>,

    pub(super) all: bool,

    pub(super) focus: bool,
}

#[derive(Clone, Debug)]
pub struct AccessDelta {
    pub nodes: Vec<AccessNode>,
    pub focus: Option<WidgetId>,
}

impl Ui {
    pub(super) fn mark_access(&mut self, id: WidgetId) {
        let Some(n) = self.node_mut(id) else { return };
        if !n.access_dirty {
            n.access_dirty = true;
            self.access.nodes.push(id);
        }
    }

    pub(super) fn mark_access_subtree(&mut self, id: WidgetId) {
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            self.mark_access(i);
            if let Some(n) = self.node(i) {
                stack.extend(n.children.iter().copied());
            }
        }
    }

    pub fn access_pending(&self) -> bool {
        self.access.all || self.access.focus || !self.access.nodes.is_empty()
    }

    pub fn reset_access(&mut self) {
        self.access.all = false;
        self.access.focus = false;
        self.access.nodes.clear();
        for s in &mut self.slots {
            if let Some(n) = &mut s.node {
                n.access_dirty = false;
            }
        }
    }

    pub fn take_access(&mut self) -> Option<AccessDelta> {
        if !self.access_pending() {
            return None;
        }

        self.layout();
        let focus_moved = std::mem::take(&mut self.access.focus);
        let nodes = if self.access.all {
            let tree = self.access_tree();
            self.reset_access();
            tree
        } else {
            let ids = std::mem::take(&mut self.access.nodes);
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(n) = self.node_mut(id) {
                    n.access_dirty = false;
                }
                if self.reachable(id)
                    && let Some(a) = self.access_node(id)
                {
                    out.push(a);
                }
            }
            out
        };
        if nodes.is_empty() && !focus_moved {
            return None;
        }
        Some(AccessDelta {
            nodes,
            focus: self.focus,
        })
    }

    fn reachable(&self, id: WidgetId) -> bool {
        let mut at = Some(id);
        while let Some(i) = at {
            match self.node(i) {
                Some(n) if n.shown => at = n.parent,
                _ => return false,
            }
        }
        true
    }

    fn access_node(&self, id: WidgetId) -> Option<AccessNode> {
        let n = self.node(id)?;
        let mut access = n.widget.access();
        access.disabled |= self.is_disabled(id);
        Some(AccessNode {
            id,
            children: n
                .children
                .iter()
                .copied()
                .filter(|c| self.is_shown(*c))
                .collect(),
            access,
            bounds: n.bounds,
            focusable: n.widget.focusable(),
        })
    }

    pub fn access_tree(&mut self) -> Vec<AccessNode> {
        self.layout();
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(a) = self.access_node(id) {
                stack.extend(a.children.iter().rev());
                out.push(a);
            }
        }
        out
    }

    pub fn activate(&mut self, id: WidgetId) {
        if self.node(id).is_some() {
            self.deliver(id, &Input::Key(KeyPress::new(Key::Space)));
        }
    }

    pub(super) fn click_time_ok(&self, t: u32) -> bool {
        self.last_click_time
            .is_some_and(|lt| t.wrapping_sub(lt) <= MULTI_CLICK_MS)
    }
}
