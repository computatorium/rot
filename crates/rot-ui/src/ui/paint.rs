//! Painting: one pass over the flattened paint order.
//!
//! [`Ui::layout`] keeps `order`, the tree in paint order (a node, then its
//! subtree, then its scroll bar) with each entry's effective disabled
//! state and clip, so painting never walks ancestors or clones child lists.
//! [`Ui::paint`] visits every entry once and paints it for each damage
//! rect it meets; entries outside every rect cost one rect test. Nothing
//! in the pass allocates (core plan I5).

use super::*;

/// What a [`PaintEntry`] draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryKind {
    /// The node's widget.
    Node,
    /// The scroll bar of a scroll area (drawn after its children).
    ScrollBar,
}

/// One step of the paint order.
#[derive(Clone, Copy)]
pub(super) struct PaintEntry {
    id: WidgetId,
    kind: EntryKind,
    /// The node's effective clip (physical).
    clip: PxRect,
    /// Disabled itself or through an ancestor.
    disabled: bool,
}

/// Append node `id` and its subtree to `out` in paint order. Nodes
/// without a box (hidden, or on a page that is not shown) are skipped with
/// their subtree.
fn collect(slots: &[Slot], id: WidgetId, parent_disabled: bool, out: &mut Vec<PaintEntry>) {
    let Some(n) = slots
        .get(id.index as usize)
        .filter(|s| s.generation == id.generation)
        .and_then(|s| s.node.as_ref())
    else {
        return;
    };
    if n.px.is_empty() {
        return;
    }
    let disabled = parent_disabled || n.disabled;
    out.push(PaintEntry {
        id,
        kind: EntryKind::Node,
        clip: n.clip,
        disabled,
    });
    for c in &n.children {
        collect(slots, *c, disabled, out);
    }
    if n.layout.arrange == Arrange::Scroll {
        out.push(PaintEntry {
            id,
            kind: EntryKind::ScrollBar,
            clip: n.clip,
            disabled,
        });
    }
}

impl Ui {
    // ── painting ────────────────────────────────────────────────────────

    /// Rebuild the paint order from the placed tree (reusing its storage).
    pub(super) fn rebuild_order(&mut self) {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        collect(&self.slots, self.root, false, &mut order);
        self.order = order;
    }

    /// Repaint `region` (physical rects) into `painter`. Call
    /// [`Ui::take_damage`] first to know what changed.
    pub fn paint(&mut self, painter: &mut Painter<'_>, region: &[PxRect]) {
        self.layout();
        if region.is_empty() {
            return;
        }
        let started = std::time::Instant::now();
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return;
        };
        let order = std::mem::take(&mut self.order);
        for e in &order {
            match e.kind {
                EntryKind::Node => self.paint_entry(painter, e, region, &env, &mut g),
                EntryKind::ScrollBar => self.paint_bar(painter, e, region, &g),
            }
        }
        self.order = order;
        stats::add(Stat::PaintUs, started.elapsed().as_micros() as u64);
    }

    /// Paint one node for every damage rect it meets.
    fn paint_entry(
        &mut self,
        painter: &mut Painter<'_>,
        e: &PaintEntry,
        region: &[PxRect],
        env: &Env,
        g: &mut Guards<'_>,
    ) {
        let pressed = self.capture.is_some_and(|(c, _)| c == e.id);
        let (focused, hovered) = (self.focus == Some(e.id), self.hover == Some(e.id));
        let Some(n) = self
            .slots
            .get_mut(e.id.index as usize)
            .filter(|s| s.generation == e.id.generation)
            .and_then(|s| s.node.as_mut())
        else {
            return;
        };
        for r in region {
            let clip = e.clip.intersect(r);
            if clip.is_empty() || !n.px.intersects(&clip) {
                continue;
            }
            painter.set_clip(clip);
            stats::count(Stat::NodePaint);
            let mut cx = PaintCx {
                painter,
                theme: &g.theme,
                text: &mut g.text,
                env,
                id: e.id,
                waiting: &mut self.waiting,
                scale: self.scale,
                bounds: n.bounds,
                px: n.px,
                focused,
                hovered: hovered && !e.disabled,
                pressed: pressed && !e.disabled,
                window_focused: self.window_focused,
                rtl: self.rtl,
                disabled: e.disabled,
                look: n.look.as_ref(),
            };
            n.widget.paint(&mut cx);
        }
    }

    /// Paint a scroll area's bar for every damage rect it meets.
    fn paint_bar(
        &self,
        painter: &mut Painter<'_>,
        e: &PaintEntry,
        region: &[PxRect],
        g: &Guards<'_>,
    ) {
        let Some(bar) = self.scroll_bar(e.id) else {
            return;
        };
        let dragging = self.sb_drag.is_some_and(|(d, _)| d == e.id);
        let line = crate::geom::line_px(g.theme.metrics.bevel, self.scale);
        let rects = scrollbar::vertical_rects(bar.strip, bar.thumb);
        for r in region {
            let clip = bar.clip.intersect(r).intersect(&bar.strip);
            if clip.is_empty() {
                continue;
            }
            painter.set_clip(clip);
            scrollbar::paint(painter, &bar.look, line, bar.strip, rects, dragging);
        }
    }

    // ── scroll area scrollbars ──────────────────────────────────────────

    /// Geometry of a scroll area's bar, if it overflows.
    pub(super) fn scroll_bar(&self, id: WidgetId) -> Option<Bar> {
        let n = self.node(id)?;
        if n.layout.arrange != Arrange::Scroll {
            return None;
        }
        let theme = self.env.theme();
        let m = &theme.metrics;
        let mut look = theme.scrollbar.clone();
        if let Some(o) = &n.look {
            o.apply(&mut look);
        }
        let inner = n
            .bounds
            .inset(n.layout.pad_x.resolve(m), n.layout.pad_y.resolve(m));
        let ip = snap(inner, self.scale);
        let w = px(m.scrollbar, self.scale).max(1);
        let strip = if self.rtl {
            PxRect::new(ip.x0, ip.y0, ip.x0 + w, ip.y1)
        } else {
            PxRect::new(ip.x1 - w, ip.y0, ip.x1, ip.y1)
        };
        let min = px(m.control_h / 2.0, self.scale);
        let thumb = scrollbar::thumb(strip.h(), inner.h(), n.content_h, n.scroll, min)?;
        Some(Bar {
            strip,
            thumb,
            clip: n.clip,
            look,
            viewport: inner.h(),
            max_offset: (n.content_h - inner.h()).max(0.0),
        })
    }

    /// The scroll area whose bar is under a logical point.
    pub(super) fn scrollbar_at(&self, x: f32, y: f32) -> Option<WidgetId> {
        let (px_x, px_y) = (
            (x * self.scale).floor() as i32,
            (y * self.scale).floor() as i32,
        );
        let mut found = None;
        for (i, s) in self.slots.iter().enumerate() {
            if s.node.is_none() {
                continue;
            }
            let id = WidgetId {
                index: i as u32,
                generation: s.generation,
            };
            if let Some(b) = self.scroll_bar(id) {
                let r = b.strip.intersect(&b.clip);
                if px_x >= r.x0 && px_x < r.x1 && px_y >= r.y0 && px_y < r.y1 {
                    found = Some(id);
                }
            }
        }
        found
    }

    pub(super) fn set_scroll(&mut self, id: WidgetId, offset: f32) {
        if let Some(n) = self.node_mut(id) {
            n.scroll = offset.max(0.0);
            self.mark(id, Dirty::PLACE);
            self.damage_node(id);
        }
    }

    /// Left press: handle it if it landed on a scroll-area bar.
    pub(super) fn press_scrollbar(&mut self, x: f32, y: f32) -> bool {
        let Some(id) = self.scrollbar_at(x, y) else {
            return false;
        };
        let Some(bar) = self.scroll_bar(id) else {
            return false;
        };
        let at = (y * self.scale).floor() as i32 - bar.strip.y0;
        match scrollbar::part(bar.thumb, at) {
            Part::Thumb => {
                self.sb_drag = Some((id, at - bar.thumb.pos));
                self.damage_node(id);
            }
            p => {
                let cur = self.node(id).map_or(0.0, |n| n.scroll);
                let line = self.metrics().control_h;
                let o = scrollbar::page_to(cur, bar.viewport, line, bar.max_offset, p);
                self.set_scroll(id, o);
            }
        }
        true
    }

    pub(super) fn drag_scrollbar(&mut self, id: WidgetId, y: f32, grab: i32) {
        let Some(bar) = self.scroll_bar(id) else {
            self.sb_drag = None;
            return;
        };
        let at = (y * self.scale).floor() as i32 - bar.strip.y0 - grab;
        let o = scrollbar::offset_at(bar.strip.h(), bar.thumb.len, at, bar.max_offset);
        self.set_scroll(id, o);
    }
}
