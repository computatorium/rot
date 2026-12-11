use rot_ui::geom::{Bounds, PxRect, px};
use rot_ui::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Constraint, Cx, Event, Image, Input, MeasureCx, Measured,
    PaintCx, Point, Role, TextRole, Tone, Widget,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Grid,
    Strip,
}

#[derive(Clone, Debug, Default)]
pub struct Tile {
    pub image: Option<Image>,
    pub icon: Option<&'static str>,
    pub label: String,
}

pub struct Tiles {
    flow: Flow,
    name: &'static str,
    tiles: Vec<Tile>,
    selected: Option<usize>,
    hover: Option<usize>,
    scroll: f32,
    size: (f32, f32),
    gap: f32,
    view: Bounds,
}

impl Tiles {
    pub fn new(flow: Flow, name: &'static str) -> Tiles {
        Tiles {
            flow,
            name,
            tiles: Vec::new(),
            selected: None,
            hover: None,
            scroll: 0.0,
            size: (0.0, 0.0),
            gap: 0.0,
            view: Bounds::default(),
        }
    }

    pub fn set_tiles(&mut self, tiles: Vec<Tile>) -> bool {
        self.tiles = tiles;
        self.selected = self.selected.filter(|s| *s < self.tiles.len());
        true
    }

    pub fn tiles_mut(&mut self) -> &mut Vec<Tile> {
        &mut self.tiles
    }

    pub fn select(&mut self, at: Option<usize>) -> bool {
        let at = at.filter(|i| *i < self.tiles.len());
        let changed = at != self.selected;
        self.selected = at;
        if let Some(i) = at {
            self.reveal(i);
        }
        changed
    }

    fn columns(&self) -> usize {
        match self.flow {
            Flow::Strip => usize::MAX,
            Flow::Grid => {
                let w = self.view.w();
                (((w + self.gap) / (self.size.0 + self.gap)) as usize).max(1)
            }
        }
    }

    fn origin(&self, i: usize) -> (f32, f32) {
        match self.flow {
            Flow::Strip => (i as f32 * (self.size.0 + self.gap) - self.scroll, 0.0),
            Flow::Grid => {
                let cols = self.columns();
                let (c, r) = (i % cols, i / cols);
                (
                    c as f32 * (self.size.0 + self.gap),
                    r as f32 * (self.size.1 + self.gap) - self.scroll,
                )
            }
        }
    }

    fn extent(&self) -> f32 {
        match self.flow {
            Flow::Strip => {
                (self.tiles.len() as f32 * (self.size.0 + self.gap) - self.gap - self.view.w())
                    .max(0.0)
            }
            Flow::Grid => {
                let rows = self.tiles.len().div_ceil(self.columns());
                (rows as f32 * (self.size.1 + self.gap) - self.gap - self.view.h()).max(0.0)
            }
        }
    }

    fn reveal(&mut self, i: usize) {
        let (x, y) = self.origin(i);
        let (lo, hi, view) = match self.flow {
            Flow::Strip => (x, x + self.size.0, self.view.w()),
            Flow::Grid => (y, y + self.size.1, self.view.h()),
        };
        if lo < 0.0 {
            self.scroll += lo;
        } else if hi > view {
            self.scroll += hi - view;
        }
        self.scroll = self.scroll.clamp(0.0, self.extent());
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let (lx, ly) = (x - self.view.x0, y - self.view.y0);
        (0..self.tiles.len()).find(|i| {
            let (ox, oy) = self.origin(*i);
            lx >= ox && lx < ox + self.size.0 && ly >= oy && ly < oy + self.size.1
        })
    }

    fn metrics(&mut self, theme: &rot_ui::Theme) {
        let m = theme.metrics;
        self.gap = m.sm;
        self.size = match self.flow {
            Flow::Grid => {
                let w = m.sidebar_w * 0.75;
                (w, w * 9.0 / 16.0 + m.control_h)
            }
            Flow::Strip => {
                let h = m.sidebar_w * 0.5;
                (h * 4.0 / 3.0, h)
            }
        };
    }
}

impl Widget for Tiles {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.metrics(cx.theme);
        match self.flow {
            Flow::Grid => Measured::new(self.size.0, self.size.1),
            Flow::Strip => Measured::new(self.size.0, self.size.1),
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.metrics(cx.theme);
        self.view = cx.bounds;
        self.scroll = self.scroll.clamp(0.0, self.extent());
        let look = cx.look(&cx.theme.list);
        let scale = cx.scale;
        let frame = cx.line(cx.theme.metrics.border);
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&cx.px));
        let mut label_style = cx.theme.role_style(TextRole::Caption).clone();
        label_style.monospace = false;
        for i in 0..self.tiles.len() {
            let (ox, oy) = self.origin(i);
            let tile = Bounds::new(
                cx.bounds.x0 + ox,
                cx.bounds.y0 + oy,
                cx.bounds.x0 + ox + self.size.0,
                cx.bounds.y0 + oy + self.size.1,
            );
            if tile.x1 < cx.bounds.x0
                || tile.x0 > cx.bounds.x1
                || tile.y1 < cx.bounds.y0
                || tile.y0 > cx.bounds.y1
            {
                continue;
            }
            let Some(t) = self.tiles.get(i) else { continue };
            let rect = rot_ui::geom::snap(tile, scale);
            let chosen = self.selected == Some(i);
            let sunk = cx.theme.input.bg.unwrap_or(look.border);
            cx.painter.fill(rect, sunk);
            let label_h = if t.label.is_empty() || self.flow == Flow::Strip {
                0
            } else {
                px(cx.theme.metrics.control_h, scale)
            };
            let art = PxRect::new(rect.x0, rect.y0, rect.x1, rect.y1 - label_h);
            let art_clip = clip.intersect(&cx.px).intersect(&art);
            cx.painter.set_clip(art_clip);
            match (&t.image, t.icon) {
                (Some(img), _) => {
                    let (iw, ih) = (img.width() as f32, img.height() as f32);
                    let k = (art.w() as f32 / iw).max(art.h() as f32 / ih);
                    let (dw, dh) = ((iw * k) as i32, (ih * k) as i32);
                    let dx = art.x0 + (art.w() - dw) / 2;
                    let dy = art.y0 + (art.h() - dh) / 2;
                    cx.painter
                        .image(img, PxRect::new(dx, dy, dx + dw, dy + dh), None);
                }
                (None, Some(name)) => {
                    let size = cx.theme.metrics.icon_lg;
                    if let Some(icon) = cx.icon(name, size as u32) {
                        let s = px(size, scale);
                        let dx = art.x0 + (art.w() - s) / 2;
                        let dy = art.y0 + (art.h() - s) / 2;
                        cx.painter.image(
                            &icon,
                            PxRect::new(dx, dy, dx + s, dy + s),
                            Some(look.muted),
                        );
                    }
                }
                (None, None) => {}
            }
            cx.painter.set_clip(clip.intersect(&cx.px));
            if label_h > 0 {
                let bar = PxRect::new(rect.x0, rect.y1 - label_h, rect.x1, rect.y1);
                let (bg, fg) = if chosen {
                    (look.selection, look.selection_text)
                } else {
                    (look.bg.unwrap_or(look.border), look.fg)
                };
                cx.painter.fill(bar, bg);
                let layout = cx.text.layout_cached(
                    &t.label,
                    &label_style,
                    Some(tile.w() - cx.theme.metrics.sm * 2.0),
                    scale,
                );
                let tx = bar.x0 + px(cx.theme.metrics.sm, scale);
                let ty = bar.y0 as f32 + (bar.h() as f32 - layout.height()) / 2.0;
                cx.painter.text(cx.text, &layout, tx as f32, ty, fg);
            }
            if chosen {
                cx.painter.frame(rect, frame * 2, look.focus);
            } else if self.hover == Some(i) {
                cx.painter.frame(rect, frame, cx.tone(&look, Tone::Muted));
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                let h = self.at(*x, *y);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                if self.hover.take().is_some() {
                    cx.repaint();
                }
                false
            }
            Input::Press { button, x, y, .. }
                if *button == BUTTON_LEFT || *button == BUTTON_RIGHT =>
            {
                let Some(i) = self.at(*x, *y) else {
                    return false;
                };
                if *button == BUTTON_LEFT {
                    self.selected = Some(i);
                    cx.emit(Event::Activated(cx.id, i));
                } else {
                    cx.emit(Event::RowContext(cx.id, Some(i as u64), Point::new(*x, *y)));
                }
                cx.repaint();
                true
            }
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => {
                let unit = match self.flow {
                    Flow::Strip => self.size.0,
                    Flow::Grid => self.size.1,
                };
                let steps = if *steps120_y != 0 {
                    *steps120_y
                } else {
                    *steps120_x
                };
                let delta = if steps != 0 {
                    steps as f32 / 120.0 * unit
                } else if *dy != 0.0 {
                    *dy
                } else {
                    *dx
                };
                let next = (self.scroll + delta).clamp(0.0, self.extent());
                let moved = next != self.scroll;
                self.scroll = next;
                if moved {
                    cx.repaint();
                }
                moved
            }
            _ => false,
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::List,
            label: Some(self.name.to_string()),
            items: Vec::new(),
            ..Access::default()
        }
    }
}
