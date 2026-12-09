//! Painting.

use super::*;

impl Ui {
    // ── painting ────────────────────────────────────────────────────────

    /// Repaint `region` (physical rects) into `painter`. Call
    /// [`Ui::take_damage`] first to know what changed.
    pub fn paint(&mut self, painter: &mut Painter<'_>, region: &[PxRect]) {
        self.layout();
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return;
        };
        for r in region {
            let root = self.root;
            self.paint_node(painter, root, *r, false, &env, &mut g);
        }
    }

    pub(super) fn paint_node(
        &mut self,
        painter: &mut Painter<'_>,
        id: WidgetId,
        region: PxRect,
        parent_disabled: bool,
        env: &Env,
        g: &mut Guards<'_>,
    ) {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let pressed = self.capture.is_some_and(|(c, _)| c == id);
        let window_focused = self.window_focused;
        let scale = self.scale;
        let Some(s) = self.slots.get_mut(id.index as usize) else {
            return;
        };
        let Some(n) = s.node.as_mut() else { return };
        let disabled = parent_disabled || n.disabled;
        let hovered = hovered && !disabled;
        let clip = n.clip.intersect(&region);
        if clip.is_empty() || !n.px.intersects(&clip) {
            return;
        }
        painter.set_clip(clip);
        let mut cx = PaintCx {
            painter,
            theme: &g.theme,
            text: &mut g.text,
            env,
            id,
            waiting: &mut self.waiting,
            scale,
            bounds: n.bounds,
            px: n.px,
            focused,
            hovered,
            pressed: pressed && !disabled,
            window_focused,
            rtl: self.rtl,
            disabled,
            look: n.look.as_ref(),
        };
        n.widget.paint(&mut cx);
        let children = n.children.clone();
        for c in children {
            self.paint_node(painter, c, region, disabled, env, g);
        }
        if let Some(bar) = self.scroll_bar(id) {
            let clip = bar.clip.intersect(&region).intersect(&bar.strip);
            if !clip.is_empty() {
                painter.set_clip(clip);
                let dragging = self.sb_drag.is_some_and(|(d, _)| d == id);
                scrollbar::paint(
                    painter,
                    &bar.look,
                    crate::geom::line_px(g.theme.metrics.bevel, scale),
                    bar.strip,
                    scrollbar::vertical_rects(bar.strip, bar.thumb),
                    dragging,
                );
            }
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
