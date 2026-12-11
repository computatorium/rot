use std::ops::Range;
use std::rc::Rc;

use parley::{Affinity, Cursor, Selection};

use crate::segment::is_grapheme_boundary;
use crate::shape::WidthKey;
use crate::style::Ink;
use crate::{Align, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct LineInfo {
    pub y: f32,
    pub height: f32,

    pub baseline: f32,

    pub width: f32,

    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,

    WordLeft,
    WordRight,

    LineStart,
    LineEnd,
    Up,
    Down,
}

#[derive(Clone)]
pub struct TextLayout {
    pub(crate) inner: Rc<parley::Layout<Ink>>,
    pub(crate) scale: f32,
    text_len: usize,
    align: Align,

    broken: WidthKey,
}

impl std::fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextLayout")
            .field("scale", &self.scale)
            .field("text_len", &self.text_len)
            .field("width", &self.width())
            .field("height", &self.height())
            .finish()
    }
}

impl TextLayout {
    pub(crate) fn new(
        inner: parley::Layout<Ink>,
        scale: f32,
        text_len: usize,
        align: Align,
        width: WidthKey,
    ) -> TextLayout {
        let mut l = TextLayout {
            inner: Rc::new(inner),
            scale,
            text_len,
            align,
            broken: width,
        };
        l.rebreak(width);
        l
    }

    pub(crate) fn width_key(&self) -> WidthKey {
        self.broken
    }

    pub(crate) fn rebreak(&mut self, width: WidthKey) {
        self.broken = width;
        let align = match self.align {
            Align::Start => parley::Alignment::Start,
            Align::End => parley::Alignment::End,
            Align::Center => parley::Alignment::Center,
        };
        let inner = Rc::make_mut(&mut self.inner);
        inner.set_alignment(align, parley::AlignmentOptions::default());
        inner.break_all_lines(width.px().map(|w| w * self.scale));
    }

    pub(crate) fn content_widths(&self) -> (f32, f32) {
        let w = self.inner.calculate_content_widths();
        (w.min / self.scale, w.max / self.scale)
    }

    pub(crate) fn prefix_advances(&self, text: &str) -> Vec<(usize, f32)> {
        let Some(line) = self.inner.lines().next() else {
            return Vec::new();
        };
        let mut clusters: Vec<(usize, usize, f32)> = line
            .runs()
            .flat_map(|r| r.clusters())
            .map(|c| {
                let r = c.text_range();
                (r.start, r.end, c.advance() / self.scale)
            })
            .collect();
        clusters.sort_unstable_by_key(|c| c.0);
        let mut sum = 0.0;
        let mut out = Vec::with_capacity(clusters.len());
        for (_, end, adv) in clusters {
            sum += adv;
            if is_grapheme_boundary(text, end) {
                out.push((end, sum));
            }
        }
        out
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn width(&self) -> f32 {
        self.inner.width() / self.scale
    }

    pub fn height(&self) -> f32 {
        self.inner.height() / self.scale
    }

    pub fn ascent(&self) -> f32 {
        self.inner
            .root_span_metrics()
            .map_or(0.0, |m| m.ascent / self.scale)
    }

    pub fn descent(&self) -> f32 {
        self.inner
            .root_span_metrics()
            .map_or(0.0, |m| m.descent / self.scale)
    }

    pub fn first_baseline(&self) -> f32 {
        self.inner.first_baseline().unwrap_or(0.0) / self.scale
    }

    pub fn centred_top(&self, top: i32, height: i32) -> f32 {
        let baseline = self.inner.first_baseline().unwrap_or(0.0);
        let lead = (height as f32 - self.inner.height()) / 2.0 + baseline;
        (top + rot_base::px(lead, 1.0)) as f32 - baseline
    }

    pub fn text_len(&self) -> usize {
        self.text_len
    }

    pub fn is_rtl(&self) -> bool {
        self.inner.is_rtl()
    }

    pub fn line_count(&self) -> usize {
        self.inner.len()
    }

    pub fn lines(&self) -> impl Iterator<Item = LineInfo> + '_ {
        let s = self.scale;
        self.inner.lines().map(move |l| {
            let m = l.metrics();
            LineInfo {
                y: m.block_min_coord / s,
                height: (m.block_max_coord - m.block_min_coord) / s,
                baseline: m.baseline / s,
                width: m.advance / s,
                range: l.text_range(),
            }
        })
    }

    pub fn hit(&self, x: f32, y: f32) -> usize {
        Cursor::from_point(&self.inner, x * self.scale, y * self.scale).index()
    }

    pub fn caret(&self, index: usize) -> Rect {
        let c =
            Cursor::from_byte_index(&self.inner, index.min(self.text_len), Affinity::Downstream);
        let b = c.geometry(&self.inner, self.scale);
        self.rect(b)
    }

    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.selection_rects_with(range, |r| rects.push(r));
        rects
    }

    pub fn selection_rects_with(&self, range: Range<usize>, mut f: impl FnMut(Rect)) {
        if range.start == range.end {
            return;
        }
        let a = Cursor::from_byte_index(
            &self.inner,
            range.start.min(self.text_len),
            Affinity::Downstream,
        );
        let focus = Cursor::from_byte_index(
            &self.inner,
            range.end.min(self.text_len),
            Affinity::Upstream,
        );
        Selection::new(a, focus).geometry_with(&self.inner, |b, _| f(self.rect(b)));
    }

    pub fn move_caret(&self, index: usize, motion: Motion) -> usize {
        let sel =
            Selection::from_byte_index(&self.inner, index.min(self.text_len), Affinity::Downstream);
        let l = &self.inner;
        let s = match motion {
            Motion::Left => sel.previous_visual(l, false),
            Motion::Right => sel.next_visual(l, false),
            Motion::WordLeft => sel.previous_visual_word(l, false),
            Motion::WordRight => sel.next_visual_word(l, false),
            Motion::LineStart => sel.line_start(l, false),
            Motion::LineEnd => sel.line_end(l, false),
            Motion::Up => sel.previous_line(l, false),
            Motion::Down => sel.next_line(l, false),
        };
        s.focus().index()
    }

    fn rect(&self, b: parley::BoundingBox) -> Rect {
        let s = f64::from(self.scale);
        Rect {
            x: (b.x0 / s) as f32,
            y: (b.y0 / s) as f32,
            w: ((b.x1 - b.x0) / s) as f32,
            h: ((b.y1 - b.y0) / s) as f32,
        }
    }
}
