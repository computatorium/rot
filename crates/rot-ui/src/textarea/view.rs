use rot_text::{TextStyle, TextSystem};

use super::lines::{Line, ROLES, SynStyles, expand_tabs};
use super::rich::{CharStyle, ListKind, Para};
use super::sel::LineSpans;
use super::{Reveal, TextArea};
use crate::geom::{Bounds, PxRect, line_px, px};
use crate::theme::{Edge, Look, Theme};
use crate::widget::Cx;

pub(crate) struct Metrics {
    asked: (u64, i16),
    pub(crate) scale: f32,

    pub(crate) style: TextStyle,

    pub(crate) lh: f32,

    pub(crate) cw: f32,

    ink: Ink,
}

#[derive(Clone, Copy, PartialEq)]
struct Ink {
    fg: rot_theme::Rgba,
    bg: rot_theme::Rgba,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Geom {
    pub(crate) inner: Bounds,
    pub(crate) pad: f32,
    pub(crate) gutter: f32,

    pub(crate) clip_x0: f32,
    pub(crate) clip_x1: f32,

    pub(crate) text_x0: f32,
    pub(crate) view_top: f32,
    pub(crate) view_h: f32,
    pub(crate) bar: f32,
    pub(crate) hbar: bool,
    pub(crate) wrap_w: Option<f32>,

    pub(crate) view_w: f32,
    pub(crate) scale: f32,
}

impl Geom {
    pub(crate) fn px(&self, v: f32) -> i32 {
        px(v, self.scale)
    }

    pub(crate) fn vbar_strip(&self) -> PxRect {
        PxRect::new(
            self.px(self.clip_x1),
            self.px(self.view_top),
            self.px(self.inner.x1),
            self.px(self.view_top + self.view_h),
        )
    }

    pub(crate) fn hbar_strip(&self) -> PxRect {
        PxRect::new(
            self.px(self.inner.x0),
            self.px(self.view_top + self.view_h),
            self.px(self.clip_x1),
            self.px(self.inner.y1),
        )
    }

    fn logical(&self, x0: f32, x1: f32, y0: i32, y1: i32) -> Bounds {
        let s = self.scale.max(f32::EPSILON);
        Bounds::new(x0, (y0 - 1) as f32 / s, x1, (y1 + 1) as f32 / s)
    }

    fn strip_bounds(&self, r: PxRect) -> Bounds {
        let s = self.scale.max(f32::EPSILON);
        self.logical((r.x0 - 1) as f32 / s, (r.x1 + 1) as f32 / s, r.y0, r.y1)
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Shown {
    view: View,
    cursor: Cursor,
    lines: LineSpans,
    content_h: u32,
    max_w: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct View {
    top: usize,
    top_sub: u32,
    scroll_x: u32,
    view_h: u32,
    gutter: u32,
    wrap_w: Option<u32>,
    hbar: bool,
    vgrab: bool,
    hgrab: bool,
    zoom: i8,
}

#[derive(Clone, Copy, PartialEq)]
struct Cursor {
    sels: u64,
    preedit: Option<(usize, Option<(usize, usize)>)>,
}

const ZOOM_STEP: f32 = 1.1;

impl TextArea {
    pub(crate) fn prepare(
        &mut self,
        ts: &mut TextSystem,
        theme: &Theme,
        look: &Look,
        scale: f32,
        bounds: Bounds,
    ) {
        self.sync();
        self.ensure_metrics(ts, theme, look, scale);
        let Some(m) = &self.m else { return };
        let (lh, cw) = (m.lh, m.cw);
        let lines = self.doc.borrow().core.buf.line_count();
        let digits = lines.max(1).ilog10() as usize + 1;
        let digits = digits.max(3) as f32;

        let bevel = if look.edge == Edge::Flat {
            0
        } else {
            line_px(theme.metrics.bevel, scale)
        };
        let inset = (bevel + line_px(theme.metrics.border, scale)) as f32 / scale;
        let inner = Bounds::new(
            bounds.x0 + inset,
            bounds.y0 + inset,
            (bounds.x1 - inset).max(bounds.x0 + inset),
            (bounds.y1 - inset).max(bounds.y0 + inset),
        );
        let pad = look.pad_x;
        let gutter = if self.opts.line_numbers {
            digits * cw + 2.0 * pad
        } else {
            0.0
        };
        let bar = theme.metrics.scrollbar;
        let clip_x0 = (inner.x0 + gutter).min(inner.x1);
        let clip_x1 = (inner.x1 - bar).max(clip_x0);
        let text_x0 = clip_x0 + pad;
        let view_w = (clip_x1 - text_x0 - pad).max(cw);
        let hbar = !self.opts.wrap && self.max_w_seen > view_w;
        let g = Geom {
            inner,
            pad,
            gutter,
            clip_x0,
            clip_x1,
            text_x0,
            view_top: inner.y0,
            view_h: (inner.y1 - inner.y0 - if hbar { bar } else { 0.0 }).max(lh),
            bar,
            hbar,
            wrap_w: self.opts.wrap.then_some(view_w),
            view_w,
            scale,
        };
        let wrap_key = g.wrap_w.map(|w| px(w, scale));
        if wrap_key != self.wrap_key || self.opts.tab_width != self.tab_key {
            self.cache.clear();
            self.wrap_key = wrap_key;
            self.tab_key = self.opts.tab_width;
        }
        self.g = g;
        let syn: SynStyles = ROLES.map(|r| theme.syntax(r));
        if self.syn != Some(syn) {
            self.cache.clear();
            self.syn = Some(syn);
        }
        self.clamp_scroll();
    }

    fn ensure_metrics(&mut self, ts: &mut TextSystem, theme: &Theme, look: &Look, scale: f32) {
        let mut look = look.clone();
        let rich = self.is_rich();
        if !self.opts.mono || rich {
            look.text = rot_theme::TextRole::Body;
        }
        let mut src = theme.text_style(&look).clone();
        if rich {
            src = src.family(&theme.tokens.typography.document_family);
        }
        let asked = (src.key(), i16::from(self.zoom));
        let ink = Ink {
            fg: look.fg,
            bg: look
                .bg
                .or(theme.window.bg)
                .unwrap_or(theme.tokens.colors.background),
        };
        if self
            .m
            .as_ref()
            .is_some_and(|m| m.asked == asked && m.scale == scale && m.ink == ink)
        {
            return;
        }
        let mut base = src.clone();
        base.size *= ZOOM_STEP.powi(i32::from(self.zoom));
        let probe = ts.layout("0", &base, None, scale);
        let h0 = probe.height().max(1.0 / scale);
        let lh = ((h0 * scale).ceil() / scale).max(1.0 / scale);
        let mut style = base.clone();
        style.line_height = base.line_height * lh / h0;
        self.cache.clear();
        self.max_w_seen = 0.0;
        self.m = Some(Metrics {
            asked,
            scale,
            style,
            lh,
            cw: probe.width().max(1.0),
            ink,
        });
    }

    pub(crate) fn measure_size(
        &mut self,
        ts: &mut TextSystem,
        theme: &Theme,
        look: &Look,
        scale: f32,
    ) -> (f32, f32) {
        self.ensure_metrics(ts, theme, look, scale);
        let Some(m) = &self.m else {
            return (0.0, 0.0);
        };
        let frame = 2.0 * (theme.metrics.bevel + theme.metrics.border);
        (
            60.0 * m.cw + 2.0 * look.pad_x + theme.metrics.scrollbar + frame,
            10.0 * m.lh + frame,
        )
    }

    pub(crate) fn lh(&self) -> f32 {
        self.m.as_ref().map_or(1.0, |m| m.lh)
    }

    pub(crate) fn cw(&self) -> f32 {
        self.m.as_ref().map_or(1.0, |m| m.cw)
    }

    pub(crate) fn view_rows(&self) -> usize {
        ((self.g.view_h / self.lh()).floor() as usize).max(1)
    }

    pub(crate) fn ensure(&mut self, ts: &mut TextSystem, n: usize) {
        if self.cache.contains_key(&n) {
            return;
        }
        let Some(m) = &self.m else { return };
        let (scale, tab) = (m.scale, usize::from(self.opts.tab_width));
        let doc = std::rc::Rc::clone(&self.doc);
        let mut d = doc.borrow_mut();
        let core = &mut d.core;
        let n = n.min(core.buf.line_count() - 1);
        let ls = core.buf.line_start(n);
        let mut src = core.buf.line_text(n);

        let mut pre = None;
        if let Some((p, _)) = &self.preedit
            && !p.is_empty()
            && core.buf.line_of(self.sels.primary().caret) == n
        {
            let rel = core
                .buf
                .floor(self.sels.primary().caret)
                .saturating_sub(ls)
                .min(src.len());
            src.insert_str(rel, p);
            pre = Some((rel, p.len()));
        }
        let spans = match &mut core.hl {
            Some(h) => h.spans(core.buf.rope(), n),
            None => Vec::new(),
        };
        let (expanded, tabs) = expand_tabs(&src, tab);
        let para = core.rich.as_ref().map(|r| (r.para(n), r.number_of(n)));
        let lead = match para.map(|(p, k)| (p.list, k)) {
            Some((ListKind::Bullet, _)) => "\u{2022} ".to_string(),
            Some((ListKind::Number, k)) => format!("{k}. "),
            Some((ListKind::Check { done: false }, _)) => "\u{2610} ".to_string(),
            Some((ListKind::Check { done: true }, _)) => "\u{2611} ".to_string(),
            Some((ListKind::None, _)) | None => String::new(),
        };
        let disp = if lead.is_empty() {
            expanded
        } else {
            format!("{lead}{expanded}")
        };
        let at = |p: usize| {
            let p = match pre {
                Some((at, len)) if p > at => p + len,
                _ => p,
            };
            lead.len() + tabs.to_disp(p)
        };
        let Some(syn) = self.syn else { return };
        let mut styled: Vec<rot_text::Span> = spans
            .iter()
            .filter(|(_, r)| *r != crate::theme::SynRole::Plain)
            .filter_map(|(r, role)| {
                let (color, bold, italic) = *syn.get(*role as usize)?;
                Some(rot_text::Span {
                    range: at(r.start)..at(r.end),
                    weight: bold.then_some(700.0),
                    italic: italic.then_some(true),
                    color: Some(color),
                    ..rot_text::Span::default()
                })
            })
            .collect();
        if let Some(rich) = &core.rich {
            let le = core.buf.line_end(n);
            styled.extend(rich.runs_in(ls, le).map(|run| {
                let (a, b) = (run.range.start.max(ls) - ls, run.range.end.min(le) - ls);
                span_of(&run.style, at(a)..at(b), m.style.size, m.ink)
            }));
            if let Some((
                Para {
                    list: ListKind::Check { done: true },
                    ..
                },
                _,
            )) = para
            {
                styled.push(rot_text::Span::new(lead.len()..disp.len()).strikethrough());
            }
        }
        if let Some((p, len)) = pre {
            styled.push(rot_text::Span::preedit(
                lead.len() + tabs.to_disp(p)..lead.len() + tabs.to_disp(p + len),
            ));
        }
        let aligned;
        let style = match para.map(|(p, _)| p.align) {
            Some(a) if a != rot_text::Align::Start => {
                aligned = m.style.clone().with_align(a);
                &aligned
            }
            _ => &m.style,
        };
        let layout = ts.layout_rich(&disp, style, &styled, self.g.wrap_w, scale);
        self.shaped += 1;
        self.max_w_seen = self.max_w_seen.max(layout.width());
        let h = if self.opts.wrap || para.is_some() {
            let h = layout.height().max(m.lh);
            (h * scale).ceil() / scale
        } else {
            m.lh
        };
        self.cache.insert(
            n,
            Line {
                layout,
                plain: None,
                number: None,
                note: None,
                tabs,
                spans,
                disp,
                lead: lead.len(),
                h,
            },
        );
    }

    pub(crate) fn height_of(&mut self, ts: &mut TextSystem, n: usize) -> f32 {
        if !self.opts.wrap && !self.is_rich() {
            return self.lh();
        }
        self.ensure(ts, n);
        self.cache.get(&n).map_or(self.lh(), |l| l.h)
    }

    pub(crate) fn evict(&mut self) {
        let keep = self.view_rows() * 2 + 32;
        if self.cache.len() <= keep * 2 {
            return;
        }
        let (a, b) = (self.visible.start, self.visible.end);
        let (lo, hi) = (a.saturating_sub(keep / 2), b + keep / 2);
        self.cache.retain(|l, _| (lo..hi).contains(l));
    }

    pub(crate) fn recheck(&mut self) {
        let Some(from) = self.recheck_from.take() else {
            return;
        };
        let doc = std::rc::Rc::clone(&self.doc);
        let mut d = doc.borrow_mut();
        let core = &mut d.core;
        let mut lines: Vec<usize> = self.cache.keys().copied().filter(|l| *l >= from).collect();
        lines.sort_unstable();
        for l in lines {
            let fresh = match &mut core.hl {
                Some(h) => h.spans(core.buf.rope(), l),
                None => Vec::new(),
            };
            if self.cache.get(&l).is_some_and(|e| e.spans != fresh) {
                self.cache.remove(&l);
            }
        }
    }

    fn fits(&self) -> bool {
        self.content_full() <= self.g.view_h
    }

    pub(crate) fn clamp_scroll(&mut self) {
        let n = self.doc.borrow().core.buf.line_count();
        self.top = self.top.min(n - 1);
        if self.fits() {
            self.top = 0;
            self.top_sub = 0.0;
        }
        if self.top + 1 >= n {
            self.top_sub = 0.0;
        }
        self.top_sub = self.top_sub.max(0.0);
        let max_x = (self.max_w_seen - self.g.view_w).max(0.0);
        self.scroll_x = if self.opts.wrap {
            0.0
        } else {
            self.scroll_x.clamp(0.0, max_x)
        };
    }

    pub(crate) fn scroll_by(&mut self, ts: &mut TextSystem, dy: f32) -> bool {
        let before = (self.top, self.top_sub);
        let n = self.doc.borrow().core.buf.line_count();
        let scale = self.g.scale.max(1.0);
        let mut sub = self.top_sub + dy;
        let mut top = self.top;
        loop {
            let h = self.height_of(ts, top);
            if sub >= h && top + 1 < n {
                sub -= h;
                top += 1;
            } else {
                break;
            }
        }
        while sub < 0.0 && top > 0 {
            top -= 1;
            sub += self.height_of(ts, top);
        }
        self.top = top;
        self.top_sub = crate::geom::px((sub.max(0.0)) * scale, 1.0) as f32 / scale;
        self.clamp_scroll();
        before != (self.top, self.top_sub)
    }

    pub(crate) fn offset_est(&self) -> f32 {
        self.top as f32 * self.lh() + self.top_sub
    }

    pub(crate) fn content_h(&self) -> f32 {
        let full = self.content_full();
        if self.fits() {
            full
        } else {
            full + (self.g.view_h - self.lh()).max(0.0)
        }
    }

    fn content_full(&self) -> f32 {
        let n = self.doc.borrow().core.buf.line_count();
        let lh = self.lh();
        let extra: f32 = self.cache.values().map(|l| (l.h - lh).max(0.0)).sum();
        n as f32 * lh + extra
    }

    pub(crate) fn set_offset_est(&mut self, o: f32) {
        let lh = self.lh();
        let n = self.doc.borrow().core.buf.line_count();
        let o = o.clamp(0.0, (n - 1) as f32 * lh);
        self.top = (o / lh).floor() as usize;
        let scale = self.g.scale.max(1.0);
        self.top_sub =
            (crate::geom::px((o - self.top as f32 * lh) * scale, 1.0) as f32 / scale).min(lh);
        self.clamp_scroll();
    }

    pub(crate) fn apply_reveal(&mut self, ts: &mut TextSystem) {
        let Some(r) = self.reveal.take() else { return };
        let (byte, center) = match r {
            Reveal::Caret => (self.sels.primary().caret, false),
            Reveal::At { byte, center } => (byte, center),
        };
        let (line, rel) = {
            let d = self.doc.borrow();
            let b = d.core.buf.floor(byte);
            let l = d.core.buf.line_of(b);
            (l, b - d.core.buf.line_start(l))
        };
        let (lh, rows_view) = (self.lh(), self.view_rows());
        let far = line + 4 * rows_view < self.top || line > self.top + 4 * rows_view;
        if (far || center) && (far || line < self.top || line >= self.top + rows_view) {
            self.top = line.saturating_sub(if center { rows_view / 2 } else { 0 });
            self.top_sub = 0.0;
        }
        self.ensure(ts, line);
        let Some(e) = self.cache.get(&line) else {
            return;
        };
        let disp = e.to_disp(rel);
        let c = e.layout.caret(disp);
        let (row_y, x, row_h) = (c.y, c.x, c.h.max(lh));

        if line < self.top || (line == self.top && row_y < self.top_sub) {
            self.top = line;
            self.top_sub = row_y;
        } else {
            let mut y = -self.top_sub;
            for l in self.top..line {
                y += self.height_of(ts, l);
            }
            let bottom = y + row_y + row_h;
            if bottom > self.g.view_h {
                self.scroll_by(ts, bottom - self.g.view_h);
            }
        }

        if !self.opts.wrap {
            let margin = 2.0 * self.cw();
            if x < self.scroll_x {
                self.scroll_x = (x - margin).max(0.0);
            } else if x + self.cw() > self.scroll_x + self.g.view_w {
                self.scroll_x = x + self.cw() + margin - self.g.view_w;
            }
        }
        self.clamp_scroll();
    }

    pub(crate) fn visible_text(&self) -> String {
        const LIMIT: usize = 64 << 10;
        let d = self.doc.borrow();
        let buf = &d.core.buf;
        let first = self.top.min(buf.line_count() - 1);
        let last = (first + self.view_rows() + 1).min(buf.line_count()) - 1;
        let r = buf.line_start(first)..buf.line_end(last).min(buf.line_start(first) + LIMIT);
        buf.slice(r)
    }
}

impl TextArea {
    pub(crate) fn shown(&self) -> Shown {
        let lines = {
            let d = self.doc.borrow();
            self.sels.line_spans(|p| d.core.buf.line_of(p))
        };
        let sels = {
            use std::hash::{Hash, Hasher};
            let mut h = rot_base::FastHasher::default();
            self.sels.main_index().hash(&mut h);
            for s in self.sels.iter() {
                (s.anchor, s.caret).hash(&mut h);
            }
            h.finish()
        };
        Shown {
            view: View {
                top: self.top,
                top_sub: self.top_sub.to_bits(),
                scroll_x: self.scroll_x.to_bits(),
                view_h: self.g.view_h.to_bits(),
                gutter: self.g.gutter.to_bits(),
                wrap_w: self.g.wrap_w.map(f32::to_bits),
                hbar: self.g.hbar,
                vgrab: matches!(self.drag, super::Drag::VBar(_)),
                hgrab: matches!(self.drag, super::Drag::HBar(_)),
                zoom: self.zoom,
            },
            cursor: Cursor {
                sels,
                preedit: self.preedit.as_ref().map(|(t, c)| (t.len(), *c)),
            },
            lines,
            content_h: self.content_h().to_bits(),
            max_w: self.max_w_seen.to_bits(),
        }
    }

    pub(crate) fn damage_since(&mut self, cx: &mut Cx<'_>, before: &Shown, version: u64) {
        let edited = {
            let d = self.doc.borrow();
            if d.core.version() == version {
                Some(None)
            } else {
                d.core
                    .since(version)
                    .map(|edits| edits.map(|e| e.first_line).min())
            }
        };
        let look = cx.look(&cx.theme.editor);
        self.prepare(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        self.recheck();
        self.apply_reveal(cx.text);
        self.shape_visible(cx.text);
        let after = self.shown();
        let Some(edited) = edited.filter(|_| after.view == before.view) else {
            cx.repaint();
            return;
        };
        if edited.is_none() && after == *before {
            return;
        }
        let (x0, x1) = (cx.bounds.x0, cx.bounds.x1);
        if let Some(line) = edited
            && let Some((y0, _)) = self.rows_px(cx.text, line.max(self.top), usize::MAX)
        {
            cx.repaint_rect(self.g.logical(x0, x1, y0, self.g.px(cx.bounds.y1)));
        }
        for &(a, b) in before.lines.as_slice().iter().chain(after.lines.as_slice()) {
            if let Some((y0, y1)) = self.rows_px(cx.text, a, b) {
                cx.repaint_rect(self.g.logical(x0, x1, y0, y1));
            }
        }
        if after.content_h != before.content_h {
            cx.repaint_rect(self.g.strip_bounds(self.g.vbar_strip()));
        }
        if after.max_w != before.max_w {
            cx.repaint_rect(self.g.strip_bounds(self.g.hbar_strip()));
        }
    }

    fn rows_px(&mut self, ts: &mut TextSystem, first: usize, last: usize) -> Option<(i32, i32)> {
        if last < self.top {
            return None;
        }
        let vb = self.g.px(self.g.view_top + self.g.view_h);
        let n = self.doc.borrow().core.buf.line_count();
        let mut y = self.g.px(self.g.view_top) - self.g.px(self.top_sub);
        let mut start = None;
        let mut line = self.top;
        while y < vb && line < n {
            if line >= first && start.is_none() {
                start = Some(y);
            }
            let h = self.height_of(ts, line);
            y += self.g.px(h);
            if line >= last {
                break;
            }
            line += 1;
        }
        if line >= n && y < vb {
            start = start.or(Some(y));
        }
        start.map(|s| (s, y.min(vb)))
    }
}

fn span_of(c: &CharStyle, range: std::ops::Range<usize>, base: f32, ink: Ink) -> rot_text::Span {
    let min = rot_theme::TEXT_CONTRAST;
    let color = match (c.color, c.highlight) {
        (Some(col), Some(hl)) => Some(col.ensure_contrast(&hl, min)),
        (None, Some(hl)) => Some(rot_theme::Rgba::text_on(&hl, &[ink.fg, ink.bg], min)),
        (Some(col), None) => Some(col.ensure_contrast(&ink.bg, min)),
        (None, None) => None,
    };
    rot_text::Span {
        range,
        weight: c.bold.then_some(rot_theme::WEIGHT_STRONG),
        italic: c.italic.then_some(true),
        color,
        size: (c.size != super::rich::SizeStep::Normal).then(|| base * c.size.factor()),
        family: c.family.as_deref().map(str::to_string),
        underline: c.underline || c.link.is_some(),
        strikethrough: c.strike,
        background: c.highlight,
    }
}
