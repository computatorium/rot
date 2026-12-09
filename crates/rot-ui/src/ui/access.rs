//! Accessibility.

use super::*;

impl Ui {
    // ── accessibility ───────────────────────────────────────────────────

    /// Whether the accessibility tree changed since the last export.
    pub fn take_access_dirty(&mut self) -> bool {
        std::mem::take(&mut self.a11y_dirty)
    }

    /// Export the tree for accessibility (pre-order, root first).
    pub fn access_tree(&mut self) -> Vec<AccessNode> {
        self.layout();
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                let mut access = n.widget.access();
                access.disabled |= self.is_disabled(id);
                let shown: Vec<WidgetId> = n
                    .children
                    .iter()
                    .copied()
                    .filter(|c| self.is_shown(*c))
                    .collect();
                out.push(AccessNode {
                    id,
                    children: shown.clone(),
                    access,
                    bounds: n.bounds,
                    focusable: n.widget.focusable(),
                });
                stack.extend(shown.iter().rev());
            }
        }
        out
    }

    /// Assistive technology asked to activate a widget: it gets the
    /// keyboard activation (Space), the one path every control implements.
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
