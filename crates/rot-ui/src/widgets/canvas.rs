//! A scrolling canvas: the one place custom-drawn content (document pages,
//! calendar grids, glyph grids, images) gets scrolling, scrollbars and
//! keyboard paging, so each of those writes only its drawing.
//!
//! The app (or a widget built on it, such as [`super::ImageView`]) supplies
//! a [`CanvasDelegate`]: how big the content is for a given viewport, how
//! to paint the visible part, and optionally how to react to input in
//! content coordinates. The canvas owns the offset, two thin scrollbars
//! (as [`super::List`]'s), wheel, arrow, Page and Home/End scrolling, and
//! the clip. Content that is smaller than the viewport is the delegate's to
//! place (centre it from `cx.bounds`).
//!
//! The delegate paints with `cx.bounds` / `cx.px` narrowed to the viewport
//! (the area without scrollbars) and the painter clipped to it; content
//! point `(x, y)` is at window `(cx.bounds.x0 + x - offset.0, cx.bounds.y0 +
//! y - offset.1)`.
//!
//! Damage: [`Ui::get_mut`](crate::Ui::get_mut) / [`Canvas::update`] repaint
//! the whole viewport; for partial changes use
//! [`Ui::get_mut_quiet`](crate::Ui::get_mut_quiet) and hand
//! [`Canvas::damage_content`] to [`Ui::damage_bounds`](crate::Ui::damage_bounds).

use crate::geom::{Bounds, PxRect, px};
use crate::scrollbar::{self, Part, Thumb};
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Input, Key, PaintCx, Point, Role, Widget,
};
use crate::widget::{Constraint, MeasureCx, Measured};

/// Wheel detents scroll this many lines.
const LINES_PER_DETENT: f32 = 3.0;

/// What a canvas shows and how it reacts. `'static` so the canvas can sit
/// in the widget tree.
pub trait CanvasDelegate: 'static {
    /// The content's size (logical px) for a viewport of this size (the
    /// area without scrollbars). Content that wraps to the width answers
    /// for it; the canvas asks again when the viewport, the scale or the
    /// content ([`Canvas::update`], consumed input) changed, never per
    /// frame.
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32);

    /// Paint the content scrolled by `offset`; see the module notes for the
    /// coordinates.
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32));

    /// Input before the canvas's own scrolling. Pointer events carry the
    /// point in content coordinates (`Some`, also outside the content);
    /// keys, focus and `PointerLeave` carry `None`. Return true to consume.
    /// Ctrl+wheel always arrives here (zoom), never scrolls.
    fn input(&mut self, _cx: &mut Cx<'_>, _ev: &Input, _at: Option<Point>) -> bool {
        false
    }

    /// Scroll so a point of the content stays put on screen across a change
    /// of content size or position (zoom around the pointer, drag to pan):
    /// `(before, after)`, the point in content coordinates before the
    /// change and where the same spot is in the new content. The canvas
    /// scrolls by `after - before`. Asked after every consumed input and
    /// [`Canvas::update`]; take it once.
    fn anchor(&mut self) -> Option<(Point, Point)> {
        None
    }

    fn cursor(&self, _at: Point) -> CursorShape {
        CursorShape::Default
    }

    fn access(&self) -> Access {
        Access::default()
    }
}

/// Which scrollbars a content size needs inside a box, and the viewport
/// that leaves. Pure; the viewport shrinks by the bar thickness `bar` for
/// each bar shown (0 for overlay bars).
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

/// The offset that shows `b` (content coordinates) with the least movement
/// along one axis.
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
    /// Viewport (window coordinates, logical) of the last sync.
    view: Bounds,
    /// Size and scale `content` was computed for.
    synced: Option<((f32, f32), f32)>,
    dirty: bool,
    pending: Option<(Point, Point)>,
    bars: (bool, bool),
    /// Vertical and horizontal bars of the last paint (physical).
    geom: (Option<BarGeom>, Option<BarGeom>),
    /// (vertical bar?, distance of the grab from the thumb start).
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

    /// Takes part in the Tab chain and the keyboard scrolls it.
    pub fn focusable(mut self, f: bool) -> Canvas<D> {
        self.focusable = f;
        self
    }

    pub fn delegate(&self) -> &D {
        &self.d
    }

    /// Change the delegate; the content is measured again and everything
    /// repainted (the offset is then clamped and any
    /// [`CanvasDelegate::anchor`] applied).
    pub fn update<R>(&mut self, f: impl FnOnce(&mut D) -> R) -> R {
        let r = f(&mut self.d);
        self.dirty = true;
        self.pending = self.d.anchor().or(self.pending);
        r
    }

    pub fn offset(&self) -> (f32, f32) {
        self.offset
    }

    pub fn set_offset(&mut self, x: f32, y: f32) {
        self.offset = (x.max(0.0), y.max(0.0));
        self.clamp();
    }

    /// The viewport (window coordinates, logical) of the last layout; empty
    /// before the first paint.
    pub fn viewport(&self) -> Bounds {
        self.view
    }

    /// The content size of the last layout.
    pub fn content(&self) -> (f32, f32) {
        self.content
    }

    /// Scroll the least that shows `b` (content coordinates).
    pub fn scroll_into_view(&mut self, b: Bounds) {
        let (vw, vh) = (self.view.w(), self.view.h());
        self.offset = (
            reveal(self.offset.0, vw, b.x0, b.x1),
            reveal(self.offset.1, vh, b.y0, b.y1),
        );
        self.clamp();
    }

    /// A content box as window bounds, clipped to the viewport: for
    /// [`crate::Ui::damage_bounds`] after a partial change.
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

    /// Recompute content size and viewport for `bounds` when anything they
    /// depend on changed.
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
            // Content that wraps to the width may now be taller.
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
        // Nothing to scroll along an axis: do not swallow the key.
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
        // The box behind the content.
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
        // Scrollbars.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_appear_when_content_exceeds_the_viewport() {
        assert_eq!(
            viewport_for((100.0, 100.0), (50.0, 50.0), 10.0),
            ((100.0, 100.0), false, false)
        );
        assert_eq!(
            viewport_for((100.0, 100.0), (50.0, 300.0), 10.0),
            ((90.0, 100.0), true, false)
        );
        assert_eq!(
            viewport_for((100.0, 100.0), (300.0, 50.0), 10.0),
            ((100.0, 90.0), false, true)
        );
        // Content that fits only without the other bar still needs both.
        assert_eq!(
            viewport_for((100.0, 100.0), (95.0, 300.0), 10.0),
            ((90.0, 90.0), true, true)
        );
        // Overlay bars take no room.
        assert_eq!(
            viewport_for((100.0, 100.0), (500.0, 500.0), 0.0),
            ((100.0, 100.0), true, true)
        );
    }

    use crate::tests::{Frame, px_of, ui_with};
    use crate::widget::{Event, Id, KeyPress, Mods};
    use crate::{Layout, Ui};
    use rot_theme::Rgba;

    /// Paints a red box at content (10, 10) 20x20; records input.
    struct Probe {
        size: (f32, f32),
        seen: Vec<String>,
        view_seen: (f32, f32),
    }

    impl CanvasDelegate for Probe {
        fn content_size(&mut self, vp: (f32, f32)) -> (f32, f32) {
            self.view_seen = vp;
            self.size
        }
        fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
            let s = cx.scale;
            let r = PxRect::new(
                cx.px.x0 + px(10.0 - offset.0, s),
                cx.px.y0 + px(10.0 - offset.1, s),
                cx.px.x0 + px(30.0 - offset.0, s),
                cx.px.y0 + px(30.0 - offset.1, s),
            );
            cx.painter.fill(r, Rgba::rgb(200, 10, 20));
        }
        fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
            match ev {
                Input::Press { .. } => {
                    self.seen.push(format!(
                        "press {:?}",
                        at.map(|p| (
                            crate::geom::px(p.x, 1.0) as f32,
                            crate::geom::px(p.y, 1.0) as f32
                        ))
                    ));
                    true
                }
                Input::Scroll { .. } if cx.mods.ctrl => {
                    self.seen.push("zoom".into());
                    true
                }
                _ => false,
            }
        }
    }

    fn canvas(scale: f32, size: (f32, f32)) -> (Ui, Id<Canvas<Probe>>) {
        let mut id = None;
        let mut ui = ui_with(240.0, 180.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().align(crate::Align::Stretch));
            let p = Probe {
                size,
                seen: Vec::new(),
                view_seen: (0.0, 0.0),
            };
            id = Some(ui.add(
                r,
                Canvas::new(p).focusable(true),
                Layout::default().grow(1.0),
            ));
        });
        ui.layout();
        (ui, id.expect("added"))
    }

    fn drain(ui: &mut Ui) -> Vec<Event> {
        std::iter::from_fn(|| ui.next_event()).collect()
    }

    #[test]
    fn content_is_offset_and_clipped_to_the_viewport_at_both_scales() {
        for scale in [1.0, 1.5] {
            let (mut ui, id) = canvas(scale, (1000.0, 1000.0));
            let mut f = Frame::new(&ui);
            f.paint(&mut ui);
            let r = px_of(&ui, id);
            let red = Rgba::rgb(200, 10, 20);
            assert_eq!(
                f.px(r.x0 + px(10.0, scale), r.y0 + px(10.0, scale)),
                red,
                "scale {scale}"
            );
            ui.get_mut(id).expect("canvas").set_offset(5.0, 0.0);
            f.paint(&mut ui);
            assert_eq!(f.px(r.x0 + px(5.0, scale), r.y0 + px(10.0, scale)), red);
            assert_ne!(f.px(r.x0 + px(5.0, scale) - 1, r.y0 + px(10.0, scale)), red);
            // The delegate saw the viewport without the bars.
            let bar = ui.theme().metrics.scrollbar;
            let v = ui.get(id).expect("canvas").viewport();
            assert!((v.w() - (r.w() as f32 / scale - bar)).abs() < 1.0, "{v:?}");
        }
    }

    #[test]
    fn wheel_scrolls_and_clamps_and_ctrl_wheel_goes_to_the_delegate() {
        let (mut ui, id) = canvas(1.0, (1000.0, 400.0));
        Frame::new(&ui).paint(&mut ui);
        let v = ui.get(id).expect("canvas").viewport();
        ui.pointer_move(v.x0 + 20.0, v.y0 + 20.0);
        let line = ui.theme().metrics.control_h;
        ui.scroll(0.0, 0.0, 0, 120);
        assert_eq!(ui.get(id).expect("canvas").offset(), (0.0, 3.0 * line));
        ui.scroll(0.0, 0.0, 0, 120 * 100);
        let max = 400.0 - v.h();
        assert_eq!(
            ui.get(id).expect("canvas").offset().1,
            max,
            "clamped to the content"
        );
        ui.scroll(0.0, 0.0, 0, -120 * 100);
        assert_eq!(ui.get(id).expect("canvas").offset().1, 0.0);
        // Shift+wheel scrolls sideways.
        ui.set_modifiers(Mods {
            shift: true,
            ..Mods::default()
        });
        ui.scroll(0.0, 0.0, 0, 120);
        assert_eq!(ui.get(id).expect("canvas").offset().0, 3.0 * line);
        // Ctrl+wheel is the delegate's and never scrolls.
        ui.set_modifiers(Mods {
            ctrl: true,
            ..Mods::default()
        });
        let before = ui.get(id).expect("canvas").offset();
        ui.scroll(0.0, 0.0, 0, 120);
        assert_eq!(ui.get(id).expect("canvas").offset(), before);
        assert_eq!(ui.get(id).expect("canvas").delegate().seen, ["zoom"]);
    }

    #[test]
    fn keys_scroll_only_where_there_is_room() {
        let (mut ui, id) = canvas(1.0, (100.0, 900.0));
        Frame::new(&ui).paint(&mut ui);
        let line = ui.theme().metrics.control_h;
        ui.set_focus(Some(id.id()));
        ui.key(KeyPress::new(Key::Down));
        assert_eq!(ui.get(id).expect("canvas").offset().1, line);
        ui.key(KeyPress::new(Key::PageDown));
        let page = ui.get(id).expect("canvas").offset().1;
        assert!(page > line * 3.0, "{page}");
        ui.key(KeyPress::new(Key::Home));
        assert_eq!(ui.get(id).expect("canvas").offset(), (0.0, 0.0));
        ui.key(KeyPress::new(Key::End));
        let end = ui.get(id).expect("canvas").offset().1;
        assert_eq!(end, 900.0 - ui.get(id).expect("canvas").viewport().h());
        // No horizontal room: Right is not swallowed.
        ui.key(KeyPress::new(Key::Right));
        assert_eq!(drain(&mut ui), [Event::Key(KeyPress::new(Key::Right))]);
    }

    #[test]
    fn pointer_events_carry_content_coordinates() {
        let (mut ui, id) = canvas(1.0, (1000.0, 1000.0));
        Frame::new(&ui).paint(&mut ui);
        ui.get_mut(id).expect("canvas").set_offset(30.0, 50.0);
        Frame::new(&ui).paint(&mut ui);
        let v = ui.get(id).expect("canvas").viewport();
        ui.pointer_move(v.x0 + 7.0, v.y0 + 9.0);
        ui.pointer_button(BUTTON_LEFT, true, 0);
        ui.pointer_button(BUTTON_LEFT, false, 5);
        assert_eq!(
            ui.get(id).expect("canvas").delegate().seen,
            ["press Some((37.0, 59.0))"]
        );
    }

    #[test]
    fn dragging_the_thumb_and_scroll_into_view_move_the_offset() {
        let (mut ui, id) = canvas(1.0, (100.0, 1200.0));
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        let r = px_of(&ui, id);
        let bar_w = ui.theme().metrics.scrollbar as i32;
        // Grab the thumb (it starts at the top of the strip) and drag down.
        let x = (r.x1 - bar_w / 2) as f32;
        ui.pointer_move(x, r.y0 as f32 + 3.0);
        ui.pointer_button(BUTTON_LEFT, true, 0);
        ui.pointer_move(x, r.y0 as f32 + 33.0);
        ui.pointer_button(BUTTON_LEFT, false, 5);
        let o = ui.get(id).expect("canvas").offset().1;
        assert!(o > 100.0, "thumb drag moved the content: {o}");
        // Reveal a box far below.
        let cv = ui.get_mut(id).expect("canvas");
        cv.scroll_into_view(Bounds::new(0.0, 1100.0, 10.0, 1120.0));
        let vh = cv.viewport().h();
        assert_eq!(cv.offset().1, 1120.0 - vh);
        // Damage maps a content box to the window, clipped.
        let d = cv.damage_content(Bounds::new(0.0, 1100.0, 10.0, 1120.0));
        assert!(d.y1 <= cv.viewport().y1 && d.y0 >= cv.viewport().y0 && d.h() > 0.0);
        let none = cv.damage_content(Bounds::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(none.h(), 0.0, "outside the viewport");
    }

    #[test]
    fn update_remeasures_the_content() {
        let (mut ui, id) = canvas(1.0, (100.0, 50.0));
        Frame::new(&ui).paint(&mut ui);
        assert_eq!(ui.get(id).expect("canvas").content(), (100.0, 50.0));
        ui.get_mut(id)
            .expect("canvas")
            .update(|d| d.size = (100.0, 800.0));
        Frame::new(&ui).paint(&mut ui);
        assert_eq!(ui.get(id).expect("canvas").content(), (100.0, 800.0));
        // A bar appeared: the delegate was asked again for the narrowed viewport.
        assert!(ui.get(id).expect("canvas").delegate().view_seen.0 < 240.0);
    }

    #[test]
    fn viewport_is_described_as_a_scroll_view() {
        let (ui, id) = canvas(1.0, (100.0, 100.0));
        assert_eq!(ui.get(id).expect("canvas").access().role, Role::ScrollView);
    }

    #[test]
    fn reveal_moves_the_least() {
        assert_eq!(reveal(50.0, 100.0, 60.0, 90.0), 50.0, "already visible");
        assert_eq!(reveal(50.0, 100.0, 20.0, 40.0), 20.0, "above");
        assert_eq!(
            reveal(50.0, 100.0, 160.0, 190.0),
            90.0,
            "below: end at the edge"
        );
        assert_eq!(
            reveal(50.0, 100.0, 10.0, 400.0),
            10.0,
            "larger than the view: its start"
        );
    }
}
