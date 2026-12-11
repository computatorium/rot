use crate::widget::{Change, Constraint, MeasureCx, Measured};
use rot_text::Align;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::scrollbar::{self, Thumb};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Key, KeyPress, PaintCx, Point, Role,
    Widget,
};

use super::Empty;
use super::faces::Faces;
use super::paint_icon;
use super::table::{Selection, TableModel};

const ROWS_PER_DETENT: f32 = 1.0;

type Band = ((f32, f32), (f32, f32), Vec<u64>);

pub struct IconGrid<M: TableModel> {
    model: M,
    sel: Selection,
    multi: bool,
    icon_size: Option<f32>,
    offset: f32,

    cell: (f32, f32),
    cols: usize,
    view: Bounds,
    hover: Option<usize>,

    label_face: Faces<1>,

    band: Option<Band>,
    bar: Option<(PxRect, Thumb)>,
    bar_grab: Option<i32>,
    typed: String,
    drag_source: bool,
    press: Option<(usize, Point, u8, bool)>,
    drop_key: Option<u64>,
    empty: Option<Empty>,
}

impl<M: TableModel> IconGrid<M> {
    pub fn new(model: M) -> IconGrid<M> {
        IconGrid {
            model,
            sel: Selection::new(),
            multi: true,
            icon_size: None,
            offset: 0.0,
            cell: (0.0, 0.0),
            cols: 1,
            view: Bounds::default(),
            hover: None,
            label_face: Faces::default(),
            band: None,
            bar: None,
            bar_grab: None,
            typed: String::new(),
            drag_source: false,
            press: None,
            drop_key: None,
            empty: None,
        }
    }

    pub fn set_empty(&mut self, empty: Option<Empty>) -> bool {
        if self.empty == empty {
            return false;
        }
        self.empty = empty;
        true
    }

    pub fn drag_source(mut self, yes: bool) -> IconGrid<M> {
        self.drag_source = yes;
        self
    }

    pub fn set_drop_key(&mut self, key: Option<u64>) -> bool {
        std::mem::replace(&mut self.drop_key, key) != key
    }

    pub fn key_at(&self, x: f32, y: f32) -> Option<u64> {
        self.at(x, y).map(|i| self.model.key(i))
    }

    pub fn multi(mut self, m: bool) -> IconGrid<M> {
        self.multi = m;
        self
    }

    fn side(&self, m: &crate::Metrics) -> f32 {
        self.icon_size.unwrap_or(m.icon_lg)
    }

    pub fn set_icon_size(&mut self, size: Option<f32>) -> bool {
        if self.icon_size == size {
            return false;
        }
        self.icon_size = size;
        true
    }

    pub fn icon_size(mut self, s: f32) -> IconGrid<M> {
        self.icon_size = Some(s);
        self
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    pub fn update(&mut self, f: impl FnOnce(&mut M)) -> Change {
        f(&mut self.model);
        let model = &self.model;
        self.sel.retain(|k| model.row_of_key(k).is_some());
        if self
            .sel
            .cursor()
            .is_some_and(|k| model.row_of_key(k).is_none())
        {
            self.sel.forget_cursor();
        }
        self.hover = None;
        self.offset = self.offset.clamp(0.0, self.max_offset());
        Change::Layout
    }

    pub fn selection(&self) -> &Selection {
        &self.sel
    }

    pub fn selected_keys(&self) -> Vec<u64> {
        let mut v: Vec<(usize, u64)> = self
            .sel
            .keys()
            .filter_map(|k| self.model.row_of_key(k).map(|r| (r, k)))
            .collect();
        v.sort_unstable();
        v.into_iter().map(|(_, k)| k).collect()
    }

    pub fn select_keys(&mut self, keys: &[u64]) -> bool {
        let mut before = (self.sel.keys().collect::<Vec<_>>(), self.sel.cursor());
        self.sel.clear();
        for k in keys {
            if self.model.row_of_key(*k).is_some() {
                self.sel.toggle(*k);
            }
        }
        let mut after = (self.sel.keys().collect::<Vec<_>>(), self.sel.cursor());
        before.0.sort_unstable();
        after.0.sort_unstable();
        before != after
    }

    pub fn cursor_key(&self) -> Option<u64> {
        self.sel.cursor()
    }

    fn cursor(&self) -> Option<usize> {
        self.sel.cursor().and_then(|k| self.model.row_of_key(k))
    }

    fn rows(&self) -> usize {
        self.model.len().div_ceil(self.cols.max(1))
    }

    fn max_offset(&self) -> f32 {
        (self.rows() as f32 * self.cell.1 - self.view.h()).max(0.0)
    }

    fn item_bounds(&self, i: usize) -> Bounds {
        let (c, r) = (i % self.cols.max(1), i / self.cols.max(1));
        let x = self.view.x0 + c as f32 * self.cell.0;
        let y = self.view.y0 + r as f32 * self.cell.1 - self.offset;
        Bounds::new(x, y, x + self.cell.0, y + self.cell.1)
    }

    fn visible(&self) -> std::ops::Range<usize> {
        if self.cell.1 <= 0.0 {
            return 0..0;
        }
        let first = (self.offset / self.cell.1).floor() as usize;
        let last = ((self.offset + self.view.h()) / self.cell.1).ceil() as usize;
        let n = self.model.len();
        (first * self.cols).min(n)..(last * self.cols).min(n)
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.view.contains(x, y) || self.cell.0 <= 0.0 {
            return None;
        }
        let c = ((x - self.view.x0) / self.cell.0).floor() as usize;
        let r = ((y - self.view.y0 + self.offset) / self.cell.1).floor() as usize;
        let i = r * self.cols + c;
        (c < self.cols && i < self.model.len()).then_some(i)
    }

    fn ensure_visible(&mut self, i: usize) {
        let top = (i / self.cols.max(1)) as f32 * self.cell.1;
        if top < self.offset {
            self.offset = top;
        } else if top + self.cell.1 > self.offset + self.view.h() {
            self.offset = top + self.cell.1 - self.view.h();
        }
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    fn pick(&mut self, cx: &mut Cx<'_>, i: usize, ctrl: bool, shift: bool, cursor_only: bool) {
        let key = self.model.key(i);
        let model = &self.model;
        if cursor_only {
            self.sel.set_cursor(key);
        } else if shift && self.multi {
            let a = self
                .sel
                .anchor()
                .and_then(|k| model.row_of_key(k))
                .unwrap_or(i);
            self.sel.select_range(&|r| model.key(r), a, i, ctrl);
        } else if ctrl && self.multi {
            self.sel.toggle(key);
        } else {
            self.sel.set_single(key);
        }
        self.ensure_visible(i);
        cx.emit(Event::RowSelected(cx.id, Some(key)));
        cx.repaint();
    }

    fn update_band(&mut self, cx: &mut Cx<'_>) {
        let Some(((x0, y0), (x1, y1), base)) = &self.band else {
            return;
        };
        let r = Bounds::new(x0.min(*x1), y0.min(*y1), x0.max(*x1), y0.max(*y1));
        let mut keys = base.clone();
        for i in 0..self.model.len() {
            let b = self.item_bounds(i).translate(0.0, self.offset);
            if b.x0 < r.x1 && r.x0 < b.x1 && b.y0 < r.y1 && r.y0 < b.y1 {
                keys.push(self.model.key(i));
            }
        }
        let cursor = keys.last().copied();
        self.select_keys(&keys);
        if let Some(k) = cursor {
            self.sel.set_cursor(k);
        }
        cx.repaint();
    }

    fn key_input(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let n = self.model.len();
        let m = k.mods;
        if m.alt || m.logo || n == 0 {
            return false;
        }
        let cur = self.cursor();
        let c = cur.unwrap_or(0) as isize;
        let cols = self.cols.max(1) as isize;
        let page = ((self.view.h() / self.cell.1.max(1.0)).floor() as isize).max(1) * cols;
        let target = match k.key {
            Key::Left => Some(c - 1),
            Key::Right => Some(c + 1),
            Key::Up => Some(c - cols),
            Key::Down => Some(c + cols),
            Key::PageUp => Some(c - page),
            Key::PageDown => Some(c + page),
            Key::Home => Some(0),
            Key::End => Some(n as isize - 1),
            _ => None,
        };
        if let Some(t) = target {
            self.typed.clear();
            let t = t.clamp(0, n as isize - 1) as usize;
            self.pick(cx, t, false, m.shift, m.ctrl && !m.shift);
            return true;
        }
        match k.key {
            Key::Enter => {
                if let Some(c) = cur {
                    cx.emit(Event::RowActivated(cx.id, self.model.key(c)));
                }
                true
            }
            Key::Space if m.ctrl => {
                if let Some(c) = cur {
                    self.pick(cx, c, true, false, false);
                }
                true
            }
            Key::Char('a') if m.ctrl && self.multi => {
                let model = &self.model;
                self.sel.select_all(n, &|r| model.key(r));
                cx.emit(Event::RowSelected(cx.id, self.sel.cursor()));
                cx.repaint();
                true
            }
            Key::Menu | Key::F(10) if k.key == Key::Menu || m.shift => {
                let key = cur.map(|c| self.model.key(c));
                let b = cur.map_or(self.view, |c| self.item_bounds(c));
                cx.emit(Event::RowContext(
                    cx.id,
                    key,
                    Point::new(b.x0 + b.w() / 2.0, b.y0 + b.h() / 2.0),
                ));
                true
            }
            Key::Escape if !self.typed.is_empty() => {
                self.typed.clear();
                true
            }
            _ => {
                let Some(t) = k
                    .text
                    .as_deref()
                    .filter(|t| !m.ctrl && !t.is_empty() && !t.chars().any(char::is_control))
                else {
                    return false;
                };
                self.typed.push_str(&t.to_lowercase());
                let start = cur.unwrap_or(0);
                let hit = (0..n).map(|d| (start + d) % n).find(|r| {
                    self.model
                        .cell(*r, 0)
                        .text
                        .to_lowercase()
                        .starts_with(&self.typed)
                });
                if let Some(r) = hit {
                    self.pick(cx, r, false, false, false);
                }
                true
            }
        }
    }
}

impl<M: TableModel> Widget for IconGrid<M> {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let side = self.side(&m);
        let w = side * 2.0 + m.md;
        Measured::from((w, side * 2.0 + m.control_h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let s = cx.scale;
        let look = cx.look(&cx.theme.list);
        let m = cx.theme.metrics;
        self.layout(cx.bounds, m.scrollbar, m.sm, cx.theme);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let face = cx.theme.text_style(&look);
        self.label_face
            .sync(face, |b, _| b.clone().with_align(Align::Center));
        let label_face = self.label_face.get(face, 0);
        let line_h = m.line_h;
        let side = self.side(&m);
        let pad = m.sm;
        let clip = cx.painter.clip();
        let view_px = snap(self.view, s).intersect(&clip);
        let vis = self.visible();
        let focused = cx.focused && cx.window_focused;
        let cursor = self.cursor();
        for i in vis {
            let b = self.item_bounds(i);
            let ip = snap(
                Bounds::new(
                    b.x0 + (b.w() - side) / 2.0,
                    b.y0 + pad,
                    b.x0 + (b.w() + side) / 2.0,
                    b.y0 + pad + side,
                ),
                s,
            );
            let selected = self.sel.contains(self.model.key(i));
            cx.painter.set_clip(view_px);
            if self.hover == Some(i)
                && !selected
                && let Some(h) = look.bg_hover
            {
                cx.painter.fill(snap(b, s), h);
            }
            let name = self.model.icon(i);
            let thumb = self.model.thumbnail(i);
            paint_icon(cx, name.as_deref(), thumb.as_ref(), side, ip, None, look.fg);
            let tw = b.w() - 2.0 * pad;
            let l = cx
                .text
                .layout_cached(&self.model.cell(i, 0).text, label_face, Some(tw), s);
            let ty = b.y0 + 2.0 * pad + side;
            let lb = Bounds::new(b.x0 + pad, ty, b.x1 - pad, (ty + 2.0 * line_h).min(b.y1));
            let lp = snap(lb, s);
            let tclip = lp.intersect(&view_px);
            let (fg, bg) = if selected {
                {
                    let (bg, fg, _) = look.selected(focused);
                    (fg, Some(bg))
                }
            } else {
                (look.fg, None)
            };

            let used_w = (l.width().min(tw) * s).ceil() as i32;
            let used_h = ((l.height().min(2.0 * line_h)) * s).ceil() as i32;
            let tx0 = lp.x0 + (lp.w() - used_w) / 2;
            let hl = PxRect::new(tx0 - 2, lp.y0, tx0 + used_w + 2, lp.y0 + used_h);
            cx.painter.set_clip(tclip.union(&hl.intersect(&view_px)));
            if let Some(bg) = bg {
                cx.painter.fill(hl, bg);
            }
            cx.painter.set_clip(tclip);
            let x = crate::geom::px((b.x0 + pad) * s, 1.0) as f32;
            cx.painter
                .text(cx.text, &l, x, crate::geom::px(ty * s, 1.0) as f32, fg);
            if self.drop_key == Some(self.model.key(i)) {
                cx.painter.set_clip(view_px);
                cx.painter
                    .frame(snap(b, s), cx.line(m.border) * 2, look.focus);
            }
            if focused && cursor == Some(i) {
                cx.painter.set_clip(view_px);
                let fw = cx.line(m.border);
                cx.painter.frame(snap(b, s), fw, look.focus);
            }
        }

        if self.model.len() == 0
            && let Some(e) = &self.empty
        {
            cx.painter.set_clip(view_px);
            e.paint(cx, &look, self.view);
        }

        if let Some(((x0, y0), (x1, y1), _)) = &self.band {
            cx.painter.set_clip(view_px);
            let r = Bounds::new(x0.min(*x1), y0.min(*y1), x0.max(*x1), y0.max(*y1))
                .translate(0.0, -self.offset);
            cx.painter.frame(snap(r, s), cx.line(1.0), look.focus);
        }

        self.bar = None;
        let strip = snap(
            Bounds::new(self.view.x1, cx.bounds.y0, cx.bounds.x1, cx.bounds.y1),
            s,
        );
        if let Some(t) = scrollbar::thumb(
            strip.h(),
            self.view.h(),
            self.rows() as f32 * self.cell.1,
            self.offset,
            px(m.control_h / 2.0, s),
        ) {
            cx.painter.set_clip(strip.intersect(&clip));
            let sb = cx.look(&cx.theme.scrollbar);
            scrollbar::paint(
                cx.painter,
                &sb,
                cx.line(m.bevel),
                strip,
                scrollbar::vertical_rects(strip, t),
                self.bar_grab.is_some(),
            );
            self.bar = Some((strip, t));
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let m = cx.theme.metrics;
        self.layout(cx.bounds, m.scrollbar, m.sm, cx.theme);
        let s = cx.scale;
        match ev {
            Input::Key(k) => self.key_input(cx, k),
            Input::Scroll { dy, steps120_y, .. } => {
                let d = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0 * ROWS_PER_DETENT * self.cell.1
                } else {
                    *dy
                };
                let o = (self.offset + d).clamp(0.0, self.max_offset());
                if o != self.offset {
                    self.offset = o;
                    cx.repaint();
                }
                true
            }
            Input::PointerMove { x, y } => {
                let slop = cx.theme.metrics.md;
                if let Some((i, at, ..)) = self.press
                    && ((*x - at.x).abs() > slop || (*y - at.y).abs() > slop)
                {
                    self.press = None;
                    cx.emit(Event::DragStarted(cx.id, Some(self.model.key(i))));
                    return true;
                }
                if let Some(grab) = self.bar_grab
                    && let Some((strip, t)) = self.bar
                {
                    let at = crate::geom::hit_px(*y, s) - strip.y0 - grab;
                    self.offset = scrollbar::offset_at(strip.h(), t.len, at, self.max_offset());
                    cx.repaint();
                    return true;
                }
                if let Some(band) = &mut self.band {
                    band.1 = (*x, *y + self.offset);
                    self.update_band(cx);
                    return true;
                }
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
            Input::Press {
                button,
                x,
                y,
                count,
            } => {
                cx.request_focus();
                let (px_, py) = (crate::geom::hit_px(*x, s), crate::geom::hit_px(*y, s));
                if *button == BUTTON_LEFT
                    && let Some((strip, t)) = self.bar
                    && px_ >= strip.x0
                    && py >= strip.y0
                    && py < strip.y1
                {
                    let at = py - strip.y0;
                    match scrollbar::part(t, at) {
                        scrollbar::Part::Thumb => self.bar_grab = Some(at - t.pos),
                        p => {
                            self.offset = scrollbar::page_to(
                                self.offset,
                                self.view.h(),
                                self.cell.1,
                                self.max_offset(),
                                p,
                            );
                        }
                    }
                    cx.repaint();
                    return true;
                }
                let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
                match (self.at(*x, *y), *button) {
                    (Some(i), BUTTON_LEFT) => {
                        let deferred = self.drag_source
                            && !ctrl
                            && !shift
                            && self.sel.contains(self.model.key(i));
                        if self.drag_source {
                            self.press = Some((i, Point::new(*x, *y), *count, deferred));
                        }
                        if !deferred {
                            self.pick(cx, i, ctrl, shift, false);
                            if *count == 2 {
                                cx.emit(Event::RowActivated(cx.id, self.model.key(i)));
                            }
                        }
                    }
                    (Some(i), BUTTON_RIGHT) => {
                        let key = self.model.key(i);
                        if !self.sel.contains(key) {
                            self.pick(cx, i, false, false, false);
                        }
                        cx.emit(Event::RowContext(cx.id, Some(key), Point::new(*x, *y)));
                    }
                    (None, BUTTON_LEFT) if self.multi => {
                        let base = if ctrl {
                            self.selected_keys()
                        } else {
                            Vec::new()
                        };
                        let p = (*x, *y + self.offset);
                        self.band = Some((p, p, base));
                        self.update_band(cx);
                    }
                    (None, BUTTON_LEFT) => {
                        self.sel.clear();
                        cx.emit(Event::RowSelected(cx.id, None));
                        cx.repaint();
                    }
                    (None, BUTTON_RIGHT) => {
                        cx.emit(Event::RowContext(cx.id, None, Point::new(*x, *y)));
                    }
                    _ => return false,
                }
                true
            }
            Input::Release { .. } => {
                if let Some((i, _, count, true)) = self.press.take() {
                    self.pick(cx, i, false, false, false);
                    if count == 2 {
                        cx.emit(Event::RowActivated(cx.id, self.model.key(i)));
                    }
                }
                self.bar_grab = None;
                if self.band.take().is_some() {
                    cx.emit(Event::RowSelected(cx.id, self.sel.cursor()));
                    cx.repaint();
                }
                true
            }
            Input::FocusIn | Input::FocusOut => {
                self.typed.clear();
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn access(&self) -> Access {
        Access {
            role: Role::List,
            items: self
                .visible()
                .map(|i| {
                    (
                        self.model.cell(i, 0).text.into_owned(),
                        self.sel.contains(self.model.key(i)),
                        self.item_bounds(i),
                    )
                })
                .collect(),
            ..Access::default()
        }
    }
}

impl<M: TableModel> IconGrid<M> {
    fn layout(&mut self, b: Bounds, bar: f32, pad: f32, theme: &crate::Theme) {
        let line_h = theme.metrics.line_h;
        let side = self.side(&theme.metrics);
        let cw = (side * 2.0).max(side + 4.0 * pad);
        let ch = side + 3.0 * pad + 2.0 * line_h;
        self.view = Bounds::new(b.x0, b.y0, (b.x1 - bar).max(b.x0), b.y1);
        self.cols = ((self.view.w() / cw).floor() as usize).max(1);

        self.cell = (self.view.w() / self.cols as f32, ch);
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }
}
