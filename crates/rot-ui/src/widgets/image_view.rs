//! An image viewer on the [`Canvas`]: fit modes and zoom, drag to pan,
//! Ctrl+wheel zoom at the pointer, a transparency checkerboard, an
//! optional crop selection, and a mip chain so shrunken images stay clean.
//!
//! Zoom 1.0 is one image pixel per logical pixel, like everything in the
//! toolkit: a [`Fit::Actual`] image at scale 1.5 covers 1.5 physical pixels
//! per image pixel, so a picture keeps its size on screen at any density.
//!
//! Zoomed out (below 1) the image is drawn from the level of a box-filtered
//! mip chain that is at most 2x away from the target size (bilinear only
//! within that range); levels are built on demand and kept per image.
//!
//! Events: [`Event::Changed`] after the user changed the zoom (Ctrl+wheel)
//! or finished a crop drag; [`Event::Activated`]`(id, 0)` on a double
//! click. Fit modes that follow the window size change the zoom silently;
//! read [`ImageView::zoom`] when needed.

use crate::geom::{Bounds, PxRect, px};
use crate::image::Image;
use crate::popup::IRect;
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, CursorShape, Cx, Event, Input, PaintCx, Point, Role, Widget,
};
use crate::widget::{Constraint, MeasureCx, Measured};

use super::canvas::{Canvas, CanvasDelegate};

/// Zoom limits (image pixels per logical pixel).
pub const MIN_ZOOM: f32 = 1.0 / 64.0;
pub const MAX_ZOOM: f32 = 64.0;
/// One wheel detent multiplies the zoom by this.
const ZOOM_STEP: f32 = 1.25;

/// How the image is sized in the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Whole image visible; never enlarged beyond its size.
    Window,
    /// Image width equals the view width (taller images scroll).
    Width,
    /// One image pixel per logical pixel.
    Actual,
    /// A fixed zoom.
    Zoom(f32),
}

/// The mip level for a zoom: the one whose size is within 2x of the target
/// (0 at and above 1.0).
pub fn mip_level(zoom: f32) -> usize {
    if zoom >= 1.0 || zoom <= 0.0 {
        return 0;
    }
    (-zoom.log2()).floor().max(0.0) as usize
}

/// The next mip level: 2x2 box average of premultiplied pixels (odd edges
/// average what exists).
pub fn box_half(img: &Image) -> Option<Image> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (nw, nh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
    let src = img.data();
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = (x * 2 + dx, y * 2 + dy);
                if sx < w && sy < h {
                    let i = (sy * w + sx) * 4;
                    let px = src.get(i..i + 4).unwrap_or_default();
                    for (acc, v) in sum.iter_mut().zip(px) {
                        *acc += u32::from(*v);
                    }
                    n += 1;
                }
            }
            out.extend(sum.iter().map(|v| ((v + n / 2) / n.max(1)) as u8));
        }
    }
    Image::from_premultiplied(nw as u32, nh as u32, out)
}

// ── crop maths (image pixels) ───────────────────────────────────────────

/// Edges a crop handle moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Handle {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

impl Handle {
    fn corner(&self) -> bool {
        (self.left || self.right) && (self.top || self.bottom)
    }
}

/// The rectangle spanned by dragging from `anchor` to `to`, kept inside
/// `bounds` and (when given) to the aspect ratio `w:h` by shrinking.
pub fn crop_from_drag(
    anchor: (i32, i32),
    to: (i32, i32),
    ratio: Option<(u32, u32)>,
    bounds: (i32, i32),
) -> IRect {
    let anchor = (anchor.0.clamp(0, bounds.0), anchor.1.clamp(0, bounds.1));
    let to = (to.0.clamp(0, bounds.0), to.1.clamp(0, bounds.1));
    let (mut w, mut h) = ((to.0 - anchor.0).abs(), (to.1 - anchor.1).abs());
    if let Some((rw, rh)) = ratio.filter(|r| r.0 > 0 && r.1 > 0) {
        let (rw, rh) = (i64::from(rw), i64::from(rh));
        if i64::from(w) * rh > i64::from(h) * rw {
            w = (i64::from(h) * rw / rh) as i32;
        } else {
            h = (i64::from(w) * rh / rw) as i32;
        }
    }
    let x = if to.0 >= anchor.0 {
        anchor.0
    } else {
        anchor.0 - w
    };
    let y = if to.1 >= anchor.1 {
        anchor.1
    } else {
        anchor.1 - h
    };
    IRect::new(x, y, w, h)
}

/// `start` with the edges of `handle` dragged to `to`. With a ratio, a
/// corner pivots on the opposite corner and an edge keeps the other
/// dimension centred; a move that would leave the image is refused.
pub fn crop_resize(
    start: IRect,
    handle: Handle,
    to: (i32, i32),
    ratio: Option<(u32, u32)>,
    bounds: (i32, i32),
) -> IRect {
    let (mut l, mut t, mut r, mut b) = (start.x, start.y, start.x1(), start.y + start.h);
    let ratio = ratio.filter(|r| r.0 > 0 && r.1 > 0);
    if ratio.is_some() && handle.corner() {
        let ax = if handle.left { r } else { l };
        let ay = if handle.top { b } else { t };
        return crop_from_drag((ax, ay), to, ratio, bounds);
    }
    if handle.left {
        l = to.0.clamp(0, r - 1);
    }
    if handle.right {
        r = to.0.clamp(l + 1, bounds.0);
    }
    if handle.top {
        t = to.1.clamp(0, b - 1);
    }
    if handle.bottom {
        b = to.1.clamp(t + 1, bounds.1);
    }
    if let Some((rw, rh)) = ratio {
        let (rw, rh) = (i64::from(rw), i64::from(rh));
        if handle.left || handle.right {
            let h = ((i64::from(r - l) * rh / rw) as i32).max(1);
            let cy = (start.y + start.y + start.h) / 2;
            t = cy - h / 2;
            b = t + h;
        } else {
            let w = ((i64::from(b - t) * rw / rh) as i32).max(1);
            let cx = (start.x + start.x1()) / 2;
            l = cx - w / 2;
            r = l + w;
        }
        if l < 0 || t < 0 || r > bounds.0 || b > bounds.1 {
            return start;
        }
    }
    IRect::new(l, t, r - l, b - t)
}

/// Which edges of `rect` the image-pixel point `p` grips (within `tol`).
pub fn crop_handle_at(rect: IRect, p: (f32, f32), tol: f32) -> Handle {
    let (l, t, r, b) = (
        rect.x as f32,
        rect.y as f32,
        rect.x1() as f32,
        (rect.y + rect.h) as f32,
    );
    let in_x = p.0 >= l - tol && p.0 <= r + tol;
    let in_y = p.1 >= t - tol && p.1 <= b + tol;
    // The tolerance never swallows the whole rectangle.
    let tol_x = tol.min(rect.w as f32 / 3.0);
    let tol_y = tol.min(rect.h as f32 / 3.0);
    Handle {
        left: in_y && (p.0 - l).abs() <= tol_x,
        right: in_y && (p.0 - r).abs() <= tol_x,
        top: in_x && (p.1 - t).abs() <= tol_y,
        bottom: in_x && (p.1 - b).abs() <= tol_y,
    }
}

fn contains(r: IRect, p: (f32, f32)) -> bool {
    p.0 >= r.x as f32 && p.0 < r.x1() as f32 && p.1 >= r.y as f32 && p.1 < (r.y + r.h) as f32
}

enum Drag {
    Pan(Point),
    New((i32, i32)),
    Move { grab: (i32, i32), start: IRect },
    Resize { handle: Handle, start: IRect },
}

struct Crop {
    rect: Option<IRect>,
    ratio: Option<(u32, u32)>,
}

struct ImageDelegate {
    image: Option<Image>,
    /// Level 0 is the image itself.
    mips: Vec<Image>,
    fit: Fit,
    zoom: f32,
    checker: bool,
    /// Viewport of the last measure or paint (logical).
    view: (f32, f32),
    drag: Option<Drag>,
    pending: Option<(Point, Point)>,
    crop: Option<Crop>,
    hover: Option<(f32, f32)>,
}

impl ImageDelegate {
    fn size(&self) -> (f32, f32) {
        self.image
            .as_ref()
            .map_or((0.0, 0.0), |i| (i.width() as f32, i.height() as f32))
    }

    fn zoom_for(&self, vp: (f32, f32)) -> f32 {
        let (iw, ih) = self.size();
        if iw <= 0.0 || ih <= 0.0 {
            return 1.0;
        }
        let z = match self.fit {
            Fit::Window => (vp.0 / iw).min(vp.1 / ih).min(1.0),
            Fit::Width => vp.0 / iw,
            Fit::Actual => 1.0,
            Fit::Zoom(z) => z,
        };
        if z.is_finite() && z > 0.0 {
            z.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        }
    }

    /// Centring space on each axis when the image is smaller than the view.
    fn shift(&self, z: f32) -> (f32, f32) {
        let (iw, ih) = self.size();
        (
            ((self.view.0 - iw * z) / 2.0).max(0.0),
            ((self.view.1 - ih * z) / 2.0).max(0.0),
        )
    }

    fn to_image(&self, at: Point) -> (f32, f32) {
        let s = self.shift(self.zoom);
        ((at.x - s.0) / self.zoom, (at.y - s.1) / self.zoom)
    }

    fn zoom_about(&mut self, factor: f32, at: Point) {
        let z0 = self.zoom;
        let z1 = (z0 * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (z1 - z0).abs() < f32::EPSILON {
            return;
        }
        let u = self.to_image(at);
        self.fit = Fit::Zoom(z1);
        self.zoom = z1;
        let s1 = self.shift(z1);
        self.pending = Some((at, Point::new(u.0 * z1 + s1.0, u.1 * z1 + s1.1)));
    }

    fn set_image(&mut self, img: Option<Image>) {
        self.mips = img.iter().cloned().collect();
        self.image = img;
        self.drag = None;
        self.pending = None;
        if let Some(c) = &mut self.crop {
            c.rect = None;
        }
        self.init_crop();
    }

    fn image_bounds(&self) -> (i32, i32) {
        self.image
            .as_ref()
            .map_or((0, 0), |i| (i.width() as i32, i.height() as i32))
    }

    /// A fresh selection: the largest centred rectangle of the ratio (the
    /// whole image without one).
    fn init_crop(&mut self) {
        let bounds = self.image_bounds();
        let Some(c) = &mut self.crop else { return };
        if bounds.0 == 0 || c.rect.is_some() {
            return;
        }
        let full = crop_from_drag((0, 0), bounds, c.ratio, bounds);
        c.rect = Some(IRect::new(
            (bounds.0 - full.w) / 2,
            (bounds.1 - full.h) / 2,
            full.w,
            full.h,
        ));
    }

    fn ensure_level(&mut self, level: usize) -> usize {
        while self.mips.len() <= level {
            let Some(next) = self.mips.last().and_then(box_half) else {
                break;
            };
            self.mips.push(next);
        }
        level.min(self.mips.len().saturating_sub(1))
    }

    fn start_crop_drag(&mut self, at: Point, tol_px: f32) -> bool {
        let u = self.to_image(at);
        let bounds = self.image_bounds();
        let Some(c) = &self.crop else { return false };
        let p = (crate::geom::px(u.0, 1.0), crate::geom::px(u.1, 1.0));
        self.drag = Some(match c.rect {
            Some(r) => {
                let h = crop_handle_at(r, u, tol_px / self.zoom);
                if h != Handle::default() {
                    Drag::Resize {
                        handle: h,
                        start: r,
                    }
                } else if contains(r, u) {
                    Drag::Move {
                        grab: (p.0 - r.x, p.1 - r.y),
                        start: r,
                    }
                } else {
                    Drag::New((p.0.clamp(0, bounds.0), p.1.clamp(0, bounds.1)))
                }
            }
            None => Drag::New((p.0.clamp(0, bounds.0), p.1.clamp(0, bounds.1))),
        });
        true
    }

    fn drag_crop(&mut self, at: Point) {
        let u = self.to_image(at);
        let to = (crate::geom::px(u.0, 1.0), crate::geom::px(u.1, 1.0));
        let bounds = self.image_bounds();
        let Some(c) = &mut self.crop else { return };
        let ratio = c.ratio;
        match &self.drag {
            Some(Drag::New(a)) => c.rect = Some(crop_from_drag(*a, to, ratio, bounds)),
            Some(Drag::Move { grab, start }) => {
                let x = (to.0 - grab.0).clamp(0, (bounds.0 - start.w).max(0));
                let y = (to.1 - grab.1).clamp(0, (bounds.1 - start.h).max(0));
                c.rect = Some(IRect::new(x, y, start.w, start.h));
            }
            Some(Drag::Resize { handle, start }) => {
                c.rect = Some(crop_resize(*start, *handle, to, ratio, bounds));
            }
            _ => {}
        }
    }
}

impl CanvasDelegate for ImageDelegate {
    fn content_size(&mut self, vp: (f32, f32)) -> (f32, f32) {
        self.view = vp;
        let z = self.zoom_for(vp);
        self.zoom = z;
        let (iw, ih) = self.size();
        (iw * z, ih * z)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
        self.view = (cx.bounds.w(), cx.bounds.h());
        let Some(img) = self.image.clone() else {
            return;
        };
        let (s, z) = (cx.scale, self.zoom);
        let vpx = cx.px;
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (cw, ch) = (iw * z, ih * z);
        let dw = (px(cw, s)).max(1);
        let dh = (px(ch, s)).max(1);
        let x0 = if cw >= self.view.0 {
            vpx.x0 - px(offset.0, s)
        } else {
            vpx.x0 + (vpx.w() - dw) / 2
        };
        let y0 = if ch >= self.view.1 {
            vpx.y0 - px(offset.1, s)
        } else {
            vpx.y0 + (vpx.h() - dh) / 2
        };
        let dest = PxRect::new(x0, y0, x0 + dw, y0 + dh);
        if self.checker {
            let c = &cx.theme.tokens.colors;
            let cell = px(cx.theme.metrics.lg, s).max(1);
            let vis = dest.intersect(&cx.painter.clip());
            cx.painter.fill(vis, c.surface);
            if !vis.is_empty() {
                // Cells are anchored to the image so they do not swim.
                let (c0, r0) = ((vis.x0 - dest.x0) / cell, (vis.y0 - dest.y0) / cell);
                let mut ry = r0;
                while dest.y0 + ry * cell < vis.y1 {
                    let mut cxi = c0;
                    while dest.x0 + cxi * cell < vis.x1 {
                        if (cxi + ry) % 2 != 0 {
                            let (a, b) = (dest.x0 + cxi * cell, dest.y0 + ry * cell);
                            cx.painter.fill(
                                PxRect::new(a, b, a + cell, b + cell).intersect(&vis),
                                c.sunken,
                            );
                        }
                        cxi += 1;
                    }
                    ry += 1;
                }
            }
        }
        let level = self.ensure_level(mip_level(z));
        if let Some(m) = self.mips.get(level) {
            // One cached resample per zoom size; a destination too large to
            // cache is stretched by nearest pixel instead.
            match cx.scaled(m, dw as u32, dh as u32) {
                Some(fitted) => cx.painter.image(&fitted, dest, None),
                None => cx.painter.image_nearest(m, dest, None),
            }
        }
        if let Some(rect) = self.crop.as_ref().and_then(|c| c.rect) {
            paint_crop(cx, dest, (iw, ih), rect);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
        if self.image.is_none() {
            return false;
        }
        let before = self.zoom;
        let handled = match (ev, at) {
            (Input::Scroll { dy, steps120_y, .. }, Some(at)) if cx.mods.ctrl => {
                let n = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0
                } else {
                    dy / (3.0 * cx.theme.metrics.control_h)
                };
                self.zoom_about(ZOOM_STEP.powf(-n), at);
                true
            }
            (Input::Scroll { .. }, _) if cx.mods.ctrl => true,
            (
                Input::Press {
                    button: BUTTON_LEFT,
                    count,
                    ..
                },
                Some(at),
            ) => {
                if *count == 2 {
                    cx.emit(Event::Activated(cx.id, 0));
                    self.drag = None;
                    return true;
                }
                if self.crop.is_some() {
                    self.start_crop_drag(at, cx.theme.metrics.md)
                } else {
                    self.drag = Some(Drag::Pan(at));
                    true
                }
            }
            (
                Input::Press {
                    button: BUTTON_MIDDLE,
                    ..
                },
                Some(at),
            ) => {
                self.drag = Some(Drag::Pan(at));
                true
            }
            (Input::PointerMove { .. }, Some(at)) => {
                self.hover = self.crop.is_some().then(|| self.to_image(at));
                match self.drag {
                    Some(Drag::Pan(grab)) => {
                        self.pending = Some((at, grab));
                        true
                    }
                    Some(_) => {
                        self.drag_crop(at);
                        true
                    }
                    None => false,
                }
            }
            (Input::Release { button, .. }, _)
                if (*button == BUTTON_LEFT || *button == BUTTON_MIDDLE) && self.drag.is_some() =>
            {
                let crop_drag = !matches!(self.drag, Some(Drag::Pan(_)));
                self.drag = None;
                if crop_drag {
                    if let Some(c) = &mut self.crop
                        && c.rect.is_some_and(|r| r.w < 1 || r.h < 1)
                    {
                        c.rect = None;
                        self.init_crop();
                    }
                    cx.emit(Event::Changed(cx.id));
                }
                true
            }
            _ => false,
        };
        if (self.zoom - before).abs() > f32::EPSILON {
            cx.emit(Event::Changed(cx.id));
        }
        handled
    }

    fn anchor(&mut self) -> Option<(Point, Point)> {
        self.pending.take()
    }

    fn cursor(&self, _at: Point) -> CursorShape {
        let (Some(c), Some(p)) = (&self.crop, self.hover) else {
            return CursorShape::Default;
        };
        match c.rect.map(|r| crop_handle_at(r, p, 8.0 / self.zoom)) {
            Some(h) if h.corner() => CursorShape::Default,
            Some(h) if h.left || h.right => CursorShape::ResizeCol,
            Some(h) if h.top || h.bottom => CursorShape::ResizeRow,
            _ => CursorShape::Default,
        }
    }

    fn access(&self) -> Access {
        let (iw, ih) = self.size();
        Access {
            role: Role::Image,
            label: Some(match &self.image {
                Some(_) => format!("Image {iw:.0} by {ih:.0} pixels"),
                None => "No image".to_string(),
            }),
            value: self
                .image
                .as_ref()
                .map(|_| format!("{:.0}%", self.zoom * 100.0)),
            ..Access::default()
        }
    }
}

/// Dim everything outside the selection, frame it and draw its handles.
fn paint_crop(cx: &mut PaintCx<'_, '_>, dest: PxRect, img: (f32, f32), r: IRect) {
    let c = &cx.theme.tokens.colors;
    let (kx, ky) = (dest.w() as f32 / img.0, dest.h() as f32 / img.1);
    let sel = PxRect::new(
        dest.x0 + px(r.x as f32, kx),
        dest.y0 + px(r.y as f32, ky),
        dest.x0 + px(r.x1() as f32, kx),
        dest.y0 + px((r.y + r.h) as f32, ky),
    );
    let mut dim = c.background;
    dim.a = 150;
    let w = cx.line(cx.theme.metrics.border);
    let hs = px(cx.theme.metrics.sm, cx.scale).max(w * 2);
    let p = &mut *cx.painter;
    p.fill(PxRect::new(dest.x0, dest.y0, dest.x1, sel.y0), dim);
    p.fill(PxRect::new(dest.x0, sel.y1, dest.x1, dest.y1), dim);
    p.fill(PxRect::new(dest.x0, sel.y0, sel.x0, sel.y1), dim);
    p.fill(PxRect::new(sel.x1, sel.y0, dest.x1, sel.y1), dim);
    p.frame(sel, w, c.focused);
    // Handles: corners and edge middles.
    let (mx, my) = ((sel.x0 + sel.x1) / 2, (sel.y0 + sel.y1) / 2);
    for (x, y) in [
        (sel.x0, sel.y0),
        (mx, sel.y0),
        (sel.x1, sel.y0),
        (sel.x0, my),
        (sel.x1, my),
        (sel.x0, sel.y1),
        (mx, sel.y1),
        (sel.x1, sel.y1),
    ] {
        let hr = PxRect::new(x - hs / 2, y - hs / 2, x - hs / 2 + hs, y - hs / 2 + hs);
        p.fill(hr, c.focused);
        p.frame(hr, w, c.background);
    }
}

/// See the module notes.
pub struct ImageView {
    canvas: Canvas<ImageDelegate>,
}

impl Default for ImageView {
    fn default() -> ImageView {
        ImageView::new()
    }
}

impl ImageView {
    pub fn new() -> ImageView {
        ImageView {
            canvas: Canvas::new(ImageDelegate {
                image: None,
                mips: Vec::new(),
                fit: Fit::Window,
                zoom: 1.0,
                checker: false,
                view: (0.0, 0.0),
                drag: None,
                pending: None,
                crop: None,
                hover: None,
            })
            .focusable(true),
        }
    }

    /// Draw a checkerboard behind the image (transparent pictures).
    pub fn checker(mut self, on: bool) -> ImageView {
        self.canvas.update(|d| d.checker = on);
        self
    }

    pub fn with_image(mut self, img: Image) -> ImageView {
        self.set_image(Some(img));
        self
    }

    pub fn set_image(&mut self, img: Option<Image>) {
        self.canvas.update(|d| d.set_image(img));
        self.canvas.set_offset(0.0, 0.0);
    }

    pub fn image(&self) -> Option<&Image> {
        self.canvas.delegate().image.as_ref()
    }

    pub fn set_fit(&mut self, f: Fit) {
        self.canvas.update(|d| d.fit = f);
        self.canvas.set_offset(0.0, 0.0);
    }

    pub fn fit(&self) -> Fit {
        self.canvas.delegate().fit
    }

    /// The zoom now in effect (image pixels per logical pixel; exact after
    /// the first layout for the fit modes that follow the window).
    pub fn zoom(&self) -> f32 {
        self.canvas.delegate().zoom
    }

    /// Multiply the zoom by `factor` keeping the point `around` (logical,
    /// relative to the view's top-left; the centre when `None`) in place.
    pub fn zoom_by(&mut self, factor: f32, around: Option<Point>) {
        let vp = self.canvas.viewport();
        let off = self.canvas.offset();
        let p = around.unwrap_or_else(|| Point::new(vp.w() / 2.0, vp.h() / 2.0));
        let at = Point::new(p.x + off.0, p.y + off.1);
        self.canvas.update(|d| d.zoom_about(factor, at));
    }

    /// Show a crop selection (drag to make, move or resize it); `ratio`
    /// fixes the aspect (`(16, 9)`, `(1, 1)`). Off hides it.
    pub fn set_crop(&mut self, on: bool, ratio: Option<(u32, u32)>) {
        self.canvas.update(|d| {
            if !on {
                d.crop = None;
                d.drag = None;
                return;
            }
            let keep = d.crop.as_ref().and_then(|c| c.rect);
            d.crop = Some(Crop { rect: None, ratio });
            let bounds = d.image_bounds();
            if let (Some(r), true) = (keep, bounds.0 > 0) {
                // Conform the old selection to the new ratio.
                let fixed = crop_from_drag((r.x, r.y), (r.x1(), r.y + r.h), ratio, bounds);
                if let Some(c) = &mut d.crop {
                    c.rect = Some(fixed).filter(|f| f.w > 0 && f.h > 0);
                }
            }
            d.init_crop();
        });
    }

    /// The selection in image pixels while cropping.
    pub fn crop(&self) -> Option<IRect> {
        self.canvas
            .delegate()
            .crop
            .as_ref()
            .and_then(|c| c.rect)
            .filter(|r| r.w > 0 && r.h > 0)
    }

    /// The window box of the picture area (logical).
    pub fn viewport(&self) -> Bounds {
        self.canvas.viewport()
    }

}

impl Widget for ImageView {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        self.canvas.measure(cx, c)
    }
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.canvas.paint(cx);
    }
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        self.canvas.input(cx, ev)
    }
    fn focusable(&self) -> bool {
        Widget::focusable(&self.canvas)
    }
    fn cursor(&self) -> CursorShape {
        self.canvas.cursor()
    }
    fn invalidate(&mut self) {
        self.canvas.invalidate();
    }
    fn access(&self) -> Access {
        self.canvas.access()
    }
}

