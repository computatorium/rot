//! Nodes and the arena.

use taffy::Cache;

use super::*;

/// What is stale on a node. Invariant: any bit set on a node sets
/// [`Dirty::BELOW`] on every ancestor, so a pass from the root reaches
/// exactly the dirty nodes; [`Dirty::LAYOUT`] also means the constraint
/// caches of the node and all its ancestors are cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Dirty(u8);

impl Dirty {
    /// The style (or chrome) must be rebuilt from the layout description.
    pub(super) const STYLE: Dirty = Dirty(1);
    /// The intrinsic size may have changed: caches are cleared.
    pub(super) const LAYOUT: Dirty = Dirty(2);
    /// Position or scroll only: boxes are placed again, nothing is measured.
    pub(super) const PLACE: Dirty = Dirty(4);
    /// Some descendant carries a bit.
    pub(super) const BELOW: Dirty = Dirty(8);

    pub(super) fn has(self, d: Dirty) -> bool {
        self.0 & d.0 != 0
    }
    pub(super) fn any(self) -> bool {
        self.0 != 0
    }
    pub(super) fn set(&mut self, d: Dirty) {
        self.0 |= d.0;
    }
    pub(super) fn clear(&mut self, d: Dirty) {
        self.0 &= !d.0;
    }
}

pub(super) struct Node {
    pub(super) parent: Option<WidgetId>,
    pub(super) children: Vec<WidgetId>,
    pub(super) layout: Layout,
    pub(super) look: Option<LookOverride>,
    pub(super) widget: Box<dyn Widget>,
    pub(super) bounds: Bounds,
    pub(super) px: PxRect,
    /// Effective clip from scrolling ancestors (physical).
    pub(super) clip: PxRect,
    /// The engine's description of this node ([`crate::layout::style_of`]),
    /// rebuilt when [`Dirty::STYLE`] is set.
    pub(super) style: taffy::Style,
    /// Space and minimum the widget keeps for its own drawing.
    pub(super) chrome: Chrome,
    /// Constraint cache: answers per (available space, known size).
    pub(super) cache: Cache,
    /// Unrounded box relative to the parent, as the engine last set it.
    pub(super) local: taffy::Layout,
    /// Padding above the content (layout padding plus chrome): where a
    /// leaf's baseline starts below its box top.
    pub(super) pad_top: f32,
    pub(super) dirty: Dirty,
    /// Takes part in layout: not hidden and on the shown page of its
    /// parent. (Its ancestors' own flags are combined when placing, so a
    /// page switch needs to restyle only the page roots.)
    pub(super) shown: bool,
    /// Vertical scroll offset (`Arrange::Scroll`), as set by wheel, bar,
    /// focus or the app; clamped to the content when placed.
    pub(super) scroll: f32,
    /// The scroll offset the children were last placed with.
    pub(super) placed_scroll: f32,
    /// Scrollable content height: viewport plus the reachable range.
    pub(super) content_h: f32,
    pub(super) tooltip: Option<String>,
    /// Takes no input and paints muted (with its subtree).
    pub(super) disabled: bool,
    /// Form field name ([`Ui::set_name`], dialog results).
    pub(super) name: Option<String>,
    /// Takes no space and is not painted, hit, focused or exported.
    pub(super) hidden: bool,
    /// MIME types dropped data may have, most wanted first
    /// ([`Ui::accept_drops`]).
    pub(super) drops: Vec<String>,
    /// Queued for the next incremental accessibility update
    /// ([`Ui::mark_access`]).
    pub(super) access_dirty: bool,
    /// Whether the last placement showed it: a change of this (a page
    /// switch, hide, show) changes its parent's child list.
    pub(super) access_shown: bool,
    /// Queued for [`Widget::changed`] ([`Ui::touch`]).
    pub(super) touched: bool,
}

pub(super) struct Slot {
    pub(super) generation: u32,
    pub(super) node: Option<Node>,
}

impl Ui {
    // ── tree ────────────────────────────────────────────────────────────

    pub(super) fn insert_node(
        &mut self,
        parent: Option<WidgetId>,
        index: Option<usize>,
        w: Box<dyn Widget>,
        layout: Layout,
    ) -> WidgetId {
        let global = w.wants_global_keys();
        let native = w.native_surface();
        let node = Node {
            parent,
            children: Vec::new(),
            layout,
            look: None,
            widget: w,
            bounds: Bounds::default(),
            px: PxRect::default(),
            clip: PxRect::default(),
            style: taffy::Style::DEFAULT,
            chrome: Chrome::default(),
            cache: Cache::new(),
            local: taffy::Layout::new(),
            pad_top: 0.0,
            dirty: Dirty::default(),
            shown: true,
            scroll: 0.0,
            placed_scroll: 0.0,
            content_h: 0.0,
            tooltip: None,
            disabled: false,
            name: None,
            hidden: false,
            drops: Vec::new(),
            access_dirty: false,
            access_shown: false,
            touched: false,
        };
        let id = if let Some(i) = self.free.pop() {
            let generation = self.slots.get_mut(i as usize).map_or(0, |s| {
                s.generation += 1;
                s.node = Some(node);
                s.generation
            });
            WidgetId {
                index: i,
                generation,
            }
        } else {
            self.slots.push(Slot {
                generation: 0,
                node: Some(node),
            });
            WidgetId {
                index: (self.slots.len() - 1) as u32,
                generation: 0,
            }
        };
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            let at = index.map_or(pn.children.len(), |i| i.min(pn.children.len()));
            pn.children.insert(at, id);
        }
        if global {
            self.global_keys.push(id);
        }
        if native {
            self.native.push((id, None));
        }
        self.mark_access(id);
        self.touch(id);
        if let Some(p) = parent {
            self.mark_access(p);
        }
        // The new node needs a style, and its parent's cache, chrome and
        // child rules (indexes shifted) are stale.
        self.mark(id, Dirty::STYLE);
        self.invalidate(id);
        if let Some(p) = parent {
            self.relayout(p);
        }
        id
    }

    pub(super) fn node(&self, id: WidgetId) -> Option<&Node> {
        let s = self.slots.get(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_ref()
    }

    pub(super) fn node_mut(&mut self, id: WidgetId) -> Option<&mut Node> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_mut()
    }

    pub fn root(&self) -> WidgetId {
        self.root
    }

    /// Add `w` as the last child of `parent`.
    pub fn add<W: Widget>(&mut self, parent: impl Into<WidgetId>, w: W, layout: Layout) -> Id<W> {
        Id::new(self.insert_node(Some(parent.into()), None, Box::new(w), layout))
    }

    /// Add `w` as child number `index` of `parent` (the end when `index` is
    /// past it): a page inserted at the position of its new tab.
    pub fn insert<W: Widget>(
        &mut self,
        parent: impl Into<WidgetId>,
        index: usize,
        w: W,
        layout: Layout,
    ) -> Id<W> {
        Id::new(self.insert_node(Some(parent.into()), Some(index), Box::new(w), layout))
    }

    /// Remove a node and its subtree.
    pub fn remove(&mut self, id: impl Into<WidgetId>) {
        let id = id.into();
        if id == self.root {
            return;
        }
        let Some(n) = self.node(id) else { return };
        let (parent, px) = (n.parent, n.px);
        // Focus inside the removed subtree moves to the nearest focusable
        // neighbour (after it, else before it) instead of nowhere.
        let heir = self.focus.and_then(|f| {
            let mut sub = vec![id];
            let mut k = 0;
            while let Some(&at) = sub.get(k) {
                if let Some(n) = self.node(at) {
                    sub.extend(n.children.iter().copied());
                }
                k += 1;
            }
            if !sub.contains(&f) {
                return None;
            }
            let chain = self.focus_chain();
            let pos = chain.iter().position(|c| *c == f)?;
            let (before, after) = chain.split_at(pos);
            after
                .iter()
                .skip(1)
                .chain(before.iter().rev())
                .find(|c| !sub.contains(c))
                .copied()
        });
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            pn.children.retain(|c| *c != id);
        }
        self.damage.add(px);
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            if let Some(n) = self
                .slots
                .get_mut(i.index as usize)
                .and_then(|s| s.node.take())
            {
                stack.extend(n.children);
                self.free.push(i.index);
            }
            for r in [&mut self.focus, &mut self.hover] {
                if *r == Some(i) {
                    *r = None;
                }
            }
            if self.capture.is_some_and(|(c, _)| c == i) {
                self.capture = None;
            }
            self.forget_widget(i);
            self.global_keys.retain(|g| *g != i);
            if self.native.iter().any(|(n, _)| *n == i) {
                self.native.retain(|(n, _)| *n != i);
                self.surfaces.push(SurfaceRequest::RemoveVideo(i));
            }
            if self.popup_owners.contains(&i) {
                self.popup_owners.retain(|o| *o != i);
                self.surfaces.push(SurfaceRequest::ClosePopupsOf(i));
            }
        }
        if let Some(h) = heir
            && self.focus.is_none()
        {
            self.set_focus(Some(h));
        }
        if let Some(p) = parent {
            self.relayout(p);
            self.mark_access(p);
        }
        self.order_stale = true;
    }

    pub fn children(&self, id: impl Into<WidgetId>) -> &[WidgetId] {
        self.node(id.into()).map_or(&[], |n| &n.children)
    }

    pub fn get<W: Widget>(&self, id: Id<W>) -> Option<&W> {
        let any: &dyn Any = self.node(id.id)?.widget.as_ref();
        any.downcast_ref()
    }

    /// Change a widget through `f`, which says what changed: `bool` for
    /// widget setters (true: size and looks may have changed), or a
    /// [`Change`] to repaint without re-measuring. Only a change costs
    /// anything: periodic updates with equal values are free.
    pub fn update<W: Widget, C: Into<Change>>(
        &mut self,
        id: Id<W>,
        f: impl FnOnce(&mut W) -> C,
    ) -> bool {
        let Some(n) = self.node_mut(id.id) else {
            return false;
        };
        let any: &mut dyn Any = n.widget.as_mut();
        let Some(w) = any.downcast_mut::<W>() else {
            return false;
        };
        match f(w).into() {
            Change::None => return false,
            Change::Paint => {}
            Change::Layout => self.relayout(id.id),
        }
        self.mark_access(id.id);
        self.touch(id.id);
        self.damage_node(id.id);
        true
    }

    /// Mutable access; the node is always re-measured and repainted (use
    /// [`Ui::update`] when the change may be a no-op).
    pub fn get_mut<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.mark_access(id.id);
        self.touch(id.id);
        let n = self.node_mut(id.id)?;
        let (px, clip) = (n.px, n.clip);
        self.damage.add(px.intersect(&clip));
        self.relayout(id.id);
        let n = self.node_mut(id.id)?;
        let any: &mut dyn Any = n.widget.as_mut();
        any.downcast_mut()
    }

    /// Mutable access that damages nothing and does not re-layout: for
    /// partial updates followed by [`Ui::damage_bounds`].
    pub fn get_mut_quiet<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.mark_access(id.id);
        self.touch(id.id);
        let any: &mut dyn Any = self.node_mut(id.id)?.widget.as_mut();
        any.downcast_mut()
    }

    pub fn layout_of(&self, id: impl Into<WidgetId>) -> Option<Layout> {
        self.node(id.into()).map(|n| n.layout)
    }

    pub fn set_layout(&mut self, id: impl Into<WidgetId>, l: Layout) {
        let id = id.into();
        if let Some(n) = self.node_mut(id)
            && n.layout != l
        {
            n.layout = l;
            self.relayout(id);
        }
    }

    /// Per-instance appearance change (behaviour untouched).
    pub fn set_look(&mut self, id: impl Into<WidgetId>, o: LookOverride) {
        let id = id.into();
        if let Some(n) = self.node_mut(id) {
            n.look = Some(o);
            self.relayout(id);
            self.damage_node(id);
        }
    }

    /// Disable or enable a widget and its subtree: no input, out of the
    /// focus chain, painted muted.
    pub fn set_disabled(&mut self, id: impl Into<WidgetId>, disabled: bool) {
        let id = id.into();
        let Some(n) = self.node_mut(id) else { return };
        if n.disabled == disabled {
            return;
        }
        n.disabled = disabled;
        // Disabled is inherited: the whole subtree's export changes.
        self.mark_access_subtree(id);
        self.order_stale = true;
        self.damage_node(id);
        if disabled
            && let Some(f) = self.focus
            && self.is_disabled(f)
        {
            self.set_focus(None);
        }
    }

    /// Hide or show a widget and its subtree: a hidden node takes no space
    /// and is not painted, hit, focused or exported; its state is kept.
    pub fn set_hidden(&mut self, id: impl Into<WidgetId>, hidden: bool) {
        let id = id.into();
        if let Some(n) = self.node_mut(id)
            && n.hidden != hidden
        {
            n.hidden = hidden;
            self.mark(id, Dirty::STYLE);
        }
    }

    /// Takes part in layout: not hidden and on its parent's shown page
    /// (the walk from the root decides about ancestors).
    pub(super) fn is_shown(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.shown)
    }

    /// Disabled itself or through an ancestor.
    pub fn is_disabled(&self, id: impl Into<WidgetId>) -> bool {
        let mut at = Some(id.into());
        while let Some(i) = at {
            let Some(n) = self.node(i) else { return false };
            if n.disabled {
                return true;
            }
            at = n.parent;
        }
        false
    }

    /// Name a form widget: its [`Widget::form_value`] is reported under
    /// `name` by [`Ui::form_values`] (and in dialog results).
    pub fn set_name(&mut self, id: impl Into<WidgetId>, name: impl Into<String>) {
        if let Some(n) = self.node_mut(id.into()) {
            n.name = Some(name.into());
        }
    }

    /// The widget named `name`, if any.
    pub fn named(&self, name: &str) -> Option<WidgetId> {
        self.slots.iter().enumerate().find_map(|(i, s)| {
            let n = s.node.as_ref()?;
            (n.name.as_deref() == Some(name)).then_some(WidgetId {
                index: i as u32,
                generation: s.generation,
            })
        })
    }

    /// Values of all named widgets, in tree order.
    pub fn form_values(&self) -> Vec<(String, crate::dialog::Value)> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if let (Some(name), Some(v)) = (&n.name, n.widget.form_value()) {
                    out.push((name.clone(), v));
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    /// Logical bounds of a node from the last layout.
    pub fn bounds(&self, id: impl Into<WidgetId>) -> Option<Bounds> {
        self.node(id.into()).map(|n| n.bounds)
    }
}
