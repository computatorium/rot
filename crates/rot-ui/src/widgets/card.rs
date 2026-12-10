use rot_text::{TextLayout, TextSystem};
use rot_theme::TextRole;

use crate::geom::{PxRect, px};
use crate::widget::{
    Access, Avail, BUTTON_LEFT, Constraint, Cx, Event, Input, Key, MeasureCx, Measured, PaintCx,
    Role, Widget,
};
use crate::{Look, Theme};

use super::{fill_px, trough};

const SELECTED_MIX: f64 = 0.12;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardContent {
    pub title: String,
    pub body: String,
    pub meta: String,
    pub usage: Option<Vec<(f32, f32)>>,
    pub quiet: bool,
}

struct Shaped {
    width: f32,
    scale: f32,
    title: TextLayout,
    body: Option<TextLayout>,
    meta: Option<TextLayout>,
}

pub struct Card {
    content: CardContent,
    selected: bool,
    shaped: Option<Shaped>,
}

impl Card {
    pub fn new(content: CardContent) -> Card {
        Card {
            content,
            selected: false,
            shaped: None,
        }
    }

    pub fn set_selected(&mut self, on: bool) -> bool {
        let changed = self.selected != on;
        self.selected = on;
        changed
    }

    fn shape(&mut self, ts: &mut TextSystem, theme: &Theme, scale: f32, inner: f32) {
        if self
            .shaped
            .as_ref()
            .is_some_and(|s| s.width == inner && s.scale == scale)
        {
            return;
        }
        let mut lay = |text: &str, role: TextRole| {
            (!text.is_empty()).then(|| ts.layout(text, theme.role_style(role), Some(inner), scale))
        };
        let body = lay(&self.content.body, TextRole::Body);
        let meta = lay(&self.content.meta, TextRole::Caption);
        let title = ts.layout(
            &self.content.title,
            theme.role_style(TextRole::Strong),
            Some(inner),
            scale,
        );
        self.shaped = Some(Shaped {
            width: inner,
            scale,
            title,
            body,
            meta,
        });
    }

    fn height(&self, theme: &Theme) -> f32 {
        let m = &theme.metrics;
        let Some(s) = &self.shaped else {
            return 0.0;
        };
        let mut h = 2.0 * m.md + s.title.height();
        for l in [&s.body, &s.meta].into_iter().flatten() {
            h += m.xs + l.height();
        }
        if self.content.usage.is_some() {
            h += m.sm + m.bar_h;
        }
        h.ceil()
    }
}

impl Widget for Card {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let outer = match c.width {
            Avail::Exact(w) | Avail::AtMost(w) => w,
            _ => m.form_control_w * 2.0,
        };
        let inner = (outer - 2.0 * m.md).max(1.0);
        self.shape(cx.text, cx.theme, cx.scale, inner);
        Measured::new(outer, self.height(cx.theme))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look: Look = cx.look(&cx.theme.list);
        let m = cx.theme.metrics;
        let s = cx.scale;
        let inner_w = (cx.bounds.w() - 2.0 * m.md).max(1.0);
        self.shape(cx.text, cx.theme, s, inner_w);
        let chosen = self.selected && !cx.disabled;
        let mut bg = if cx.hovered { look.bg_hover } else { look.bg };
        if chosen {
            bg = bg.map(|b| b.mix(&look.selection, SELECTED_MIX));
        }
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        let line = cx.line(m.border);
        let (edge, width) = if chosen {
            (look.selection, line * 2)
        } else {
            (look.border, line)
        };
        cx.painter.frame(cx.px, width, edge);
        if cx.focused && cx.window_focused {
            cx.painter.frame(cx.px.inset(width), line, look.focus);
        }
        let muted = if cx.disabled { look.fg } else { look.muted };
        let Some(sh) = &self.shaped else { return };
        let x = (cx.px.x0 + px(m.md, s)) as f32;
        let mut y = cx.px.y0 + px(m.md, s);
        let head = if self.content.quiet { muted } else { look.fg };
        cx.painter.text(cx.text, &sh.title, x, y as f32, head);
        y += px(sh.title.height(), s);
        for l in [&sh.body, &sh.meta].into_iter().flatten() {
            y += px(m.xs, s);
            cx.painter.text(cx.text, l, x, y as f32, muted);
            y += px(l.height(), s);
        }
        let Some(usage) = &self.content.usage else {
            return;
        };
        y += px(m.sm, s);
        let area = PxRect::new(
            cx.px.x0 + px(m.md, s),
            y,
            cx.px.x1 - px(m.md, s),
            y + px(m.bar_h, s),
        );
        let meter = cx.look(&cx.theme.meter);
        let inner = trough(cx, &meter, area);
        let fill = if cx.disabled {
            meter.muted
        } else {
            meter.selection
        };
        for (at, len) in usage {
            let a = inner.x0 + fill_px(*at, inner.w());
            let b = inner.x0 + fill_px(at + len, inner.w());
            let end = b.max(a + 1).min(inner.x1);
            cx.painter
                .fill(PxRect::new(a, inner.y0, end, inner.y1), fill);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerEnter | Input::PointerLeave | Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Release {
                button: BUTTON_LEFT,
                inside,
                ..
            } => {
                if *inside {
                    cx.emit(Event::Clicked(cx.id));
                }
                true
            }
            Input::Key(k)
                if matches!(k.key, Key::Space | Key::Enter) && !k.mods.ctrl && !k.mods.alt =>
            {
                cx.emit(Event::Clicked(cx.id));
                true
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn invalidate(&mut self) {
        self.shaped = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::RadioButton,
            label: Some(self.content.title.clone()),
            value: (!self.content.body.is_empty()).then(|| self.content.body.clone()),
            toggled: Some(self.selected),
            ..Access::default()
        }
    }
}
