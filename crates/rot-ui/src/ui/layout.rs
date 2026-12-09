//! The layout engine: taffy's flexbox, grid and caching over this arena.
//!
//! One tree, no copy: taffy runs on [`LayoutTree`], a borrowed view of the
//! node slots, through its low-level traits. A leaf's size comes from
//! [`Widget::measure`]; everything else is taffy.
//!
//! The passes, in order, each skipped when nothing is
//! dirty for it:
//!
//! 1. **Sync** rebuilds the style (and chrome) of nodes marked
//!    [`Dirty::STYLE`]; a style that came out equal changes nothing.
//! 2. **Invalidate** happens at the moment of a change: [`Ui::invalidate`]
//!    clears the constraint cache of the node and every ancestor and sets
//!    [`Dirty::LAYOUT`] on them.
//! 3. **Compute** runs taffy from the root only if [`Dirty::LAYOUT`] is set
//!    there; clean subtrees answer from their caches.
//! 4. **Place** walks only nodes carrying [`Dirty::PLACE`] (the engine moved
//!    them, or a scroll offset changed) and their descendants when a box
//!    moved: absolute edges, pixel snapping, clips, damage. Scrolling runs
//!    this pass alone.
//!
//! Edges stay shared: a child's far edge is `origin + (x + w)`, which is
//! exactly the next sibling's `origin + x` when taffy placed them
//! back to back, so both snap to one physical pixel at every scale.

use taffy::Size as TSize;
use taffy::{
    AvailableSpace, CacheTree, Display, LayoutFlexboxContainer, LayoutGridContainer, LayoutInput,
    LayoutOutput, LayoutPartialTree, Line, NodeId, RequestedAxis, RunMode, SizingMode, Style,
    TraversePartialTree, compute_cached_layout, compute_flexbox_layout, compute_grid_layout,
    compute_hidden_layout, compute_leaf_layout,
};

use super::tree::{Dirty, Node, Slot};
use super::*;
use crate::layout::{StyleCx, style_of};
use crate::widget::{Avail, Chrome, Constraint, MeasureCx};

/// Taffy's view of a [`Ui`]: the node slots plus what measuring needs.
/// Built per pass from disjoint fields of the `Ui`, so widgets measured
/// here can never reach the `Ui` itself.
pub(super) struct LayoutTree<'a> {
    slots: &'a mut [Slot],
    theme: &'a Theme,
    text: &'a mut TextSystem,
    scale: f32,
    rtl: bool,
    /// Style of a node that is gone (never reached through live children).
    fallback: Style,
}

fn slot_node(slots: &[Slot], id: usize) -> Option<&Node> {
    slots.get(id)?.node.as_ref()
}

fn slot_node_mut(slots: &mut [Slot], id: usize) -> Option<&mut Node> {
    slots.get_mut(id)?.node.as_mut()
}

/// Set `bits` on node `id` and [`Dirty::BELOW`] on its ancestors.
fn mark_slots(slots: &mut [Slot], id: usize, bits: Dirty) {
    let mut at = match slot_node_mut(slots, id) {
        Some(n) => {
            n.dirty.set(bits);
            n.parent
        }
        None => return,
    };
    while let Some(p) = at {
        let Some(n) = slot_node_mut(slots, p.index as usize) else {
            return;
        };
        if n.dirty.has(Dirty::BELOW) {
            return;
        }
        n.dirty.set(Dirty::BELOW);
        at = n.parent;
    }
}

/// Clear the caches of node `id` and all its ancestors and flag them
/// [`Dirty::LAYOUT`] (the ancestors also [`Dirty::BELOW`]). Always walks to
/// the root: a cache refilled by an intrinsic query since the last change
/// must not survive.
fn invalidate_slots(slots: &mut [Slot], id: usize) {
    let mut at = Some(id);
    let mut below = false;
    while let Some(i) = at {
        let Some(n) = slot_node_mut(slots, i) else {
            return;
        };
        n.cache.clear();
        n.dirty.set(Dirty::LAYOUT);
        if below {
            n.dirty.set(Dirty::BELOW);
        }
        below = true;
        at = n.parent.map(|p| p.index as usize);
    }
}

pub(super) struct ChildIter<'a>(std::slice::Iter<'a, WidgetId>);

impl Iterator for ChildIter<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        self.0.next().map(|c| NodeId::from(c.index as usize))
    }
}

impl<'a> LayoutTree<'a> {
    pub(super) fn new(
        slots: &'a mut [Slot],
        g: &'a mut Guards<'_>,
        scale: f32,
        rtl: bool,
    ) -> LayoutTree<'a> {
        LayoutTree {
            slots,
            theme: &g.theme,
            text: &mut g.text,
            scale,
            rtl,
            fallback: Style::DEFAULT,
        }
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        slot_node(self.slots, usize::from(id))
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        slot_node_mut(self.slots, usize::from(id))
    }

    fn style(&self, id: NodeId) -> &Style {
        self.node(id).map_or(&self.fallback, |n| &n.style)
    }

    // ── pass 1: sync ────────────────────────────────────────────────────

    /// Rebuild the styles of every node marked [`Dirty::STYLE`] under `root`
    /// (the root fills `size`).
    pub(super) fn sync(&mut self, root: WidgetId, size: (f32, f32)) {
        let id = root.index as usize;
        let Some(n) = slot_node(self.slots, id) else {
            return;
        };
        let (own, below) = (n.dirty.has(Dirty::STYLE), n.dirty.has(Dirty::BELOW));
        if own {
            self.restyle(id, None, Some(size), true);
        }
        if own || below {
            self.sync_children(id, own);
        }
    }

    /// Restyle the children of `id` that need it: all of them when `id`
    /// itself was restyled (its arrangement or widget may have changed what
    /// it asks of them), else the ones marked. Then descend.
    fn sync_children(&mut self, id: usize, restyled: bool) {
        // Indexed, not cloned: restyling never changes a child list.
        for i in 0.. {
            let Some(c) = slot_node(self.slots, id).and_then(|n| n.children.get(i).copied()) else {
                break;
            };
            let ci = c.index as usize;
            let Some(cn) = slot_node(self.slots, ci) else {
                continue;
            };
            let own = cn.dirty.has(Dirty::STYLE);
            if own || restyled {
                self.restyle(ci, Some((id, i)), None, own);
            }
            let below = slot_node(self.slots, ci).is_some_and(|n| n.dirty.has(Dirty::BELOW));
            if own || below {
                self.sync_children(ci, own);
            }
        }
    }

    /// Recompute node `id`'s style from its layout, its widget's say, its
    /// parent's arrangement and `child_index` there. `chrome`: ask the
    /// widget for its chrome again (it only changes when the node itself
    /// was marked).
    fn restyle(
        &mut self,
        id: usize,
        parent: Option<(usize, usize)>,
        fill: Option<(f32, f32)>,
        chrome: bool,
    ) {
        // The widget's chrome first: its arrangement may read what it set.
        if chrome {
            let has_children = slot_node(self.slots, id).is_some_and(|n| !n.children.is_empty());
            let c = if has_children {
                self.chrome_of(id)
            } else {
                Chrome::default()
            };
            if let Some(n) = slot_node_mut(self.slots, id) {
                n.chrome = c;
            }
        }
        let mut layout = match slot_node(self.slots, id) {
            Some(n) => n.layout,
            None => return,
        };
        let (arrange, hidden_by_parent) = match parent {
            Some((p, i)) => match slot_node(self.slots, p) {
                Some(pn) => {
                    pn.widget.child_layout(i, &mut layout);
                    (Some(pn.layout.arrange), !pn.widget.child_shown(i))
                }
                None => (None, false),
            },
            None => (None, false),
        };
        if let Some(n) = slot_node(self.slots, id) {
            n.widget.arrange(&mut layout);
        }
        let scrollbar = if layout.arrange == Arrange::Scroll {
            self.scrollbar_gutter(id)
        } else {
            0.0
        };
        let metrics = self.theme.metrics;
        let Some(n) = slot_node_mut(self.slots, id) else {
            return;
        };
        let none = n.hidden || hidden_by_parent;
        let style = style_of(
            &layout,
            &StyleCx {
                metrics: &metrics,
                rtl: self.rtl,
                scrollbar,
                chrome: n.chrome,
                none,
                parent: arrange,
                fill,
            },
        );
        n.pad_top = layout.pad_y.resolve(&metrics) + n.chrome.inset[1];
        n.shown = !none;
        n.dirty.clear(Dirty::STYLE);
        if n.style != style {
            n.style = style;
            invalidate_slots(self.slots, id);
        }
    }

    fn chrome_of(&mut self, id: usize) -> Chrome {
        let (theme, scale, rtl) = (self.theme, self.scale, self.rtl);
        let Some(n) = slot_node_mut(self.slots, id) else {
            return Chrome::default();
        };
        let mut cx = MeasureCx {
            theme,
            text: &mut *self.text,
            scale,
            rtl,
            look: n.look.as_ref(),
        };
        n.widget.chrome(&mut cx)
    }

    /// Width a scroll area's classic scrollbar reserves (0 for overlay bars).
    fn scrollbar_gutter(&self, id: usize) -> f32 {
        let mut look = self.theme.scrollbar.clone();
        if let Some(o) = slot_node(self.slots, id).and_then(|n| n.look.as_ref()) {
            o.apply(&mut look);
        }
        if look.overlay {
            0.0
        } else {
            self.theme.metrics.scrollbar
        }
    }

    // ── pass 3: compute ─────────────────────────────────────────────────

    /// Some node under `root` needs measuring again (its caches were
    /// cleared since the last layout).
    pub(super) fn stale(&self, root: WidgetId) -> bool {
        slot_node(self.slots, root.index as usize).is_some_and(|n| n.dirty.has(Dirty::LAYOUT))
    }

    /// Lay the tree out in a `size` surface: taffy from the root, whose
    /// box is the surface.
    pub(super) fn layout_root(&mut self, root: WidgetId, size: (f32, f32)) {
        let id = NodeId::from(root.index as usize);
        let (w, h) = size;
        let inputs = LayoutInput {
            known_dimensions: TSize {
                width: Some(w),
                height: Some(h),
            },
            known_dimensions_are_definite: TSize {
                width: true,
                height: true,
            },
            parent_size: TSize {
                width: Some(w),
                height: Some(h),
            },
            available_space: TSize {
                width: AvailableSpace::Definite(w),
                height: AvailableSpace::Definite(h),
            },
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            run_mode: RunMode::PerformLayout,
            vertical_margins_are_collapsible: Line::FALSE,
        };
        let out = self.compute_child_layout(id, inputs);
        let mut layout = taffy::Layout::with_order(0);
        layout.size = out.size;
        layout.scrollable_overflow_rect = out.scrollable_overflow_rect;
        self.set_unrounded_layout(id, &layout);
    }

    /// The root's intrinsic size under `width` (no fixed size), computed
    /// through the same caches.
    pub(super) fn intrinsic(&mut self, root: WidgetId, width: AvailableSpace) -> TSize<f32> {
        let id = NodeId::from(root.index as usize);
        let inputs = LayoutInput {
            known_dimensions: TSize::NONE,
            known_dimensions_are_definite: TSize {
                width: true,
                height: true,
            },
            parent_size: TSize {
                width: width.into_option(),
                height: None,
            },
            available_space: TSize {
                width,
                height: AvailableSpace::MaxContent,
            },
            sizing_mode: SizingMode::ContentSize,
            axis: RequestedAxis::Both,
            run_mode: RunMode::ComputeSize,
            vertical_margins_are_collapsible: Line::FALSE,
        };
        self.compute_child_layout(id, inputs).size
    }

    /// A leaf: ask its widget, under the constraint taffy derived.
    fn measure_leaf(&mut self, id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        let (theme, scale, rtl) = (self.theme, self.scale, self.rtl);
        let text = &mut *self.text;
        let Some(Node {
            widget,
            style,
            look,
            pad_top,
            ..
        }) = slot_node_mut(self.slots, usize::from(id))
        else {
            return LayoutOutput::HIDDEN;
        };
        let mut cx = MeasureCx {
            theme,
            text,
            scale,
            rtl,
            look: look.as_ref(),
        };
        let mut baseline = None;
        let mut out = compute_leaf_layout(
            inputs,
            &*style,
            |_, _| 0.0,
            |known, avail| {
                stats::count(Stat::Measure);
                let c = Constraint {
                    width: axis(known.width, avail.width),
                    height: axis(known.height, avail.height),
                };
                let m = widget.measure(&mut cx, c);
                baseline = m.baseline;
                TSize {
                    width: m.w,
                    height: m.h,
                }
            },
        );
        out.baselines.first = baseline.map(|b| b + *pad_top);
        out
    }
}

/// One axis of taffy's question as the widget sees it.
fn axis(known: Option<f32>, avail: AvailableSpace) -> Avail {
    match (known, avail) {
        (Some(v), _) => Avail::Exact(v),
        (None, AvailableSpace::Definite(v)) => Avail::AtMost(v),
        (None, AvailableSpace::MinContent) => Avail::MinContent,
        (None, AvailableSpace::MaxContent) => Avail::MaxContent,
    }
}

impl TraversePartialTree for LayoutTree<'_> {
    type ChildIter<'b>
        = ChildIter<'b>
    where
        Self: 'b;

    fn child_ids(&self, parent: NodeId) -> ChildIter<'_> {
        ChildIter(
            self.node(parent)
                .map_or(&[][..], |n| n.children.as_slice())
                .iter(),
        )
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.node(parent).map_or(0, |n| n.children.len())
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        let child = self.node(parent).and_then(|n| n.children.get(index));
        NodeId::from(child.map_or(usize::MAX, |c| c.index as usize))
    }
}

impl LayoutPartialTree for LayoutTree<'_> {
    type CoreContainerStyle<'b>
        = &'b Style
    where
        Self: 'b;
    type CustomIdent = String;

    fn get_core_container_style(&self, id: NodeId) -> &Style {
        self.style(id)
    }

    /// The engine's answer for a node. A changed box marks the node for the
    /// place pass; an equal one costs nothing downstream.
    fn set_unrounded_layout(&mut self, id: NodeId, layout: &taffy::Layout) {
        let i = usize::from(id);
        let Some(n) = slot_node_mut(self.slots, i) else {
            return;
        };
        if n.local != *layout {
            n.local = *layout;
            mark_slots(self.slots, i, Dirty::PLACE);
        }
    }

    fn compute_child_layout(&mut self, id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return compute_hidden_layout(self, id);
        }
        compute_cached_layout(self, id, inputs, |tree, id, inputs| {
            stats::count(Stat::LayoutNode);
            let (display, children) = tree
                .node(id)
                .map_or((Display::None, 0), |n| (n.style.display, n.children.len()));
            match (display, children) {
                (Display::None, _) => compute_hidden_layout(tree, id),
                (Display::Flex, 1..) => compute_flexbox_layout(tree, id, inputs),
                (Display::Grid, 1..) => compute_grid_layout(tree, id, inputs),
                _ => tree.measure_leaf(id, inputs),
            }
        })
    }
}

impl CacheTree for LayoutTree<'_> {
    fn cache_get(&self, id: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.node(id)?.cache.get(input)
    }

    fn cache_store(&mut self, id: NodeId, input: &LayoutInput, out: LayoutOutput) {
        if let Some(n) = self.node_mut(id) {
            n.cache.store(input, out);
        }
    }

    fn cache_clear(&mut self, id: NodeId) {
        if let Some(n) = self.node_mut(id) {
            n.cache.clear();
        }
    }
}

impl LayoutFlexboxContainer for LayoutTree<'_> {
    type FlexboxContainerStyle<'b>
        = &'b Style
    where
        Self: 'b;
    type FlexboxItemStyle<'b>
        = &'b Style
    where
        Self: 'b;

    fn get_flexbox_container_style(&self, id: NodeId) -> &Style {
        self.style(id)
    }

    fn get_flexbox_child_style(&self, id: NodeId) -> &Style {
        self.style(id)
    }
}

impl LayoutGridContainer for LayoutTree<'_> {
    type GridContainerStyle<'b>
        = &'b Style
    where
        Self: 'b;
    type GridItemStyle<'b>
        = &'b Style
    where
        Self: 'b;

    fn get_grid_container_style(&self, id: NodeId) -> &Style {
        self.style(id)
    }

    fn get_grid_child_style(&self, id: NodeId) -> &Style {
        self.style(id)
    }
}

impl Ui {
    // ── dirty marking ───────────────────────────────────────────────────

    /// Flag node `id` (and the path to the root) for the next layout.
    pub(super) fn mark(&mut self, id: WidgetId, bits: Dirty) {
        mark_slots(&mut self.slots, id.index as usize, bits);
        self.pending = true;
    }

    /// The node's intrinsic size may have changed: clear the caches of the
    /// node and its ancestors (the next layout measures again).
    pub(super) fn invalidate(&mut self, id: WidgetId) {
        invalidate_slots(&mut self.slots, id.index as usize);
        self.pending = true;
    }

    /// A widget change that can alter its size or its children's rule
    /// ([`Change::Layout`]): its chrome and style are rebuilt, its
    /// children's styles are reconsidered, caches along the path cleared.
    pub(super) fn relayout(&mut self, id: WidgetId) {
        if self.node(id).is_none() {
            return;
        }
        self.invalidate(id);
        self.mark(id, Dirty::STYLE);
        for i in 0.. {
            let Some(c) = self.node(id).and_then(|n| n.children.get(i).copied()) else {
                break;
            };
            self.mark(c, Dirty::STYLE);
        }
    }

    /// Everything is stale: the theme, scale, locale direction or fonts
    /// changed.
    pub(super) fn invalidate_all(&mut self) {
        for s in &mut self.slots {
            if let Some(n) = &mut s.node {
                n.widget.invalidate();
                n.cache.clear();
                n.dirty.set(Dirty::STYLE);
                n.dirty.set(Dirty::LAYOUT);
                n.dirty.set(Dirty::BELOW);
            }
        }
        self.pending = true;
        self.access.all = true;
        self.order_stale = true;
        self.damage_all();
    }

    /// Invariant I3 for tests: no node carries a dirty bit.
    #[cfg(test)]
    pub(crate) fn slots_clean(&self) -> bool {
        self.slots
            .iter()
            .filter_map(|s| s.node.as_ref())
            .all(|n| !n.dirty.any())
    }

    // ── sizing queries ──────────────────────────────────────────────────

    /// Intrinsic size of the whole tree when at most `max_w` wide (for
    /// surfaces that size to content, like the launcher). Answered through
    /// the constraint caches; the last layout is not disturbed.
    pub fn preferred_size(&mut self, max_w: Option<f32>) -> (f32, f32) {
        let width = max_w.map_or(AvailableSpace::MaxContent, AvailableSpace::Definite);
        let s = self.intrinsic(width);
        (s.width, s.height)
    }

    /// The narrowest the tree can be without overflowing: the widest
    /// unbreakable fragment of text plus fixed sizes.
    pub fn min_content_width(&mut self) -> f32 {
        self.intrinsic(AvailableSpace::MinContent).width
    }

    fn intrinsic(&mut self, width: AvailableSpace) -> TSize<f32> {
        self.sync_env();
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return TSize::ZERO;
        };
        let (root, size) = (self.root, self.size);
        let mut tree = LayoutTree::new(&mut self.slots, &mut g, self.scale, self.rtl);
        tree.sync(root, size);
        tree.intrinsic(root, width)
    }

    // ── layout ──────────────────────────────────────────────────────────

    /// Run layout if anything changed. Nodes whose snapped box moved are
    /// damaged at their old and new position.
    pub fn layout(&mut self) {
        self.flush_changed();
        self.sync_env();
        if !self.pending {
            if std::mem::take(&mut self.order_stale) {
                self.rebuild_order();
            }
            return;
        }
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            // Skipped, not lost: the next layout call retries.
            return;
        };
        let started = std::time::Instant::now();
        self.pending = false;
        let (root, size) = (self.root, self.size);
        {
            let mut tree = LayoutTree::new(&mut self.slots, &mut g, self.scale, self.rtl);
            tree.sync(root, size);
            if tree.stale(root) {
                tree.layout_root(root, size);
            }
        }
        drop(g);
        let clip = self.full_px();
        let metrics = self.metrics();
        let top = Frame {
            origin: (0.0, 0.0),
            shown: true,
            clip,
            force: false,
            quiet: false,
        };
        self.place(root, top, &metrics);
        self.place_native_surfaces();
        self.rebuild_order();
        self.order_stale = false;
        stats::add(Stat::LayoutUs, started.elapsed().as_micros() as u64);
    }

    /// Pass 4. Give node `id` (and the descendants that need it) absolute
    /// edges from the engine's local boxes: `origin` is the parent's
    /// content origin (scroll applied). `force`: the parent moved, so every
    /// descendant is placed again. `quiet`: an ancestor scroll area already
    /// damaged the whole viewport.
    fn place(&mut self, id: WidgetId, parent: Frame, metrics: &Metrics) {
        let Frame {
            origin,
            shown: parent_shown,
            clip,
            force,
            quiet,
        } = parent;
        let scale = self.scale;
        let Some(n) = self.node_mut(id) else { return };
        if !force && !n.dirty.any() {
            return;
        }
        let shown = n.shown && parent_shown;
        let old = n.px.intersect(&n.clip);
        let bounds = if shown {
            let (x, y) = (n.local.location.x, n.local.location.y);
            Bounds::new(
                origin.0 + x,
                origin.1 + y,
                origin.0 + (x + n.local.size.width),
                origin.1 + (y + n.local.size.height),
            )
        } else {
            Bounds::default()
        };
        let moved = bounds != n.bounds || clip != n.clip;
        let parent_id = n.parent;
        let appeared = shown && !n.access_shown;
        let toggled = shown != n.access_shown;
        n.access_shown = shown;
        n.bounds = bounds;
        n.px = if shown {
            snap(bounds, scale)
        } else {
            PxRect::default()
        };
        n.clip = clip;
        let new = n.px.intersect(&clip);
        let mut damage = (old != new && !quiet).then_some((old, new));
        let mut child_origin = (bounds.x0, bounds.y0);
        let mut child_clip = clip;
        let mut scrolled = false;
        if n.layout.arrange == Arrange::Scroll && shown {
            let inner = bounds.inset(
                n.layout.pad_x.resolve(metrics),
                n.layout.pad_y.resolve(metrics),
            );
            let reach = n.local.scroll_height();
            let offset = n.scroll.clamp(0.0, reach);
            let content = inner.h() + reach;
            scrolled = offset != n.placed_scroll || content != n.content_h;
            n.scroll = offset;
            n.placed_scroll = offset;
            n.content_h = content;
            child_origin.1 -= offset;
            child_clip = clip.intersect(&snap(inner, scale));
            if scrolled && !quiet {
                // The viewport and its bar repaint once; what moves inside
                // it needs no damage of its own.
                damage = Some((new, new));
            }
        }
        let lost = !shown && (old != new || moved);
        if toggled && let Some(p) = parent_id {
            // Its parent's child list changed; a node that comes back
            // brings its whole subtree, which the AT dropped meanwhile.
            self.mark_access(p);
        }
        if appeared {
            self.mark_access_subtree(id);
        } else if moved {
            self.mark_access(id);
        }
        let quiet_below = quiet || scrolled;
        if let Some((a, b)) = damage {
            self.damage.add(a);
            self.damage.add(b);
        }
        if lost {
            if self.focus == Some(id) {
                self.focus = None;
                self.access.focus = true;
            }
            if self.hover == Some(id) {
                self.hover = None;
            }
        }
        // Indexed, not cloned: placing never changes a child list.
        for i in 0.. {
            let Some(c) = self.node(id).and_then(|n| n.children.get(i).copied()) else {
                break;
            };
            let frame = Frame {
                origin: child_origin,
                shown,
                clip: child_clip,
                force: force || moved || scrolled,
                quiet: quiet_below,
            };
            self.place(c, frame, metrics);
        }
        if let Some(n) = self.node_mut(id) {
            n.dirty = Dirty::default();
        }
    }

    /// Ask the platform layer to move the native surface of every video
    /// widget whose whole-pixel box or scale changed. A hidden widget (no
    /// box) keeps its last place: the window background covers it.
    fn place_native_surfaces(&mut self) {
        let scale = self.scale;
        for k in 0..self.native.len() {
            let Some(&(id, last)) = self.native.get(k) else {
                break;
            };
            let Some(place) = self.node(id).and_then(|n| VideoPlace::of(n.bounds, scale)) else {
                continue;
            };
            if last != Some(place) {
                if let Some(entry) = self.native.get_mut(k) {
                    entry.1 = Some(place);
                }
                self.surfaces.push(SurfaceRequest::PlaceVideo { id, place });
            }
        }
    }

    /// The platform layer made the native surface of video widget `id`.
    pub(crate) fn native_ready(&mut self, id: WidgetId, surface: crate::video::NativeSurface) {
        if self.node(id).is_some() {
            self.events.push_back(Event::SurfaceReady(id, surface));
        }
    }

    /// The native surface of video widget `id` now needs `px` pixels at
    /// `scale`.
    pub(crate) fn native_resized(&mut self, id: WidgetId, px: (u32, u32), scale: f32) {
        if self.node(id).is_some() {
            self.events.push_back(Event::SurfaceResized(id, px, scale));
        }
    }

    pub(super) fn cx_parts<'a>(
        &'a mut self,
        id: WidgetId,
        g: &'a mut Guards<'_>,
    ) -> Option<(&'a mut Box<dyn Widget>, Cx<'a>)> {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        let n = s.node.as_mut()?;
        let cx = Cx {
            theme: &g.theme,
            text: &mut g.text,
            scale: self.scale,
            bounds: n.bounds,
            id,
            focused,
            hovered,
            shortcuts: &self.shortcuts,
            look: n.look.as_ref(),
            surfaces: &mut self.surfaces,
            events: &mut self.events,
            requests: &mut self.requests,
            mods: self.mods,
            rtl: self.rtl,
            repaint: false,
            repaint_rects: std::mem::take(&mut self.scratch_rects),
            relayout: false,
            focus_me: false,
            frame: false,
            timers: &mut self.timers,
        };
        Some((&mut n.widget, cx))
    }
}

/// What the place pass hands down from a parent to a child.
#[derive(Clone, Copy)]
struct Frame {
    /// The parent's content origin (scroll applied).
    origin: (f32, f32),
    /// The parent is shown.
    shown: bool,
    /// The parent's clip, physical px.
    clip: PxRect,
    /// The parent moved: place every descendant again.
    force: bool,
    /// An ancestor scroll area already damaged the whole viewport.
    quiet: bool,
}
