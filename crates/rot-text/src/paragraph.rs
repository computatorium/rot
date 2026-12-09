//! A retained paragraph: the text, style and spans of one text widget plus
//! the layout shaped from them.
//!
//! Three kinds of change, three costs:
//!
//! - text, style, spans, display scale or the font set changed: **reshape**
//!   (and break);
//! - only the wrap width changed: **re-break** the shaped runs (no shaping);
//! - nothing changed: no work, and the same layout comes back.
//!
//! Invariants: `shaped` is `None` after any content change and is rebuilt
//! lazily by the next accessor; the wrap width is remembered across
//! reshapes, so [`Paragraph::content_widths`] never disturbs the breaks the
//! widget last asked for. `shapes` and `breaks` count real work for tests
//! and diagnostics.

use crate::shape::{WidthKey, sane_scale};
use crate::{Span, TextLayout, TextStyle, TextSystem};

/// What a shaped layout was made for; any difference means reshape.
struct Shaped {
    layout: TextLayout,
    scale_bits: u32,
    epoch: u32,
    /// Min and max content width, computed on first request.
    widths: Option<(f32, f32)>,
}

/// Retained text of one widget. See the module docs.
pub struct Paragraph {
    text: String,
    style: TextStyle,
    spans: Vec<Span>,
    /// Wrap width the layout is (to be) broken at.
    width: WidthKey,
    shaped: Option<Shaped>,
    shapes: u32,
    breaks: u32,
}

impl Paragraph {
    pub fn new(text: &str, style: &TextStyle) -> Paragraph {
        Paragraph {
            text: text.to_owned(),
            style: style.clone(),
            spans: Vec::new(),
            width: WidthKey::NONE,
            shaped: None,
            shapes: 0,
            breaks: 0,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn style(&self) -> &TextStyle {
        &self.style
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Replace the text; `false` (and no work later) when it is unchanged.
    pub fn set_text(&mut self, text: &str) -> bool {
        if self.text == text {
            return false;
        }
        self.text.clear();
        self.text.push_str(text);
        self.shaped = None;
        true
    }

    /// Replace the style; `false` when it is unchanged.
    pub fn set_style(&mut self, style: &TextStyle) -> bool {
        if self.style == *style {
            return false;
        }
        self.style.clone_from(style);
        self.shaped = None;
        true
    }

    /// Replace the spans; `false` when they are unchanged.
    pub fn set_spans(&mut self, spans: &[Span]) -> bool {
        if self.spans == spans {
            return false;
        }
        self.spans.clear();
        self.spans.extend_from_slice(spans);
        self.shaped = None;
        true
    }

    /// Number of times the text was shaped.
    pub fn shapes(&self) -> u32 {
        self.shapes
    }

    /// Number of times lines were broken (every shape breaks once).
    pub fn breaks(&self) -> u32 {
        self.breaks
    }

    /// The layout wrapped at `width` logical px (`None`: no wrap) for
    /// display scale `scale`. Reshapes only when content, scale or fonts
    /// changed; re-breaks only when the (1/64 px quantised) width changed.
    pub fn layout(&mut self, ts: &mut TextSystem, width: Option<f32>, scale: f32) -> &TextLayout {
        self.width = WidthKey::new(width);
        &self.ensure(ts, scale).layout
    }

    /// `(min, max)` content width in logical px: the widest unbreakable
    /// fragment, and the width with no soft break taken. Cached per shape.
    /// Keeps the wrap width last passed to [`Paragraph::layout`].
    pub fn content_widths(&mut self, ts: &mut TextSystem, scale: f32) -> (f32, f32) {
        let s = self.ensure(ts, scale);
        *s.widths.get_or_insert_with(|| s.layout.content_widths())
    }

    /// Baseline of the first line from the top (logical px); `None` before
    /// the first layout or after a change.
    pub fn first_baseline(&self) -> Option<f32> {
        self.shaped.as_ref().map(|s| s.layout.first_baseline())
    }

    /// Bring `shaped` up to date with content, scale, fonts and width.
    fn ensure(&mut self, ts: &mut TextSystem, scale: f32) -> &mut Shaped {
        let scale = sane_scale(scale);
        let epoch = ts.epoch();
        let reused = self
            .shaped
            .take()
            .filter(|s| s.scale_bits == scale.to_bits() && s.epoch == epoch);
        let mut shaped = match reused {
            Some(s) => s,
            None => {
                self.shapes += 1;
                self.breaks += 1;
                Shaped {
                    layout: ts.build_layout(
                        &self.text,
                        &self.style,
                        &self.spans,
                        self.width,
                        scale,
                    ),
                    scale_bits: scale.to_bits(),
                    epoch,
                    widths: None,
                }
            }
        };
        if shaped.layout.width_key() != self.width {
            shaped.layout.rebreak(self.width);
            self.breaks += 1;
        }
        self.shaped.insert(shaped)
    }
}
