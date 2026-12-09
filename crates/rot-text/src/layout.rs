//! Laid-out text: metrics, hit-testing, carets and selection geometry.

use std::ops::Range;
use std::rc::Rc;

use parley::{Affinity, Cursor, Selection};

use crate::segment::is_grapheme_boundary;
use crate::shape::WidthKey;
use crate::style::Ink;
use crate::{Align, Rect};

/// One visual line, in logical pixels relative to the layout origin.
#[derive(Clone, Debug, PartialEq)]
pub struct LineInfo {
    /// Top of the line box.
    pub y: f32,
    pub height: f32,
    /// Baseline, from the layout top.
    pub baseline: f32,
    /// Advance of the line's content.
    pub width: f32,
    /// Byte range of the source text.
    pub range: Range<usize>,
}

/// Caret motions that depend on the layout (visual order, line geometry).
/// Logical word and grapheme steps are free functions on the text
/// ([`crate::prev_word`], [`crate::next_grapheme`], …).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// One grapheme visually left (correct in mixed-direction text).
    Left,
    Right,
    /// One word visually left.
    WordLeft,
    WordRight,
    /// Start / end of the visual line.
    LineStart,
    LineEnd,
    Up,
    Down,
}

/// A shaped, line-broken paragraph. Built by [`crate::TextSystem::layout`],
/// [`crate::TextSystem::layout_cached`] or a [`crate::Paragraph`].
///
/// Invariant: lines are always broken (the constructor breaks once), so
/// every accessor sees a complete layout. All coordinates in and out are
/// logical pixels relative to the layout's top-left corner; `inner` is in
/// physical pixels (`scale` times larger).
///
/// Cloning is cheap (the shaped data is shared; a re-break copies it first),
/// so a cached layout can be handed out by value.
#[derive(Clone)]
pub struct TextLayout {
    pub(crate) inner: Rc<parley::Layout<Ink>>,
    pub(crate) scale: f32,
    text_len: usize,
    align: Align,
    /// The wrap width the lines were last broken at.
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
    /// Wrap a shaped layout and break it at `max_width` logical px.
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

    /// The wrap width the lines are broken at.
    pub(crate) fn width_key(&self) -> WidthKey {
        self.broken
    }

    /// Break the lines again at `width` (no wrap: one line per paragraph)
    /// and align them, without reshaping. Alignment is set
    /// *before* breaking because parley applies it as part of the break.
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

    /// Minimum and maximum content widths (logical px): the widest
    /// unbreakable fragment, and the width with no soft break taken.
    /// Computed from the shaped runs, so it does not depend on the current
    /// line breaks. Not meaningful for mixed-direction text (parley).
    pub(crate) fn content_widths(&self) -> (f32, f32) {
        let w = self.inner.calculate_content_widths();
        (w.min / self.scale, w.max / self.scale)
    }

    /// For each grapheme boundary of the first line, in logical order, the
    /// byte offset and the advance of the text before it (logical px).
    /// `text` must be the laid-out text. Used to cut a line to a width.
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

    /// Display scale the layout was shaped for.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Width of the widest line (logical px).
    pub fn width(&self) -> f32 {
        self.inner.width() / self.scale
    }

    /// Total height of all lines (logical px). Never zero for empty text:
    /// an empty layout still has one line of the style's height.
    pub fn height(&self) -> f32 {
        self.inner.height() / self.scale
    }

    /// Ascent of the paragraph's base font (logical px).
    pub fn ascent(&self) -> f32 {
        self.inner
            .root_span_metrics()
            .map_or(0.0, |m| m.ascent / self.scale)
    }

    /// Descent of the paragraph's base font (positive, logical px).
    pub fn descent(&self) -> f32 {
        self.inner
            .root_span_metrics()
            .map_or(0.0, |m| m.descent / self.scale)
    }

    /// Baseline of the first line from the top (logical px).
    pub fn first_baseline(&self) -> f32 {
        self.inner.first_baseline().unwrap_or(0.0) / self.scale
    }

    /// Byte length of the laid-out text.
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

    /// Byte index of the caret position nearest to a point (logical px,
    /// relative to the layout origin). Always on a cluster boundary.
    pub fn hit(&self, x: f32, y: f32) -> usize {
        Cursor::from_point(&self.inner, x * self.scale, y * self.scale).index()
    }

    /// Caret rectangle (1 logical px wide) for byte index `index`.
    pub fn caret(&self, index: usize) -> Rect {
        let c =
            Cursor::from_byte_index(&self.inner, index.min(self.text_len), Affinity::Downstream);
        let b = c.geometry(&self.inner, self.scale);
        self.rect(b)
    }

    /// Selection highlight rectangles for a byte range (one or more per
    /// line; mixed-direction text yields several).
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.selection_rects_with(range, |r| rects.push(r));
        rects
    }

    /// [`Self::selection_rects`] handed to `f` one at a time: painting a
    /// selection allocates nothing.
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

    /// Move a caret. Returns the new byte index.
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
