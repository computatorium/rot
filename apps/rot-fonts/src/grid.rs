use rot_ui::{
    BUTTON_LEFT, Bounds, CanvasDelegate, Cx, Event, Input, Key, PaintCx, Point, TextRole,
};

const GLYPH_SHARE: f32 = 0.5;

pub struct Grid {
    cps: Vec<u32>,
    family: String,
    weight: u16,
    italic: bool,
    cell: f32,
    cols: usize,
    selected: Option<usize>,
    reveal: Option<usize>,
    view_h: f32,
    offset_y: f32,
}

impl Grid {
    pub fn new(cell: f32) -> Grid {
        Grid {
            cps: Vec::new(),
            family: String::new(),
            weight: 400,
            italic: false,
            cell,
            cols: 1,
            selected: None,
            reveal: None,
            view_h: 0.0,
            offset_y: 0.0,
        }
    }

    pub fn show(&mut self, family: &str, weight: u16, italic: bool, cps: Vec<u32>) {
        self.family = family.to_owned();
        self.weight = weight;
        self.italic = italic;
        self.cps = cps;
        self.selected = None;
        self.reveal = None;
    }

    pub fn set_cell(&mut self, cell: f32) {
        self.cell = cell;
    }

    pub fn selected(&self) -> Option<char> {
        self.selected
            .and_then(|i| self.cps.get(i))
            .and_then(|c| char::from_u32(*c))
    }

    pub fn len(&self) -> usize {
        self.cps.len()
    }

    pub fn select_at_or_after(&mut self, cp: u32) -> bool {
        let i = self.cps.partition_point(|c| *c < cp);
        if i < self.cps.len() {
            self.selected = Some(i);
            self.reveal = Some(i);
            true
        } else {
            false
        }
    }

    fn rows(&self) -> usize {
        self.cps.len().div_ceil(self.cols.max(1))
    }

    fn move_by(&mut self, cx: &mut Cx<'_>, delta: isize) -> bool {
        if self.cps.is_empty() {
            return false;
        }
        let now = self.selected.unwrap_or(0);
        let next = now
            .saturating_add_signed(delta)
            .min(self.cps.len().saturating_sub(1));
        self.selected = Some(next);
        self.reveal = Some(next);
        cx.emit(Event::SelectionChanged(cx.id, next));
        true
    }

    fn index_at(&self, p: Point) -> Option<usize> {
        if p.x < 0.0 || p.y < 0.0 || self.cell <= 0.0 {
            return None;
        }
        let col = (p.x / self.cell) as usize;
        if col >= self.cols {
            return None;
        }
        let i = (p.y / self.cell) as usize * self.cols + col;
        (i < self.cps.len()).then_some(i)
    }
}

impl CanvasDelegate for Grid {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32) {
        self.cols = ((viewport.0 / self.cell) as usize).max(1);
        self.view_h = viewport.1;
        (viewport.0, self.rows() as f32 * self.cell)
    }

    fn anchor(&mut self) -> Option<(Point, Point)> {
        let i = self.reveal.take()?;
        let top = (i / self.cols.max(1)) as f32 * self.cell;
        if top >= self.offset_y && top + self.cell <= self.offset_y + self.view_h {
            return None;
        }
        Some((Point::new(0.0, 0.0), Point::new(0.0, top)))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
        self.offset_y = offset.1;
        self.view_h = cx.bounds.h();
        let colors = cx.theme.tokens.colors.clone();
        let (tint, on_tint) = if cx.focused && cx.window_focused {
            (colors.selection, colors.selection_text)
        } else {
            (cx.theme.tokens.selection_quiet, colors.text)
        };
        let scale = cx.scale;
        let origin = (cx.bounds.x0 - offset.0, cx.bounds.y0 - offset.1);
        let to_px = |b: Bounds| rot_base::snap(b.translate(origin.0, origin.1), scale);
        let line = rot_base::line_px(cx.theme.metrics.border, scale);
        let style = cx
            .theme
            .role_style(TextRole::Body)
            .clone()
            .family(&self.family)
            .weight(self.weight)
            .italic(self.italic)
            .with_size(self.cell * GLYPH_SHARE);
        let first = (offset.1 / self.cell) as usize;
        let last = ((offset.1 + self.view_h) / self.cell) as usize + 1;
        for row in first..=last {
            for col in 0..self.cols {
                let i = row * self.cols + col;
                let Some(c) = self.cps.get(i).and_then(|c| char::from_u32(*c)) else {
                    break;
                };
                let (x, y) = (col as f32 * self.cell, row as f32 * self.cell);
                let cell = to_px(Bounds::new(x, y, x + self.cell, y + self.cell));
                let selected = self.selected == Some(i);
                if selected {
                    cx.painter.fill(cell, tint);
                }
                let mut right = cell;
                right.x0 = right.x1 - line;
                cx.painter.fill(right, colors.separator);
                let mut bottom = cell;
                bottom.y0 = bottom.y1 - line;
                cx.painter.fill(bottom, colors.separator);
                let l = cx.text.layout(&c.to_string(), &style, None, scale);
                let gx = x + (self.cell - l.width()).max(0.0) / 2.0;
                let gy = y + (self.cell - l.height()).max(0.0) / 2.0;
                let p = to_px(Bounds::new(gx, gy, gx + l.width(), gy + l.height()));
                let ink = if selected {
                    on_tint
                } else {
                    colors.text
                };
                cx.painter.text(cx.text, &l, p.x0 as f32, p.y0 as f32, ink);
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                count,
                ..
            } => {
                let Some(i) = at.and_then(|p| self.index_at(p)) else {
                    return false;
                };
                self.selected = Some(i);
                cx.emit(Event::SelectionChanged(cx.id, i));
                if *count >= 2 {
                    cx.emit(Event::Activated(cx.id, i));
                }
                true
            }
            Input::Key(k) => {
                let cols = self.cols as isize;
                match k.key {
                    Key::Left => self.move_by(cx, -1),
                    Key::Right => self.move_by(cx, 1),
                    Key::Up => self.move_by(cx, -cols),
                    Key::Down => self.move_by(cx, cols),
                    Key::Enter => match self.selected {
                        Some(i) => {
                            cx.emit(Event::Activated(cx.id, i));
                            true
                        }
                        None => false,
                    },
                    _ => false,
                }
            }
            _ => false,
        }
    }
}
