use rot_text::{Align, TextLayout};

use crate::theme::Tone;
use crate::widget::{Access, Cx, PaintCx, Role, Widget};

use super::text_origin;

/// Static text. Single line unless `wrap`.
pub struct Label {
    text: String,
    wrap: bool,
    tone: Tone,
    align: Align,
    cache: Option<(TextLayout, Option<f32>)>,
}

impl Label {
    pub fn new(text: impl Into<String>) -> Label {
        Label {
            text: text.into(),
            wrap: false,
            tone: Tone::Normal,
            align: Align::Start,
            cache: None,
        }
    }
    /// Wrap at the available width.
    pub fn wrap(mut self, wrap: bool) -> Label {
        self.wrap = wrap;
        self
    }
    /// Semantic colour (`Tone::Muted` for secondary text).
    pub fn tone(mut self, t: Tone) -> Label {
        self.tone = t;
        self
    }
    /// Change the tone; true if it changed.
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
    /// Change the text; true if it changed.
    pub fn set_text(&mut self, t: impl Into<String>) -> bool {
        let t = t.into();
        if t == self.text {
            return false;
        }
        self.text = t;
        self.cache = None;
        true
    }

    fn layout(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        max_w: Option<f32>,
        scale: f32,
    ) -> &TextLayout {
        let w = if self.wrap || self.align != Align::Start {
            max_w
        } else {
            None
        };
        let fresh = match self.cache.take() {
            Some(c) if c.1 == w && c.0.scale() == scale => c,
            _ => {
                let st = theme.text_style(look).clone().with_align(self.align);
                (ts.layout(&self.text, &st, w, scale), w)
            }
        };
        &self.cache.insert(fresh).0
    }
}

impl Widget for Label {
    fn measure(&mut self, cx: &mut Cx<'_>, max_w: Option<f32>) -> (f32, f32) {
        let look = cx.look(&cx.theme.label);
        let l = self.layout(cx.text, cx.theme, &look, max_w, cx.scale);
        // Aligned labels size to content; alignment applies within their box.
        (l.width().ceil(), l.height().ceil())
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.label);
        let w = Some(cx.bounds.w());
        let scale = cx.scale;
        let c = cx.tone(&look, self.tone);
        let l = self.layout(cx.text, cx.theme, &look, w, scale);
        let (x, y) = text_origin(cx.px, 0, l, scale);
        cx.painter.text(cx.text, l, x, y, c);
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Label,
            label: Some(self.text.clone()),
            ..Access::default()
        }
    }
}
