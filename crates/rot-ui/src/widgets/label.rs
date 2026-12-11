use rot_text::{Align, Elide, Paragraph, Span, TextStyle, TextSystem};

use crate::geom::PxRect;
use crate::theme::{Look, Theme, Tone};
use crate::widget::{Access, Avail, Constraint, MeasureCx, Measured, PaintCx, Role, Widget};

pub struct Label {
    text: String,
    spans: Vec<Span>,
    elide: Option<Elide>,
    max_lines: Option<usize>,
    wrap: bool,
    tone: Tone,
    align: Align,
    para: Option<Paragraph>,

    aligned: Option<(u64, TextStyle)>,
}

impl Label {
    pub fn new(text: impl Into<String>) -> Label {
        Label {
            text: text.into(),
            spans: Vec::new(),
            elide: None,
            max_lines: None,
            wrap: false,
            tone: Tone::Normal,
            align: Align::Start,
            para: None,
            aligned: None,
        }
    }

    pub fn wrap(mut self, wrap: bool) -> Label {
        self.wrap = wrap;
        self
    }

    pub fn elide(mut self, how: Elide) -> Label {
        self.elide = Some(how);
        self
    }

    pub fn max_lines(mut self, n: usize) -> Label {
        self.max_lines = Some(n);
        self
    }

    pub fn spans(mut self, spans: Vec<Span>) -> Label {
        self.spans = spans;
        self
    }

    pub fn set_spans(&mut self, spans: &[Span]) -> bool {
        if self.spans == spans {
            return false;
        }
        self.spans.clear();
        self.spans.extend_from_slice(spans);
        true
    }

    pub fn tone(mut self, t: Tone) -> Label {
        self.tone = t;
        self
    }

    pub fn set_tone(&mut self, t: Tone) -> bool {
        let changed = self.tone != t;
        self.tone = t;
        changed
    }
    pub fn align(mut self, a: Align) -> Label {
        self.align = a;
        self
    }
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, t: impl Into<String>) -> bool {
        let t = t.into();
        if t == self.text {
            return false;
        }
        self.text = t;
        true
    }

    fn style<'a>(
        aligned: &'a mut Option<(u64, TextStyle)>,
        align: Align,
        theme: &'a Theme,
        look: &'a Look,
    ) -> &'a TextStyle {
        let src = theme.text_style(look);
        if src.align == align {
            return src;
        }
        let key = src.key();
        if aligned.as_ref().is_none_or(|(k, _)| *k != key) {
            *aligned = Some((key, src.clone().with_align(align)));
        }
        aligned.as_ref().map_or(src, |(_, s)| s)
    }

    fn paragraph(&mut self, theme: &Theme, look: &Look) -> &mut Paragraph {
        let style = Label::style(&mut self.aligned, self.align, theme, look);
        let p = self
            .para
            .get_or_insert_with(|| Paragraph::new(&self.text, style));
        p.set_text(&self.text);
        p.set_style(style);
        p.set_spans(&self.spans);
        p
    }

    fn wraps_at(&self, w: Option<f32>) -> Option<f32> {
        if self.wrap || self.align != Align::Start {
            w
        } else {
            None
        }
    }

    fn shape(
        &mut self,
        ts: &mut TextSystem,
        theme: &Theme,
        look: &Look,
        scale: f32,
        width: Option<f32>,
    ) -> Measured {
        let at = self.wraps_at(width);
        let max_lines = self.max_lines;
        let p = self.paragraph(theme, look);
        let l = p.layout(ts, at, scale);
        let lh = match max_lines {
            Some(n) => l
                .lines()
                .take(n)
                .last()
                .map_or(l.height(), |line| line.y + line.height),
            None => l.height(),
        };
        let lw = l.width();
        let m = Measured::new(lw.ceil(), lh.ceil());
        match p.first_baseline() {
            Some(b) => m.with_baseline(b + (m.h - lh) / 2.0),
            None => m,
        }
    }
}

impl Widget for Label {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.label);
        let width = match c.width {
            Avail::Exact(w) | Avail::AtMost(w) => Some(w),
            Avail::MaxContent => None,
            Avail::MinContent if self.wrap => {
                let (min, _) = self
                    .paragraph(cx.theme, &look)
                    .content_widths(cx.text, cx.scale);
                Some(min.ceil())
            }
            Avail::MinContent => None,
        };
        self.shape(cx.text, cx.theme, &look, cx.scale, width)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.label);
        let c = cx.tone(&look, self.tone);
        let scale = cx.scale;
        if let (Some(how), true) = (self.elide, self.spans.is_empty()) {
            let style = Label::style(&mut self.aligned, self.align, cx.theme, &look);
            let l = cx
                .text
                .layout_elided(&self.text, style, cx.bounds.w(), scale, how);
            let (x, y) = super::text_origin(cx.px, 0, &l);
            cx.painter.text(cx.text, &l, x, y, c);
            return;
        }
        let at = self.wraps_at(Some(cx.bounds.w()));
        let max_lines = self.max_lines;
        let l = self.paragraph(cx.theme, &look).layout(cx.text, at, scale);
        let last = max_lines
            .filter(|&n| l.lines().count() > n)
            .and_then(|n| l.lines().nth(n.checked_sub(1)?));
        let Some(last) = last else {
            let (x, y) = super::text_origin(cx.px, 0, l);
            cx.painter.text(cx.text, l, x, y, c);
            return;
        };
        let (x, y) = (cx.px.x0 as f32, cx.px.y0 as f32);
        let top = cx.px.y0 + crate::geom::px(last.y, scale);
        let clip = cx.painter.clip();
        cx.painter
            .set_clip(clip.intersect(&PxRect::new(cx.px.x0, cx.px.y0, cx.px.x1, top)));
        cx.painter.text(cx.text, l, x, y, c);
        let rest = self
            .text
            .get(last.range.start..)
            .unwrap_or_default()
            .replace('\n', " ");
        let style = Label::style(&mut self.aligned, self.align, cx.theme, &look);
        let tail = cx
            .text
            .layout_elided(&rest, style, cx.bounds.w(), scale, Elide::End);
        cx.painter.set_clip(clip.intersect(&cx.px));
        cx.painter.text(cx.text, &tail, x, top as f32, c);
        cx.painter.set_clip(clip);
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Label,
            label: Some(self.text.clone()),
            ..Access::default()
        }
    }
}
