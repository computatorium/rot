use crate::geom::{Bounds, PxRect, px};
use crate::scrollbar::{self, Part, Thumb};
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Input, Key, PaintCx, Point, Role, Widget,
};
use crate::widget::{Constraint, MeasureCx, Measured};

const LINES_PER_DETENT: f32 = 3.0;

pub trait CanvasDelegate: 'static {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32);

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32));

    fn input(&mut self, _cx: &mut Cx<'_>, _ev: &Input, _at: Option<Point>) -> bool {
        false
    }

    fn anchor(&mut self) -> Option<(Point, Point)> {
        None
    }

    fn cursor(&self, _at: Point) -> CursorShape {
        CursorShape::Default
    }

    fn access(&self) -> Access {
        Access::default()
    }

    fn changed(&mut self, _cx: &mut Cx<'_>) {}

    fn frame(&mut self, _cx: &mut Cx<'_>, _t: crate::FrameTime) {}
}

pub fn viewport_for(size: (f32, f32), content: (f32, f32), bar: f32) -> ((f32, f32), bool, bool) {
    let (mut v, mut h) = (false, false);
    for _ in 0..3 {
        let vw = (size.0 - if v { bar } else { 0.0 }).max(0.0);
        let vh = (size.1 - if h { bar } else { 0.0 }).max(0.0);
        let nv = content.1 > vh + 0.5;
        let nh = content.0 > vw + 0.5;
        if (nv, nh) == (v, h) {
            break;
        }
        (v, h) = (nv, nh);
    }
    (
        (
            (size.0 - if v { bar } else { 0.0 }).max(0.0),
            (size.1 - if h { bar } else { 0.0 }).max(0.0),
        ),
        v,
        h,
    )
}

pub fn reveal(offset: f32, viewport: f32, a: f32, b: f32) -> f32 {
    if a < offset || b - a > viewport {
        a
    } else if b > offset + viewport {
        b - viewport
    } else {
        offset
    }
}

#[derive(Clone, Copy)]
struct BarGeom {
    strip: PxRect,
    thumb: Thumb,
}

pub struct Canvas<D: CanvasDelegate> {
    d: D,
    focusable: bool,
    offset: (f32, f32),
    content: (f32, f32),

    view: Bounds,

    synced: Option<((f32, f32), f32)>,
    dirty: bool,
    pending: Option<(Point, Point)>,
    bars: (bool, bool),

    geom: (Option<BarGeom>, Option<BarGeom>),

    grab: Option<(bool, i32)>,
    hover: Option<Point>,
    line: f32,
}

impl<D: CanvasDelegate> Canvas<D> {
    pub fn new(d: D) -> Canvas<D> {
        Canvas {
            d,
            focusable: false,
            offset: (0.0, 0.0),
            content: (0.0, 0.0),
            view: Bounds::default(),
            synced: None,
            dirty: true,
            pending: None,
            bars: (false, false),
            geom: (None, None),
            grab: None,
            hover: None,
            line: 20.0,
        }
    }

    pub fn focusable(mut self, f: bool) -> Canvas<D> {
        self.focusable = f;
        self
    }

    pub fn delegate(&self) -> &D {
        &self.d
    }

    pub fn update<R>(&mut self, f: impl FnOnce(&mut D) -> R) -> R {
        let r = f(&mut self.d);
        self.dirty = true;
        self.pending = self.d.anchor().or(self.pending);
        r
    }

    pub fn offset(&self) -> (f32, f32) {
        self.offset
    }

    pub fn set_offset(&mut self, x: f32, y: f32) -> bool {
        let before = self.offset;
        self.offset = (x.max(0.0), y.max(0.0));
        self.clamp();
        self.offset != before
    }

    pub fn viewport(&self) -> Bounds {
        self.view
    }

    pub fn content(&self) -> (f32, f32) {
        self.content
    }

    pub fn scroll_into_view(&mut self, b: Bounds) {
        let (vw, vh) = (self.view.w(), self.view.h());
        self.offset = (
            reveal(self.offset.0, vw, b.x0, b.x1),
            reveal(self.offset.1, vh, b.y0, b.y1),
        );
        self.clamp();
    }

    pub fn damage_content(&self, b: Bounds) -> Bounds {
        let t = b.translate(self.view.x0 - self.offset.0, self.view.y0 - self.offset.1);
        Bounds::new(
            t.x0.max(self.view.x0),
            t.y0.max(self.view.y0),
            t.x1.min(self.view.x1).max(t.x0.max(self.view.x0)),
            t.y1.min(self.view.y1).max(t.y0.max(self.view.y0)),
        )
    }

    fn max_offset(&self) -> (f32, f32) {
        (
            (self.content.0 - self.view.w()).max(0.0),
            (self.content.1 - self.view.h()).max(0.0),
        )
    }

    fn clamp(&mut self) {
        let m = self.max_offset();
        self.offset = (self.offset.0.clamp(0.0, m.0), self.offset.1.clamp(0.0, m.1));
    }

    fn sync(&mut self, bounds: Bounds, bar: f32, scale: f32) {
        let key = ((bounds.w(), bounds.h()), scale);
        if !self.dirty && self.synced == Some(key) {
            self.view = Bounds::new(
                bounds.x0,
                bounds.y0,
                bounds.x0 + self.view.w(),
                bounds.y0 + self.view.h(),
            );
            return;
        }
        let size = (bounds.w(), bounds.h());
        let mut c = self.d.content_size(size);
        let (mut vp, mut v, mut h) = viewport_for(size, c, bar);
        if vp != size {
            c = self.d.content_size(vp);
            (vp, v, h) = viewport_for(size, c, bar);
        }
        self.content = c;
        self.bars = (v, h);
        self.view = Bounds::new(bounds.x0, bounds.y0, bounds.x0 + vp.0, bounds.y0 + vp.1);
        self.synced = Some(key);
        self.dirty = false;
        if let Some((before, after)) = self.pending.take() {
            self.offset = (
                self.offset.0 + after.x - before.x,
                self.offset.1 + after.y - before.y,
            );
        }
        self.clamp();
    }

    fn bar_params(cx_theme: &crate::theme::Theme, overlay: bool) -> f32 {
        if overlay {
            0.0
        } else {
            cx_theme.metrics.scrollbar
        }
    }

    fn to_content(&self, x: f32, y: f32) -> Point {
        Point::new(
            x - self.view.x0 + self.offset.0,
            y - self.view.y0 + self.offset.1,
        )
    }

    fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        let before = self.offset;
        self.offset = (self.offset.0 + dx, self.offset.1 + dy);
        self.clamp();
        self.offset != before
    }

    fn key(&mut self, cx: &mut Cx<'_>, k: &crate::widget::KeyPress) -> bool {
        if k.mods.ctrl || k.mods.alt {
            return false;
        }
        let page = (self.view.h() - self.line).max(self.line);
        let (dx, dy) = match k.key {
            Key::Up => (0.0, -self.line),
            Key::Down => (0.0, self.line),
            Key::Left => (-self.line, 0.0),
            Key::Right => (self.line, 0.0),
            Key::PageUp => (0.0, -page),
            Key::PageDown => (0.0, page),
            Key::Home => (-f32::MAX / 4.0, -f32::MAX / 4.0),
            Key::End => (f32::MAX / 4.0, f32::MAX / 4.0),
            _ => return false,
        };

        let m = self.max_offset();
        let movable = (dx != 0.0 && m.0 > 0.0) || (dy != 0.0 && m.1 > 0.0);
        if !movable {
            return false;
        }
        if self.scroll_by(dx, dy) {
            cx.repaint();
        }
        true
    }

    fn press_bar(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) -> bool {
        let (xp, yp) = (px(x, cx.scale), px(y, cx.scale));
        let hit = |g: &Option<BarGeom>| {
            g.filter(|g| xp >= g.strip.x0 && xp < g.strip.x1 && yp >= g.strip.y0 && yp < g.strip.y1)
        };
        let m = self.max_offset();
        if let Some(g) = hit(&self.geom.0) {
            let at = yp - g.strip.y0;
            match scrollbar::part(g.thumb, at) {
                Part::Thumb => self.grab = Some((true, at - g.thumb.pos)),
                p => {
                    self.offset.1 =
                        scrollbar::page_to(self.offset.1, self.view.h(), self.line, m.1, p);
                }
            }
        } else if let Some(g) = hit(&self.geom.1) {
            let at = xp - g.strip.x0;
            match scrollbar::part(g.thumb, at) {
                Part::Thumb => self.grab = Some((false, at - g.thumb.pos)),
                p => {
                    self.offset.0 =
                        scrollbar::page_to(self.offset.0, self.view.w(), self.line, m.0, p);
                }
            }
        } else {
            return false;
        }
        cx.repaint();
        true
    }

    fn drag_bar(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) {
        let Some((vertical, g)) = self.grab else {
            return;
        };
        let m = self.max_offset();
        let geom = if vertical { self.geom.0 } else { self.geom.1 };
        let Some(b) = geom else { return };
        let (at, origin, track, max) = if vertical {
            (px(y, cx.scale), b.strip.y0, b.strip.h(), m.1)
        } else {
            (px(x, cx.scale), b.strip.x0, b.strip.w(), m.0)
        };
        let o = scrollbar::offset_at(track, b.thumb.len, at - origin - g, max);
        let slot = if vertical {
            &mut self.offset.1
        } else {
            &mut self.offset.0
        };
        if o != *slot {
            *slot = o;
            cx.repaint();
        }
    }
}

impl<D: CanvasDelegate> Widget for Canvas<D> {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.line = cx.theme.metrics.control_h;
        let s = cx.theme.metrics.control_h * 4.0;
        Measured::from((s, s))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let list = cx.look(&cx.theme.list);
        let sb = cx.look(&cx.theme.scrollbar);
        self.line = cx.theme.metrics.control_h;
        let bar = Self::bar_params(cx.theme, sb.overlay);
        self.sync(cx.bounds, bar, cx.scale);
        let clip = cx.painter.clip();
        let all = clip.intersect(&cx.px);

        cx.painter.set_clip(all);
        if let Some(bg) = list.bg {
            cx.painter.fill(cx.px, bg);
        }
        let view = self.view;
        let vpx = crate::geom::snap(view, cx.scale);
        let (full_b, full_px) = (cx.bounds, cx.px);
        cx.bounds = view;
        cx.px = vpx;
        cx.painter.set_clip(all.intersect(&vpx));
        self.d.paint(cx, self.offset);
        cx.bounds = full_b;
        cx.px = full_px;
        cx.painter.set_clip(all);
        if self.focusable && cx.focused && cx.window_focused {
            let w = cx.line(cx.theme.metrics.border);
            cx.painter.frame(vpx, w, cx.theme.tokens.colors.focused);
        }

        self.geom = (None, None);
        let tw = px(cx.theme.metrics.scrollbar, cx.scale);
        let min = px(cx.theme.metrics.control_h / 2.0, cx.scale);
        let bw = cx.line(cx.theme.metrics.bevel);
        let (px_all, viewport) = (cx.px, (view.w(), view.h()));
        let v_end = if self.bars.1 && !sb.overlay {
            vpx.y1
        } else {
            px_all.y1
        };
        if self.bars.0 {
            let strip = PxRect::new(px_all.x1 - tw, px_all.y0, px_all.x1, v_end);
            if let Some(t) =
                scrollbar::thumb(strip.h(), viewport.1, self.content.1, self.offset.1, min)
            {
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bw,
                    strip,
                    scrollbar::vertical_rects(strip, t),
                    matches!(self.grab, Some((true, _))),
                );
                self.geom.0 = Some(BarGeom { strip, thumb: t });
            }
        }
        if self.bars.1 {
            let h_end = if self.bars.0 && !sb.overlay {
                vpx.x1
            } else {
                px_all.x1
            };
            let strip = PxRect::new(px_all.x0, px_all.y1 - tw, h_end, px_all.y1);
            if let Some(t) =
                scrollbar::thumb(strip.w(), viewport.0, self.content.0, self.offset.0, min)
            {
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bw,
                    strip,
                    scrollbar::horizontal_rects(strip, t),
                    matches!(self.grab, Some((false, _))),
                );
                self.geom.1 = Some(BarGeom { strip, thumb: t });
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let sb = cx.look(&cx.theme.scrollbar);
        self.line = cx.theme.metrics.control_h;
        let bar = Self::bar_params(cx.theme, sb.overlay);
        self.sync(cx.bounds, bar, cx.scale);
        match ev {
            Input::PointerMove { x, y } if self.grab.is_some() => {
                self.drag_bar(cx, *x, *y);
                return true;
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } if self.grab.take().is_some() => {
                cx.repaint();
                return true;
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self.press_bar(cx, *x, *y) => {
                return true;
            }
            _ => {}
        }
        let at = match ev {
            Input::PointerMove { x, y }
            | Input::Press { x, y, .. }
            | Input::Release { x, y, .. } => Some(self.to_content(*x, *y)),
            Input::Scroll { .. } | Input::PointerEnter => self.hover,
            _ => None,
        };
        if let Input::PointerMove { .. } = ev {
            self.hover = at;
        } else if let Input::PointerLeave = ev {
            self.hover = None;
        }
        let zoom = matches!(ev, Input::Scroll { .. }) && cx.mods.ctrl;
        let consumed = self.d.input(cx, ev, at);
        if consumed {
            self.dirty = true;
            self.pending = self.d.anchor();
            self.sync(cx.bounds, bar, cx.scale);
            cx.repaint();
            return true;
        }
        if zoom {
            return false;
        }
        match ev {
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => {
                let step = |n: i32, d: f32| {
                    if n != 0 {
                        n as f32 / 120.0 * LINES_PER_DETENT * self.line
                    } else {
                        d
                    }
                };
                let (mut sx, mut sy) = (step(*steps120_x, *dx), step(*steps120_y, *dy));
                if cx.mods.shift && sx == 0.0 {
                    (sx, sy) = (sy, 0.0);
                }
                if self.scroll_by(sx, sy) {
                    cx.repaint();
                }
                true
            }
            Input::Key(k) if self.focusable => self.key(cx, k),
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        self.focusable
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        self.d.changed(cx);
    }

    fn frame(&mut self, cx: &mut Cx<'_>, t: crate::FrameTime) {
        self.d.frame(cx, t);
    }

    fn cursor(&self) -> CursorShape {
        self.hover
            .map_or(CursorShape::Default, |p| self.d.cursor(p))
    }

    fn invalidate(&mut self) {
        self.dirty = true;
    }

    fn access(&self) -> Access {
        let mut a = self.d.access();
        if a.role == Role::Group {
            a.role = Role::ScrollView;
        }
        a
    }
}
