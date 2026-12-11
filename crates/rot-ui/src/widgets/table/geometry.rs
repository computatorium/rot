use super::*;

pub fn resize_width(start: f32, delta: f32, min: f32, max: f32) -> f32 {
    (start + delta).clamp(min, max.max(min))
}

pub fn visible_rows(offset: f64, view_h: f32, row_h: f32, n: usize) -> Range<usize> {
    if n == 0 || row_h <= 0.0 || view_h <= 0.0 {
        return 0..0;
    }
    let rh = f64::from(row_h);
    let o = offset.max(0.0);
    let first = ((o / rh).floor() as usize).min(n - 1);
    let last = (((o + f64::from(view_h)) / rh).ceil() as usize).min(n);
    first..last.max(first + 1)
}

pub fn max_row_offset(n: usize, row_h: f32, view_h: f32) -> f64 {
    (n as f64 * f64::from(row_h) - f64::from(view_h)).max(0.0)
}

pub fn offset_for_row(offset: f64, row: usize, row_h: f32, view_h: f32, n: usize) -> f64 {
    let y0 = row as f64 * f64::from(row_h);
    let y1 = y0 + f64::from(row_h);
    let o = if y0 < offset {
        y0
    } else if y1 > offset + f64::from(view_h) {
        y1 - f64::from(view_h)
    } else {
        offset
    };
    o.clamp(0.0, max_row_offset(n, row_h, view_h))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Geo {
    pub header: Bounds,

    pub body: Bounds,
    pub vstrip: Option<Bounds>,
    pub hstrip: Option<Bounds>,
}

pub(crate) fn geometry(
    bounds: Bounds,
    header_h: f32,
    content_w: f32,
    content_h: f64,
    bar: f32,
    overlay: bool,
) -> Geo {
    let top = (bounds.y0 + header_h).min(bounds.y1);
    let reserve = if overlay { 0.0 } else { bar };
    let h0 = bounds.y1 - top;
    let mut v = content_h > f64::from(h0) + 0.5;
    let h = content_w > bounds.w() - if v { reserve } else { 0.0 } + 0.5;
    if h && !v {
        v = content_h > f64::from(h0 - reserve) + 0.5;
    }
    let body = Bounds::new(
        bounds.x0,
        top,
        bounds.x1 - if v { reserve } else { 0.0 },
        bounds.y1 - if h { reserve } else { 0.0 },
    );
    Geo {
        header: Bounds::new(bounds.x0, bounds.y0, bounds.x1, top),
        body,
        vstrip: v.then(|| {
            Bounds::new(
                bounds.x1 - bar,
                top,
                bounds.x1,
                bounds.y1 - if h { bar } else { 0.0 },
            )
        }),
        hstrip: h.then(|| {
            Bounds::new(
                bounds.x0,
                bounds.y1 - bar,
                bounds.x1 - if v { bar } else { 0.0 },
                bounds.y1,
            )
        }),
    }
}


impl<M: TableModel> Table<M> {
    pub(super) fn content_w(&self) -> f32 {
        self.columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.width)
            .sum()
    }

    pub(super) fn content_h(&self) -> f64 {
        self.dlen() as f64 * f64::from(self.row_h)
    }

    pub(super) fn view_h(&self) -> f32 {
        self.geo.body.h()
    }

    pub(super) fn max_y(&self) -> f64 {
        max_row_offset(self.dlen(), self.row_h, self.view_h())
    }

    pub(super) fn max_x(&self) -> f32 {
        (self.content_w() - self.geo.body.w()).max(0.0)
    }

    pub(super) fn sync(&mut self, bounds: Bounds, theme: &crate::Theme, scale: f32, overlay: bool) {
        self.row_h = device_step(self.row_height.unwrap_or(theme.metrics.control_h), scale);
        let bar = theme.metrics.scrollbar;
        let probe = geometry(
            bounds,
            theme.metrics.control_h,
            self.content_w(),
            self.content_h(),
            bar,
            overlay,
        );
        let room = bounds.w()
            - if probe.vstrip.is_some() && !overlay {
                bar
            } else {
                0.0
            };
        self.share_remaining(room);
        self.geo = geometry(
            bounds,
            theme.metrics.control_h,
            self.content_w(),
            self.content_h(),
            bar,
            overlay,
        );
        self.offset_y = self.offset_y.clamp(0.0, self.max_y());
        self.offset_x = self.offset_x.clamp(0.0, self.max_x());
    }
}

impl<M: TableModel> Table<M> {
    pub(super) fn window(&self) -> Range<usize> {
        visible_rows(self.offset_y, self.view_h(), self.row_h, self.dlen())
    }

    pub(super) fn row_edge(&self, row: usize) -> f32 {
        let first = (self.offset_y / f64::from(self.row_h)).floor().max(0.0) as usize;
        let frac = (self.offset_y - first as f64 * f64::from(self.row_h)) as f32;
        self.geo.body.y0 - frac + (row as f32 - first as f32) * self.row_h
    }

    pub(super) fn row_bounds(&self, row: usize) -> Option<Bounds> {
        self.disp_bounds(self.disp_of(row))
    }

    pub(super) fn disp_bounds(&self, row: usize) -> Option<Bounds> {
        let w = self.window();
        if row < w.start || row >= w.end {
            return None;
        }
        let (y0, y1) = (self.row_edge(row), self.row_edge(row + 1));
        let b = &self.geo.body;
        Some(Bounds::new(b.x0, y0.max(b.y0), b.x1, y1.min(b.y1)))
    }

    pub(super) fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let b = &self.geo.body;
        if self.row_h <= 0.0 || !b.contains(x, y) {
            return None;
        }
        let r = ((f64::from(y - b.y0) + self.offset_y) / f64::from(self.row_h)).floor();
        if r < 0.0 || (r as usize) >= self.dlen() {
            return None;
        }
        match self.slot(r as usize) {
            Slot::Row(row) => Some(row),
            Slot::Head(_) => None,
        }
    }

    pub(super) fn ensure_visible(&mut self, row: usize) -> bool {
        if self.row_h <= 0.0 {
            return false;
        }
        let y = offset_for_row(
            self.offset_y,
            self.disp_of(row),
            self.row_h,
            self.view_h(),
            self.dlen(),
        );
        std::mem::replace(&mut self.offset_y, y) != y
    }

    pub(super) fn col_spans(&self) -> impl Iterator<Item = (usize, &Column, f32, f32)> + '_ {
        spans(&self.columns, &self.order, self.geo.body.x0 - self.offset_x)
    }

    pub(super) fn col_at(&self, x: f32) -> Option<usize> {
        if x >= self.geo.body.x1 {
            return None;
        }
        self.col_spans()
            .find(|(_, _, a, b)| x >= *a && x < *b)
            .map(|(i, ..)| i)
    }

    pub(super) fn in_header(&self, y: f32) -> bool {
        y >= self.geo.header.y0 && y < self.geo.header.y1
    }

    pub(super) fn edge_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.in_header(y) || x < self.geo.header.x0 || x >= self.geo.body.x1 + EDGE_SLOP {
            return None;
        }
        self.col_spans()
            .filter(|(_, c, ..)| c.resizable)
            .find(|(.., b)| (x - b).abs() <= EDGE_SLOP)
            .map(|(i, ..)| i)
    }

    pub(super) fn type_column(&self) -> usize {
        self.sort
            .map(|(c, _)| c)
            .filter(|c| self.columns.get(*c).is_some_and(|c| c.visible))
            .or_else(|| self.first_visible_col())
            .unwrap_or(0)
    }

    pub(super) fn first_visible_col(&self) -> Option<usize> {
        self.order
            .iter()
            .copied()
            .find(|i| self.columns.get(*i).is_some_and(|c| c.visible))
    }

    pub(super) fn indent(&self) -> f32 {
        self.row_h * INDENT_ROWS
    }

    pub(super) fn anchor_row(&self) -> usize {
        self.sel
            .anchor()
            .and_then(|k| self.model.row_of_key(k))
            .or_else(|| self.cursor_row())
            .unwrap_or(0)
    }

    pub(super) fn damage_rows(&self, cx: &mut Cx<'_>, rows: &[Option<usize>]) {
        for r in rows.iter().flatten() {
            if let Some(b) = self.row_bounds(*r) {
                cx.repaint_rect(b);
            }
        }
    }
}
