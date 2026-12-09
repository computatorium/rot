//! Drawing: frame, gutter, the visible lines (band, marks, selection, text,
//! whitespace, annotations, preedit, caret) and the scrollbars. Only lines
//! on screen are shaped, and each is shaped once until it changes.

use rot_text::{Rect, TextSystem};

use super::{Mark, TextArea};
use crate::geom::PxRect;
use crate::paint::Painter;
use crate::scrollbar;
use crate::theme::Look;
use crate::widget::PaintCx;
use rot_theme::Rgba;

impl TextArea {
    pub(crate) fn paint_area(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.editor);
        self.prepare(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        if self.m.is_none() {
            return;
        }
        let s = cx.scale;
        let colors = &cx.theme.tokens.colors;
        let bg = look.bg.unwrap_or(colors.background);
        cx.painter.fill(cx.px, bg);
        crate::widgets::control_frame(cx, &look, cx.px, false);

        self.recheck();
        self.apply_reveal(cx.text);
        self.shape_visible(cx.text);
        let g = self.g.clone();
        let lh_px = (self.lh() * s).round() as i32;
        let (vt, vb) = (g.px(g.view_top), g.px(g.view_top + g.view_h));
        let clip0 = cx.painter.clip().intersect(&cx.px);
        let text_px = PxRect::new(g.px(g.clip_x0), vt, g.px(g.clip_x1), vb).intersect(&clip0);
        let gutter_px = PxRect::new(g.px(g.inner.x0), vt, g.px(g.clip_x0), vb).intersect(&clip0);

        // Gutter background and its edge.
        if g.gutter > 0.0 {
            cx.painter.set_clip(gutter_px);
            cx.painter.fill(gutter_px, bg.mix(&look.fg, 0.05));
            let edge = PxRect::new(gutter_px.x1 - cx.line(1.0), vt, gutter_px.x1, vb);
            cx.painter.fill(edge, look.border);
        }

        let caret_line = self.line_col().0;
        let n = self.line_count();
        let mut y = vt - g.px(self.top_sub);
        let mut line = self.top;
        while y < vb && line < n {
            self.ensure(cx.text, line);
            let rows = self.cache.get(&line).map_or(1, |e| e.rows) as i32;
            if y + rows * lh_px > vt {
                if g.gutter > 0.0 {
                    self.ensure_number(cx.text, line);
                    cx.painter.set_clip(gutter_px);
                    self.paint_number(cx, &look, line, y, line == caret_line, &g);
                }
                cx.painter.set_clip(text_px);
                self.ensure_extras(cx.text, line);
                self.paint_line(cx, &look, line, y, bg, text_px);
            }
            y += rows * lh_px;
            line += 1;
        }
        self.visible = self.top..line;
        cx.painter.set_clip(clip0);
        self.paint_bars(cx, &look);
        cx.painter.set_clip(clip0);
        self.evict();
    }

    /// Shape the lines the view shows and settle whether the horizontal
    /// bar is needed (it takes height from the view).
    fn shape_visible(&mut self, ts: &mut TextSystem) {
        let n = self.line_count();
        let lh = self.lh();
        let (mut y, mut line) = (-self.top_sub, self.top);
        while y < self.g.view_h && line < n {
            y += self.rows_of(ts, line).max(1) as f32 * lh;
            self.ensure(ts, line);
            line += 1;
        }
        let hbar = !self.opts.wrap && self.max_w_seen > self.g.view_w;
        if hbar != self.g.hbar {
            self.g.hbar = hbar;
            let inner_h = self.g.inner.y1 - self.g.inner.y0;
            self.g.view_h = (inner_h - if hbar { self.g.bar } else { 0.0 }).max(lh);
        }
        self.clamp_scroll();
    }

    fn ensure_number(&mut self, ts: &mut TextSystem, line: usize) {
        let Some(m) = &self.m else { return };
        if let Some(e) = self.cache.get_mut(&line)
            && e.number.is_none()
        {
            e.number = Some(ts.layout(&(line + 1).to_string(), &m.style, None, m.scale));
        }
    }

    /// The lazily built layouts a line may need: the colourless copy for the
    /// inverted selection and the annotation.
    fn ensure_extras(&mut self, ts: &mut TextSystem, line: usize) {
        let Some(m) = &self.m else { return };
        let sel = self.selection();
        let (ls, next) = {
            let d = self.doc.borrow();
            (d.core.buf.line_start(line), d.core.buf.line_next(line))
        };
        let note = self
            .notes
            .binary_search_by_key(&line, |n| n.0)
            .ok()
            .map(|i| self.notes[i].1.clone());
        let Some(e) = self.cache.get_mut(&line) else {
            return;
        };
        if e.plain.is_none() && !e.spans.is_empty() && sel.start < next && sel.end > ls {
            e.plain = Some(ts.layout(&e.disp, &m.style, self.g.wrap_w, m.scale));
        }
        if e.note.is_none()
            && let Some(t) = note
        {
            e.note = Some(ts.layout(&t, &m.style, None, m.scale));
        }
    }

    fn paint_number(
        &self,
        cx: &mut PaintCx<'_, '_>,
        look: &Look,
        line: usize,
        y: i32,
        current: bool,
        g: &super::view::Geom,
    ) {
        let Some(num) = self.cache.get(&line).and_then(|e| e.number.as_ref()) else {
            return;
        };
        let s = cx.scale;
        let right = g.px(g.clip_x0 - g.pad);
        let x = right - (num.width() * s).round() as i32;
        let c = if current { look.fg } else { look.muted };
        cx.painter.text(cx.text, num, x as f32, y as f32, c);
    }

    fn mark_color(&self, cx: &PaintCx<'_, '_>, look: &Look, bg: Rgba, kind: Mark) -> Rgba {
        let c = &cx.theme.tokens.colors;
        match kind {
            Mark::Match => bg.mix(&c.warning, 0.35),
            Mark::CurrentMatch => bg.mix(&c.warning, 0.7),
            Mark::Bracket => bg.mix(&look.fg, 0.3),
            Mark::Error => c.urgent,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_line(
        &mut self,
        cx: &mut PaintCx<'_, '_>,
        look: &Look,
        line: usize,
        y: i32,
        bg: Rgba,
        text_px: PxRect,
    ) {
        let s = cx.scale;
        let g = &self.g;
        let lh = self.lh();
        let cw = self.cw();
        let Some(e) = self.cache.get(&line) else {
            return;
        };
        let (ls, le, next, n, caret_line) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            (
                b.line_start(line),
                b.line_end(line),
                b.line_next(line),
                b.line_count(),
                b.line_of(self.caret),
            )
        };
        let ox = g.text_x0 - self.scroll_x;
        let xr = |lx: f32| ((ox + lx) * s).round() as i32;
        let rows_h = (e.rows as f32 * lh * s).round() as i32;
        let row_px = PxRect::new(text_px.x0, y, text_px.x1, y + rows_h).intersect(&text_px);
        // Display offset of a byte inside this line, past the composition.
        let pre = self
            .preedit
            .as_ref()
            .filter(|(p, _)| !p.is_empty() && line == caret_line)
            .map(|(p, c)| (self.caret.saturating_sub(ls), p.len(), *c));
        let disp = |rel: usize| {
            let shift = match pre {
                Some((at, len, _)) if rel > at => len,
                _ => 0,
            };
            e.tabs.to_disp(rel + shift)
        };
        let rect_px = |r: &Rect| {
            PxRect::new(
                xr(r.x),
                y + (r.y * s).round() as i32,
                xr(r.x + r.w),
                y + ((r.y + r.h) * s).round() as i32,
            )
        };
        let sel = self.selection();

        // Current-line band, margin rule, marks.
        let multi_sel = sel.start < ls || sel.end > next.min(le + 1);
        if self.opts.highlight_line && line == caret_line && !multi_sel {
            cx.painter.fill(row_px, bg.mix(&look.fg, 0.07));
        }
        if self.opts.margin > 0 {
            let x = xr(f32::from(self.opts.margin) * cw);
            cx.painter.fill(
                PxRect::new(x, row_px.y0, x + cx.line(1.0), row_px.y1),
                look.border,
            );
        }
        let first = {
            let mut i = self.marks.partition_point(|(r, _)| r.start < ls);
            while i > 0 && self.marks[i - 1].0.end > ls {
                i -= 1;
            }
            i
        };
        for (r, kind) in self.marks[first..]
            .iter()
            .take_while(|(r, _)| r.start <= le)
        {
            let (a, b) = (r.start.max(ls) - ls, r.end.min(le).saturating_sub(ls));
            if a >= b {
                continue;
            }
            let col = self.mark_color(cx, look, bg, *kind);
            for rc in e.layout.selection_rects(disp(a)..disp(b)) {
                let rp = rect_px(&rc);
                if *kind == Mark::Error {
                    let h = cx.line(1.0);
                    cx.painter
                        .fill(PxRect::new(rp.x0, rp.y1 - h, rp.x1, rp.y1), col);
                } else {
                    cx.painter.fill(rp, col);
                }
            }
        }

        // Text, then the selection as an inverted band.
        let (oxp, oyp) = ((ox * s).round(), y as f32);
        cx.painter.text(cx.text, &e.layout, oxp, oyp, look.fg);
        if sel.start < next && sel.end > ls && pre.is_none() {
            let (a, b) = (sel.start.max(ls) - ls, sel.end.min(le).saturating_sub(ls));
            let mut rects: Vec<PxRect> = e
                .layout
                .selection_rects(disp(a.min(b))..disp(b))
                .iter()
                .map(&rect_px)
                .collect();
            if line + 1 < n && sel.end > le && sel.start <= le {
                let end = e.layout.caret(e.layout.text_len());
                rects.push(rect_px(&Rect::new(end.x, end.y, cw, end.h)));
            }
            let src = e.plain.as_ref().unwrap_or(&e.layout);
            let clip = cx.painter.clip();
            for r in rects {
                let r = r.intersect(&clip);
                if r.is_empty() {
                    continue;
                }
                cx.painter.set_clip(r);
                cx.painter.fill(r, look.selection);
                cx.painter.text(cx.text, src, oxp, oyp, look.selection_text);
            }
            cx.painter.set_clip(clip);
        }

        if self.opts.show_whitespace {
            self.paint_whitespace(cx.painter, look, bg, e, y, ox, s, cw, lh);
        }

        // Annotation at the right edge, after the text.
        if let (Some(note), Ok(i)) = (&e.note, self.notes.binary_search_by_key(&line, |n| n.0)) {
            let end = e.layout.caret(e.layout.text_len());
            let x = (g.clip_x1 - g.pad - note.width()).max(ox + end.x + 2.0 * cw);
            let col = cx.tone(look, self.notes[i].2);
            cx.painter.text(
                cx.text,
                note,
                (x * s).round(),
                (y as f32) + ((end.y * s).round()),
                col,
            );
        }

        // Composition underline and caret.
        if let Some((at, len, cursor)) = pre {
            let u = cx.line(1.0);
            for rc in e
                .layout
                .selection_rects(e.tabs.to_disp(at)..e.tabs.to_disp(at + len))
            {
                let rp = rect_px(&rc);
                cx.painter
                    .fill(PxRect::new(rp.x0, rp.y1 - u, rp.x1, rp.y1), look.fg);
            }
            let _ = cursor;
        }
        let caret_rel = self.caret.saturating_sub(ls);
        let caret_disp = match pre {
            Some((at, len, c)) => e.tabs.to_disp(at + c.map_or(len, |c| c.1.min(len))),
            None => e.tabs.to_disp(caret_rel),
        };
        if line == caret_line {
            let c = e.layout.caret(caret_disp);
            self.caret_rect = Rect::new(ox + c.x, y as f32 / s + c.y, c.w.max(1.0 / s), c.h);
            if cx.focused && cx.window_focused && sel.is_empty() {
                let x = xr(c.x);
                let top = y + (c.y * s).round() as i32;
                let bot = y + ((c.y + c.h) * s).round() as i32;
                cx.painter
                    .fill(PxRect::new(x, top, x + cx.line(1.0), bot), look.fg);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_whitespace(
        &self,
        painter: &mut Painter<'_>,
        look: &Look,
        bg: Rgba,
        e: &super::lines::Line,
        y: i32,
        ox: f32,
        s: f32,
        cw: f32,
        lh: f32,
    ) {
        let col = bg.mix(&look.muted, 0.7);
        let dot = ((lh * s) / 9.0).round().max(1.0) as i32;
        let tabs: Vec<(usize, usize)> = e.tabs.cells().collect();
        let mut next_tab = tabs.iter().peekable();
        let mut skip_to = 0;
        for (i, c) in e.disp.char_indices() {
            if i < skip_to {
                continue;
            }
            while next_tab.peek().is_some_and(|t| t.0 < i) {
                next_tab.next();
            }
            let at = e.layout.caret(i);
            let (cx0, cy) = (
                ((ox + at.x) * s).round() as i32,
                y + ((at.y + at.h / 2.0) * s).round() as i32,
            );
            if let Some(&&(start, width)) = next_tab.peek()
                && start == i
            {
                // A tab: an arrow shaft across its cells.
                skip_to = start + width;
                let w = (width as f32 * cw * s).round() as i32;
                painter.fill(
                    PxRect::new(cx0 + dot, cy, cx0 + w - dot, cy + 1.max(dot / 2)),
                    col,
                );
            } else if c == ' ' {
                let half = ((cw * s) / 2.0).round() as i32;
                painter.fill(
                    PxRect::new(
                        cx0 + half - dot / 2,
                        cy - dot / 2,
                        cx0 + half - dot / 2 + dot,
                        cy - dot / 2 + dot,
                    ),
                    col,
                );
            }
        }
    }

    fn paint_bars(&mut self, cx: &mut PaintCx<'_, '_>, look: &Look) {
        let sb = cx.look(&cx.theme.scrollbar);
        let s = cx.scale;
        let g = self.g.clone();
        let bw = cx.line(cx.theme.metrics.bevel);
        let min = (cx.theme.metrics.control_h / 2.0 * s).round() as i32;
        let _ = look;
        // Vertical.
        let strip = PxRect::new(
            g.px(g.clip_x1),
            g.px(g.view_top),
            g.px(g.inner.x1),
            g.px(g.view_top + g.view_h),
        );
        let t = scrollbar::thumb(
            strip.h(),
            g.view_h,
            self.content_h(),
            self.offset_est(),
            min,
        );
        self.vbar = t.map(|t| (strip, t));
        let grabbed = matches!(self.drag, super::Drag::VBar(_));
        match t {
            Some(t) => scrollbar::paint(
                cx.painter,
                &sb,
                bw,
                strip,
                scrollbar::vertical_rects(strip, t),
                grabbed,
            ),
            None => {
                if let (false, Some(c)) = (sb.overlay, sb.bg) {
                    cx.painter.fill(strip, c);
                }
            }
        }
        // Horizontal.
        self.hbar = None;
        if g.hbar {
            let strip = PxRect::new(
                g.px(g.inner.x0),
                g.px(g.view_top + g.view_h),
                g.px(g.clip_x1),
                g.px(g.inner.y1),
            );
            let content = self.max_w_seen + self.cw();
            if let Some(t) = scrollbar::thumb(strip.w(), g.view_w, content, self.scroll_x, min) {
                let grabbed = matches!(self.drag, super::Drag::HBar(_));
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bw,
                    strip,
                    scrollbar::horizontal_rects(strip, t),
                    grabbed,
                );
                self.hbar = Some((strip, t));
            }
        }
    }
}
