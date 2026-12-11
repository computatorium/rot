use rot_ui::geom::px;
use rot_ui::{
    Access, BUTTON_LEFT, Constraint, Cx, Event, Image, Input, MeasureCx, Measured, PaintCx, PxRect,
    Role, Widget,
};

pub type Provider = Box<dyn Fn(usize) -> Option<Image>>;

pub struct Strip {
    len: usize,
    current: usize,
    provider: Provider,
    hover: Option<usize>,
}

impl Strip {
    pub fn new(provider: Provider) -> Strip {
        Strip {
            len: 0,
            current: 0,
            provider,
            hover: None,
        }
    }

    pub fn set(&mut self, len: usize, current: usize) -> bool {
        let changed = (self.len, self.current) != (len, current);
        self.len = len;
        self.current = current;
        changed
    }

    fn cell(cx_scale: f32, side: f32) -> i32 {
        px(side, cx_scale).max(1)
    }

    fn first(&self, visible: usize) -> usize {
        let half = visible / 2;
        self.current
            .saturating_sub(half)
            .min(self.len.saturating_sub(visible))
    }

    fn index_at(&self, x: f32, bounds_x0: f32, scale: f32, side: f32, width: f32) -> Option<usize> {
        let cell = Strip::cell(scale, side);
        let visible = ((px(width, scale) / cell).max(1)) as usize;
        let rel = px(x - bounds_x0, scale);
        if rel < 0 {
            return None;
        }
        let i = self.first(visible) + (rel / cell) as usize;
        (i < self.len && (rel / cell) as usize <= visible).then_some(i)
    }
}

impl Widget for Strip {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        Measured::new(0.0, m.icon_xl + 2.0 * m.sm)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let m = cx.theme.metrics;
        let (sunken, raised) = {
            let c = &cx.theme.tokens.colors;
            (c.sunken, c.raised)
        };
        let selection = if cx.focused && cx.window_focused {
            cx.theme.tokens.colors.selection
        } else {
            cx.theme.tokens.selection_quiet
        };
        let s = cx.scale;
        cx.painter.fill(cx.px, sunken);
        let side = m.icon_xl + 2.0 * m.sm;
        let cell = Strip::cell(s, side);
        let pad = px(m.sm, s);
        let area = cx.px;
        let visible = ((area.w() / cell).max(1)) as usize;
        let first = self.first(visible);
        let clip = cx.painter.clip();
        cx.painter.set_clip(area.intersect(&clip));
        for slot in 0..visible {
            let i = first + slot;
            if i >= self.len {
                break;
            }
            let x0 = area.x0 + slot as i32 * cell;
            let tile = PxRect::new(x0, area.y0, x0 + cell, area.y0 + cell.min(area.h()));
            if i == self.current {
                cx.painter.fill(tile, selection);
            } else if self.hover == Some(i) {
                cx.painter.fill(tile, raised);
            }
            let Some(img) = (self.provider)(i) else {
                continue;
            };
            let inner = PxRect::new(
                tile.x0 + pad,
                tile.y0 + pad,
                (tile.x1 - pad).max(tile.x0 + pad + 1),
                (tile.y1 - pad).max(tile.y0 + pad + 1),
            );
            let (iw, ih) = (img.width() as f32, img.height() as f32);
            let k = (inner.w() as f32 / iw).min(inner.h() as f32 / ih);
            let (dw, dh) = (((iw * k) as i32).max(1), ((ih * k) as i32).max(1));
            let dx = inner.x0 + (inner.w() - dw) / 2;
            let dy = inner.y0 + (inner.h() - dh) / 2;
            let dest = PxRect::new(dx, dy, dx + dw, dy + dh);
            match cx.scaled(&img, dw as u32, dh as u32) {
                Some(fitted) => cx.painter.image(&fitted, dest, None),
                None => cx.painter.image_nearest(&img, dest, None),
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let m = cx.theme.metrics;
        let side = m.icon_xl + 2.0 * m.sm;
        let at = |x: f32| self.index_at(x, cx.bounds.x0, cx.scale, side, cx.bounds.w());
        match ev {
            Input::PointerMove { x, .. } => {
                let h = at(*x);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                true
            }
            Input::PointerLeave => {
                if self.hover.take().is_some() {
                    cx.repaint();
                }
                true
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                ..
            } => {
                if let Some(i) = at(*x) {
                    cx.emit(Event::Activated(cx.id, i));
                }
                true
            }
            Input::Scroll { dy, .. } if *dy != 0.0 => {
                let target = if *dy > 0.0 {
                    (self.current + 1).min(self.len.saturating_sub(1))
                } else {
                    self.current.saturating_sub(1)
                };
                if self.len > 0 && target != self.current {
                    cx.emit(Event::Activated(cx.id, target));
                }
                true
            }
            _ => false,
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::List,
            label: Some("Filmstrip".to_string()),
            ..Access::default()
        }
    }
}
