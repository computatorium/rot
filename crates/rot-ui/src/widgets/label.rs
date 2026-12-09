use rot_text::{Align, TextLayout};

use crate::widget::{Access, Cx, PaintCx, Role, Widget};

use super::text_origin;

/// Static text. Single line unless `wrap`.
pub struct Label {
    text: String,
    wrap: bool,
    muted: bool,
    align: Align,
    cache: Option<(TextLayout, Option<f32>)>,
}

impl Label {
    pub fn new(text: impl Into<String>) -> Label {
        Label {
            text: text.into(),
            wrap: false,
            muted: false,
            align: Align::Start,
            cache: None,
        }
    }
    pub fn wrap(mut self) -> Label {
        self.wrap = true;
        self
    }
    /// Secondary text in the `muted` colour.
    pub fn muted(mut self) -> Label {
        self.muted = true;
        self
    }
    pub fn align(mut self, a: Align) -> Label {
        self.align = a;
        self
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn set_text(&mut self, t: impl Into<String>) {
        self.text = t.into();
        self.cache = None;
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
        let stale = !matches!(&self.cache, Some((l, cw)) if *cw == w && l.scale() == scale);
        if stale {
            let st = theme.text_style(look).with_align(self.align);
            self.cache = Some((ts.layout(&self.text, &st, w, scale), w));
        }
        &self.cache.as_ref().expect("just built").0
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
        let c = if self.muted { look.muted } else { look.fg };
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
