use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryKind {
    Node,

    ScrollBar,
}

#[derive(Clone, Copy)]
pub(super) struct PaintEntry {
    id: WidgetId,
    kind: EntryKind,

    clip: PxRect,

    reach: PxRect,

    end: u32,

    disabled: bool,
}

fn collect(
    slots: &[Slot],
    id: WidgetId,
    parent_disabled: bool,
    out: &mut Vec<PaintEntry>,
) -> PxRect {
    let Some(n) = slots
        .get(id.index as usize)
        .filter(|s| s.generation == id.generation)
        .and_then(|s| s.node.as_ref())
    else {
        return PxRect::default();
    };
    if n.px.is_empty() {
        return PxRect::default();
    }
    let disabled = parent_disabled || n.disabled;
    let at = out.len();
    let own = n.px.intersect(&n.clip);
    out.push(PaintEntry {
        id,
        kind: EntryKind::Node,
        clip: n.clip,
        reach: own,
        end: 0,
        disabled,
    });
    let mut reach = own;
    for c in &n.children {
        reach = reach.union(&collect(slots, *c, disabled, out));
    }
    if n.layout.arrange == Arrange::Scroll {
        out.push(PaintEntry {
            id,
            kind: EntryKind::ScrollBar,
            clip: n.clip,
            reach: own,
            end: (out.len() + 1) as u32,
            disabled,
        });
    }
    let end = out.len() as u32;
    if let Some(e) = out.get_mut(at) {
        e.reach = reach;
        e.end = end;
    }
    reach
}

impl Ui {
    pub(super) fn rebuild_order(&mut self) {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        collect(&self.slots, self.root, false, &mut order);
        self.order = order;
    }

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
        if self.transparent {
            for r in region {
                painter.set_clip(*r);
                painter.clear(*r);
            }
        }
        let order = std::mem::take(&mut self.order);
        let mut i = 0;
        while let Some(e) = order.get(i) {
            if !region.iter().any(|r| e.reach.intersects(r)) {
                i = (e.end as usize).max(i + 1);
                continue;
            }
            match e.kind {
                EntryKind::Node => self.paint_entry(painter, e, region, &env, &mut g),
                EntryKind::ScrollBar => self.paint_bar(painter, e, region, &g),
            }
            i += 1;
        }
        self.order = order;
        if let Some(n) = self.drop_hover.and_then(|id| self.node(id)) {
            let frame = n.px;
            let bw = (px(g.theme.metrics.border, self.scale) * 2).max(1);
            for r in region {
                painter.set_clip(frame.intersect(r));
                painter.frame(frame, bw, g.theme.list.focus);
            }
        }
        stats::add(Stat::PaintUs, started.elapsed().as_micros() as u64);
    }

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

    pub(super) fn scrollbar_at(&self, x: f32, y: f32) -> Option<WidgetId> {
        let (px_x, px_y) = (
            crate::geom::hit_px(x, self.scale),
            crate::geom::hit_px(y, self.scale),
        );
        let mut found = None;

        for e in self.order.iter().filter(|e| e.kind == EntryKind::ScrollBar) {
            if let Some(b) = self.scroll_bar(e.id) {
                let r = b.strip.intersect(&b.clip);
                if px_x >= r.x0 && px_x < r.x1 && px_y >= r.y0 && px_y < r.y1 {
                    found = Some(e.id);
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

    pub(super) fn press_scrollbar(&mut self, x: f32, y: f32) -> bool {
        let Some(id) = self.scrollbar_at(x, y) else {
            return false;
        };
        let Some(bar) = self.scroll_bar(id) else {
            return false;
        };
        let at = crate::geom::hit_px(y, self.scale) - bar.strip.y0;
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
        let at = crate::geom::hit_px(y, self.scale) - bar.strip.y0 - grab;
        let o = scrollbar::offset_at(bar.strip.h(), bar.thumb.len, at, bar.max_offset);
        self.set_scroll(id, o);
    }
}

pub struct DragPixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Ui {
    pub fn render_drag_icon(
        &mut self,
        icon: &crate::widget::DragIcon,
        scale: f32,
    ) -> Option<DragPixels> {
        let env = Rc::clone(&self.env);
        let mut g = Guards::take(&env)?;
        let m = g.theme.metrics;
        let look = g.theme.list.clone();
        let style = g.theme.text_style(&look).clone();
        let layout = g
            .text
            .layout(&icon.label, &style, Some(m.dialog_narrow), scale);
        let glyph = icon.image.as_ref().map(|_| m.icon_md);
        let lead = glyph.map_or(0.0, |g| g + m.sm);
        let w = (m.sm * 2.0 + lead + layout.width()).ceil();
        let h = m.control_h.max(layout.height() + m.sm);
        let (wp, hp) = (px(w, scale).max(1) as u32, px(h, scale).max(1) as u32);
        let mut data = vec![0u8; wp as usize * hp as usize * 4];
        let mut painter = Painter::new(&mut data, wp, hp, rot_text::PixelOrder::Bgra);
        let full = PxRect::new(0, 0, wp as i32, hp as i32);
        painter.fill(full, look.selection);
        painter.frame(full, px(m.border, scale).max(1), look.focus);
        let mut x = px(m.sm, scale);
        if let (Some(img), Some(sz)) = (&icon.image, glyph) {
            let s = px(sz, scale);
            let y = (hp as i32 - s) / 2;
            painter.image_nearest(img, PxRect::new(x, y, x + s, y + s), None);
            x += s + px(m.sm, scale);
        }
        let ty = (hp as f32 - layout.height() * scale) / 2.0;
        painter.text(&mut g.text, &layout, x as f32, ty, look.selection_text);
        Some(DragPixels {
            width: wp,
            height: hp,
            bgra: data,
        })
    }
}
