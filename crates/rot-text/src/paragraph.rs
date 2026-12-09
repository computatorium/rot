use crate::shape::{WidthKey, sane_scale};
use crate::{Span, TextLayout, TextStyle, TextSystem};

struct Shaped {
    layout: TextLayout,
    scale_bits: u32,
    epoch: u32,

    widths: Option<(f32, f32)>,
}

pub struct Paragraph {
    text: String,
    style: TextStyle,
    spans: Vec<Span>,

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

    pub fn set_text(&mut self, text: &str) -> bool {
        if self.text == text {
            return false;
        }
        self.text.clear();
        self.text.push_str(text);
        self.shaped = None;
        true
    }

    pub fn set_style(&mut self, style: &TextStyle) -> bool {
        if self.style == *style {
            return false;
        }
        self.style.clone_from(style);
        self.shaped = None;
        true
    }

    pub fn set_spans(&mut self, spans: &[Span]) -> bool {
        if self.spans == spans {
            return false;
        }
        self.spans.clear();
        self.spans.extend_from_slice(spans);
        self.shaped = None;
        true
    }

    pub fn shapes(&self) -> u32 {
        self.shapes
    }

    pub fn breaks(&self) -> u32 {
        self.breaks
    }

    pub fn layout(&mut self, ts: &mut TextSystem, width: Option<f32>, scale: f32) -> &TextLayout {
        self.width = WidthKey::new(width);
        &self.ensure(ts, scale).layout
    }

    pub fn content_widths(&mut self, ts: &mut TextSystem, scale: f32) -> (f32, f32) {
        let s = self.ensure(ts, scale);
        *s.widths.get_or_insert_with(|| s.layout.content_widths())
    }

    pub fn first_baseline(&self) -> Option<f32> {
        self.shaped.as_ref().map(|s| s.layout.first_baseline())
    }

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
