//! Laid-out text: metrics, hit-testing, carets and selection geometry.

use std::ops::Range;

use parley::{Affinity, Cursor, Selection};

use crate::{Brush, Rect};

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

/// A shaped, line-broken paragraph. Built by [`crate::TextSystem::layout`].
pub struct TextLayout {
    pub(crate) inner: parley::Layout<Brush>,
    pub(crate) scale: f32,
    text_len: usize,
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
    pub(crate) fn new(inner: parley::Layout<Brush>, scale: f32, text_len: usize) -> TextLayout {
        TextLayout {
            inner,
            scale,
            text_len,
        }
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
        if range.start == range.end {
            return Vec::new();
        }
        let a = Cursor::from_byte_index(
            &self.inner,
            range.start.min(self.text_len),
            Affinity::Downstream,
        );
        let f = Cursor::from_byte_index(
            &self.inner,
            range.end.min(self.text_len),
            Affinity::Upstream,
        );
        Selection::new(a, f)
            .geometry(&self.inner)
            .into_iter()
            .map(|(b, _)| self.rect(b))
            .collect()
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
