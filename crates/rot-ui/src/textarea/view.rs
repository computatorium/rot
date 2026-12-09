//! Metrics, geometry, the cache of shaped lines and scrolling.
//!
//! The vertical position is `(top, top_sub)`: the first visible line and the
//! logical pixels scrolled into it. Rows are `lh` tall (a whole number of
//! physical pixels); a wrapped line is several rows. Lines far from the
//! view are never shaped: scrolling by a few rows walks (and shapes) the
//! lines it crosses, jumps (scrollbar, Ctrl+End) set `top` directly.

use rot_text::{TextStyle, TextSystem};

use super::lines::{Line, ROLES, SynStyles, expand_tabs};
use super::{Reveal, TextArea};
use crate::geom::{Bounds, line_px, px};
use crate::theme::{Edge, Look, Theme};

/// Font metrics for the current size and scale.
pub(crate) struct Metrics {
    /// What the metrics were made for: the theme style's key and the zoom
    /// step. A change invalidates everything shaped; comparing it costs no
    /// clone of the style.
    asked: (u64, i16),
    pub(crate) scale: f32,
    /// The style lines are shaped with: its line height makes a row exactly
    /// `lh`.
    pub(crate) style: TextStyle,
    /// Row height, whole physical pixels.
    pub(crate) lh: f32,
    /// Advance of one digit.
    pub(crate) cw: f32,
}

/// Where the parts of the widget are (logical, window coordinates).
#[derive(Clone, Debug, Default)]
pub(crate) struct Geom {
    pub(crate) inner: Bounds,
    pub(crate) pad: f32,
    pub(crate) gutter: f32,
    /// Left edge of the text area (right of the gutter) and its right edge
    /// (left of the scrollbar).
    pub(crate) clip_x0: f32,
    pub(crate) clip_x1: f32,
    /// Where column 0 of an unscrolled line starts.
    pub(crate) text_x0: f32,
    pub(crate) view_top: f32,
    pub(crate) view_h: f32,
    pub(crate) bar: f32,
    pub(crate) hbar: bool,
    pub(crate) wrap_w: Option<f32>,
    /// Width available to unwrapped text.
    pub(crate) view_w: f32,
    pub(crate) scale: f32,
}

impl Geom {
    pub(crate) fn px(&self, v: f32) -> i32 {
        px(v, self.scale)
    }
}

const ZOOM_STEP: f32 = 1.1;

impl TextArea {
    /// Bring state in step with the shared text, then compute metrics,
    /// geometry and the syntax colours for this call. Everything shaped is
    /// dropped when the size, scale, wrap width, tab width or theme changed.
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
        if !self.opts.mono {
            look.text = rot_theme::TextRole::Body;
        }
        let src = theme.text_style(&look);
        let asked = (src.key(), i16::from(self.zoom));
        if self
            .m
            .as_ref()
            .is_some_and(|m| m.asked == asked && m.scale == scale)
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
        });
    }

    /// Intrinsic size: about 60 columns by 10 rows.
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

    /// Rows that fit the view (at least 1).
    pub(crate) fn view_rows(&self) -> usize {
        ((self.g.view_h / self.lh()).floor() as usize).max(1)
    }

    // ── shaped lines ────────────────────────────────────────────────────

    /// Make sure line `n` is shaped.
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
        // The IME's composition sits inside the caret's line.
        let mut pre = None;
        if let Some((p, _)) = &self.preedit
            && !p.is_empty()
            && core.buf.line_of(self.caret) == n
        {
            let rel = core.buf.floor(self.caret).saturating_sub(ls).min(src.len());
            src.insert_str(rel, p);
            pre = Some((rel, p.len()));
        }
        let spans = match &mut core.hl {
            Some(h) => h.spans(core.buf.rope(), n),
            None => Vec::new(),
        };
        let (disp, tabs) = expand_tabs(&src, tab);
        let shift = |p: usize| match pre {
            Some((at, len)) if p > at => p + len,
            _ => p,
        };
        let Some(syn) = self.syn else { return };
        let mut styled: Vec<rot_text::Span> = spans
            .iter()
            .filter(|(_, r)| *r != crate::theme::SynRole::Plain)
            .filter_map(|(r, role)| {
                let (color, bold, italic) = *syn.get(*role as usize)?;
                Some(rot_text::Span {
                    range: tabs.to_disp(shift(r.start))..tabs.to_disp(shift(r.end)),
                    weight: bold.then_some(700.0),
                    italic: italic.then_some(true),
                    color: Some(color),
                    ..rot_text::Span::default()
                })
            })
            .collect();
        // The composition is an underline over the text it will become.
        if let Some((at, len)) = pre {
            styled.push(rot_text::Span::preedit(
                tabs.to_disp(at)..tabs.to_disp(at + len),
            ));
        }
        let layout = ts.layout_rich(&disp, &m.style, &styled, self.g.wrap_w, scale);
        self.shaped += 1;
        self.max_w_seen = self.max_w_seen.max(layout.width());
        let rows = layout.line_count().max(1);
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
                rows,
            },
        );
    }

    /// Rows of line `n`: shaped when wrapping, always 1 otherwise.
    pub(crate) fn rows_of(&mut self, ts: &mut TextSystem, n: usize) -> usize {
        if !self.opts.wrap {
            return 1;
        }
        self.ensure(ts, n);
        self.cache.get(&n).map_or(1, |l| l.rows)
    }

    /// Drop shaped lines far from the view.
    pub(crate) fn evict(&mut self) {
        let keep = self.view_rows() * 2 + 32;
        if self.cache.len() <= keep * 2 {
            return;
        }
        let (a, b) = (self.visible.start, self.visible.end);
        let (lo, hi) = (a.saturating_sub(keep / 2), b + keep / 2);
        self.cache.retain(|l, _| (lo..hi).contains(l));
    }

    /// Rebuild cached lines whose highlight changed since the last paint.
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

    // ── scrolling ───────────────────────────────────────────────────────

    /// Whether all lines fit the view (no vertical scrolling).
    fn fits(&self) -> bool {
        let n = self.doc.borrow().core.buf.line_count();
        let extra: usize = self.cache.values().map(|l| l.rows - 1).sum();
        (n + extra) as f32 * self.lh() <= self.g.view_h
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

    /// Scroll by `dy` logical px (positive = down); true if it moved.
    pub(crate) fn scroll_by(&mut self, ts: &mut TextSystem, dy: f32) -> bool {
        let before = (self.top, self.top_sub);
        let lh = self.lh();
        let n = self.doc.borrow().core.buf.line_count();
        let scale = self.g.scale.max(1.0);
        let mut sub = self.top_sub + dy;
        let mut top = self.top;
        loop {
            let h = self.rows_of(ts, top) as f32 * lh;
            if sub >= h && top + 1 < n {
                sub -= h;
                top += 1;
            } else {
                break;
            }
        }
        while sub < 0.0 && top > 0 {
            top -= 1;
            sub += self.rows_of(ts, top) as f32 * lh;
        }
        self.top = top;
        self.top_sub = crate::geom::px((sub.max(0.0)) * scale, 1.0) as f32 / scale;
        self.clamp_scroll();
        before != (self.top, self.top_sub)
    }

    /// Approximate scroll offset in px (exact without wrapping).
    pub(crate) fn offset_est(&self) -> f32 {
        self.top as f32 * self.lh() + self.top_sub
    }

    /// Approximate height of all content in px, with room to scroll the
    /// last line to the top.
    pub(crate) fn content_h(&self) -> f32 {
        let n = self.doc.borrow().core.buf.line_count();
        let extra: usize = self.cache.values().map(|l| l.rows - 1).sum();
        let full = (n + extra) as f32 * self.lh();
        if self.fits() {
            full
        } else {
            full + (self.g.view_h - self.lh()).max(0.0)
        }
    }

    /// Jump to the estimated offset `o` (scrollbar drag).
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

    /// Carry out a pending reveal (needs shaped lines, so at paint time).
    pub(crate) fn apply_reveal(&mut self, ts: &mut TextSystem) {
        let Some(r) = self.reveal.take() else { return };
        let (byte, center) = match r {
            Reveal::Caret => (self.caret, false),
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
        if far || center {
            // Land on the line (a centred reveal puts it in the middle).
            if far || line < self.top || line >= self.top + rows_view {
                self.top = line.saturating_sub(if center { rows_view / 2 } else { 0 });
                self.top_sub = 0.0;
            }
        }
        self.ensure(ts, line);
        let Some(e) = self.cache.get(&line) else {
            return;
        };
        let disp = e.tabs.to_disp(rel);
        let c = e.layout.caret(disp);
        let (row_y, x) = (c.y, c.x);
        // Vertical.
        if line < self.top || (line == self.top && row_y < self.top_sub) {
            self.top = line;
            self.top_sub = row_y;
        } else {
            let mut y = -self.top_sub;
            for l in self.top..line {
                y += self.rows_of(ts, l) as f32 * lh;
            }
            let bottom = y + row_y + lh;
            if bottom > self.g.view_h {
                self.scroll_by(ts, bottom - self.g.view_h);
            }
        }
        // Horizontal.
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

    /// The lines on screen as text, for assistive technology (bounded).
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
