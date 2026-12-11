use crate::geom::{Bounds, PxRect, px};
use crate::image::Image;
use crate::popup::IRect;
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, CursorShape, Cx, Event, Input, PaintCx,
    Point, Role, Widget,
};
use crate::widget::{Constraint, MeasureCx, Measured};
use crate::zoom::{Fit, Pair, WHEEL_STEP, Zoom};

use super::Empty;
use super::annotate::{Annotation, Release, Style};
use crate::marks::{Mark, Pt, Tool};
use std::sync::Arc;
use super::canvas::{Canvas, CanvasDelegate};

pub fn mip_level(zoom: f32) -> usize {
    if zoom >= 1.0 || zoom <= 0.0 {
        return 0;
    }
    (-zoom.log2()).floor().max(0.0) as usize
}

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

pub fn crop_handle_at(rect: IRect, p: (f32, f32), tol: f32) -> Handle {
    let (l, t, r, b) = (
        rect.x as f32,
        rect.y as f32,
        rect.x1() as f32,
        (rect.y + rect.h) as f32,
    );
    let in_x = p.0 >= l - tol && p.0 <= r + tol;
    let in_y = p.1 >= t - tol && p.1 <= b + tol;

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

pub const ACTIVATE_DOUBLE: usize = 0;
pub const ACTIVATE_NEXT: usize = 1;
pub const ACTIVATE_PREVIOUS: usize = 2;
pub const ACTIVATE_MARKS: usize = 3;
pub const ACTIVATE_TEXT: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wheel {
    #[default]
    Pan,
    Zoom,
    Navigate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backdrop {
    #[default]
    Plain,
    Sunken,
    Checker,
}

struct Fitted {
    id: u64,
    size: (u32, u32),
    region: (i32, i32, i32, i32),
    image: Image,
}

struct ImageDelegate {
    image: Option<Image>,

    mips: Vec<Image>,
    zoom: Zoom,
    backdrop: Backdrop,
    smooth: bool,
    wheel: Wheel,
    wheel_acc: f32,
    fitted: Option<Fitted>,

    view: (f32, f32),
    drag: Option<Drag>,
    pending: Option<(Point, Point)>,
    crop: Option<Crop>,
    annot: Option<Annotation>,
    hover: Option<(f32, f32)>,
    empty: Option<Empty>,
    grab: f32,
}

impl ImageDelegate {
    fn size(&self) -> (f32, f32) {
        self.image
            .as_ref()
            .map_or((0.0, 0.0), |i| (i.width() as f32, i.height() as f32))
    }

    fn view_pair(&self) -> Pair {
        self.view
    }

    fn to_image(&self, at: Point) -> (f32, f32) {
        self.zoom
            .to_image(self.size(), self.view_pair(), (at.x, at.y))
    }

    fn anchor_to(&mut self, moved: Option<(Pair, Pair)>) {
        if let Some((before, after)) = moved {
            self.pending = Some((Point::new(before.0, before.1), Point::new(after.0, after.1)));
        }
    }

    fn wheel_target(&self, ctrl: bool) -> bool {
        match self.wheel {
            Wheel::Zoom => !ctrl,
            _ => ctrl,
        }
    }

    fn zoom_about(&mut self, factor: f32, at: Point) {
        let moved = self
            .zoom
            .zoom_about(factor, self.size(), self.view, (at.x, at.y));
        self.anchor_to(moved);
    }

    fn zoom_step(&mut self, dir: i32, at: Point) {
        let moved = self.zoom.step(dir, self.size(), self.view, (at.x, at.y));
        self.anchor_to(moved);
    }

    fn zoom_level(&mut self, level: f32, at: Point) {
        let moved = self
            .zoom
            .zoom_to(level, self.size(), self.view, (at.x, at.y));
        self.anchor_to(moved);
    }

    fn set_image(&mut self, img: Option<Image>) {
        self.mips = img.iter().cloned().collect();
        self.fitted = None;
        self.image = img;
        self.drag = None;
        self.pending = None;
        if let Some(c) = &mut self.crop {
            c.rect = None;
        }
        self.init_crop();
    }

    fn mark_tol(&self) -> f32 {
        let fw = self.annot.as_ref().map_or(1.0, |a| a.frame.0);
        self.grab / self.zoom.level() * fw / self.size().0.max(1.0)
    }

    fn to_pt(&self, at: Point) -> Pt {
        let (x, y) = self.to_image(at);
        let (iw, ih) = self.size();
        let (fw, fh) = self.annot.as_ref().map_or((iw, ih), |a| a.frame);
        Pt::new(x * fw / iw.max(1.0), y * fh / ih.max(1.0))
    }

    fn image_bounds(&self) -> (i32, i32) {
        self.image
            .as_ref()
            .map_or((0, 0), |i| (i.width() as i32, i.height() as i32))
    }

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

    fn paint_pixels(&mut self, cx: &mut PaintCx<'_, '_>, m: &Image, dest: PxRect) {
        let (dw, dh) = (dest.w() as u32, dest.h() as u32);
        if self.zoom.level() >= 1.0 {
            let smooth = self.smooth.then(|| cx.scaled(m, dw, dh)).flatten();
            match smooth {
                Some(fitted) => cx.painter.image(&fitted, dest, None),
                None => cx.painter.image_nearest(m, dest, None),
            }
            return;
        }
        let vis = dest.intersect(&cx.painter.clip());
        if vis.is_empty() {
            return;
        }
        let region = (
            vis.x0 - dest.x0,
            vis.y0 - dest.y0,
            vis.x1 - dest.x0,
            vis.y1 - dest.y0,
        );
        let fresh = self
            .fitted
            .as_ref()
            .is_some_and(|f| f.id == m.id() && f.size == (dw, dh) && f.region == region);
        if !fresh {
            self.fitted = downscale(m, (dw, dh), region).map(|image| Fitted {
                id: m.id(),
                size: (dw, dh),
                region,
                image,
            });
        }
        match &self.fitted {
            Some(f) => {
                let at = PxRect::new(vis.x0, vis.y0, vis.x1, vis.y1);
                cx.painter.image(&f.image, at, None);
            }
            None => cx.painter.image_nearest(m, dest, None),
        }
    }

    fn start_crop_drag(&mut self, at: Point, tol_px: f32) -> bool {
        let u = self.to_image(at);
        let bounds = self.image_bounds();
        let Some(c) = &self.crop else { return false };
        let p = (crate::geom::px(u.0, 1.0), crate::geom::px(u.1, 1.0));
        self.drag = Some(match c.rect {
            Some(r) => {
                let h = crop_handle_at(r, u, tol_px / self.zoom.level());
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
        let z = self.zoom.resolve(self.size(), vp);
        let (iw, ih) = self.size();
        (iw * z, ih * z)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
        self.view = (cx.bounds.w(), cx.bounds.h());
        self.grab = cx.theme.metrics.md;
        let Some(img) = self.image.clone() else {
            if let Some(e) = &self.empty {
                let look = cx.look(&cx.theme.window);
                e.paint(cx, &look, cx.bounds);
            }
            return;
        };
        let (s, z) = (cx.scale, self.zoom.level());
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
        match self.backdrop {
            Backdrop::Plain => {}
            Backdrop::Sunken => cx.painter.fill(vpx, cx.theme.tokens.colors.sunken),
            Backdrop::Checker => paint_checker(cx, dest),
        }
        let level = self.ensure_level(mip_level(z));
        if let Some(m) = self.mips.get(level).cloned() {
            self.paint_pixels(cx, &m, dest);
        }
        if let Some(rect) = self.crop.as_ref().and_then(|c| c.rect) {
            paint_crop(cx, dest, (iw, ih), rect);
        }
        if let Some(mip) = self.mips.get(level).cloned()
            && let Some(a) = &mut self.annot
        {
            a.paint(cx, dest, &mip);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
        if self.image.is_none() {
            return false;
        }
        let before = self.zoom.level();
        let handled = match (ev, at) {
            (Input::Scroll { dy, steps120_y, .. }, at) if self.wheel_target(cx.mods.ctrl) => {
                let n = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0
                } else {
                    dy / (3.0 * cx.theme.metrics.control_h)
                };
                if let Some(at) = at {
                    self.zoom_about(WHEEL_STEP.powf(-n), at);
                }
                true
            }
            (Input::Scroll { dy, steps120_y, .. }, _)
                if self.wheel == Wheel::Navigate && !cx.mods.ctrl && !cx.mods.shift =>
            {
                let n = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0
                } else {
                    dy / (3.0 * cx.theme.metrics.control_h)
                };
                self.wheel_acc += n;
                while self.wheel_acc.abs() >= 1.0 {
                    let code = if self.wheel_acc > 0.0 {
                        ACTIVATE_NEXT
                    } else {
                        ACTIVATE_PREVIOUS
                    };
                    self.wheel_acc -= self.wheel_acc.signum();
                    cx.emit(Event::Activated(cx.id, code));
                }
                true
            }
            (Input::Scroll { .. }, _) if cx.mods.ctrl => true,
            (
                Input::Press {
                    button: BUTTON_RIGHT,
                    x,
                    y,
                    ..
                },
                _,
            ) => {
                cx.emit(Event::RowContext(cx.id, None, Point::new(*x, *y)));
                true
            }
            (
                Input::Press {
                    button: BUTTON_LEFT,
                    count,
                    ..
                },
                Some(at),
            ) => {
                if self.annot.as_ref().is_some_and(|a| a.editing) {
                    let (p, tol) = (self.to_pt(at), self.mark_tol());
                    if let Some(a) = &mut self.annot {
                        if *count == 2 && a.double_click(p, tol) {
                            cx.emit(Event::Activated(cx.id, ACTIVATE_TEXT));
                            return true;
                        }
                        if a.press(p, tol) {
                            cx.emit(Event::Changed(cx.id));
                            return true;
                        }
                    }
                    self.drag = Some(Drag::Pan(at));
                    return true;
                }
                if *count == 2 {
                    cx.emit(Event::Activated(cx.id, ACTIVATE_DOUBLE));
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
                if self.annot.as_ref().is_some_and(Annotation::is_busy) {
                    let (p, tol) = (self.to_pt(at), self.mark_tol());
                    if let Some(a) = &mut self.annot {
                        a.drag(p, tol);
                    }
                    return true;
                }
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
                if *button == BUTTON_LEFT
                    && self.annot.as_ref().is_some_and(Annotation::is_busy) =>
            {
                match self.annot.as_mut().map(Annotation::release) {
                    Some(Release::Edited) => cx.emit(Event::Activated(cx.id, ACTIVATE_MARKS)),
                    Some(Release::Text) => cx.emit(Event::Activated(cx.id, ACTIVATE_TEXT)),
                    _ => {}
                }
                true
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
        if (self.zoom.level() - before).abs() > f32::EPSILON {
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
        match c
            .rect
            .map(|r| crop_handle_at(r, p, self.grab / self.zoom.level()))
        {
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
                .map(|_| format!("{:.0}%", self.zoom.level() * 100.0)),
            ..Access::default()
        }
    }
}

fn paint_checker(cx: &mut PaintCx<'_, '_>, dest: PxRect) {
    let s = cx.scale;
    let (surface, sunken) = (
        cx.theme.tokens.colors.surface,
        cx.theme.tokens.colors.sunken,
    );
    let cell = px(cx.theme.metrics.lg, s).max(1);
    let vis = dest.intersect(&cx.painter.clip());
    cx.painter.fill(vis, surface);
    if vis.is_empty() {
        return;
    }
    let (c0, r0) = ((vis.x0 - dest.x0) / cell, (vis.y0 - dest.y0) / cell);
    let mut ry = r0;
    while dest.y0 + ry * cell < vis.y1 {
        let mut cxi = c0;
        while dest.x0 + cxi * cell < vis.x1 {
            if (cxi + ry) % 2 != 0 {
                let (a, b) = (dest.x0 + cxi * cell, dest.y0 + ry * cell);
                cx.painter.fill(
                    PxRect::new(a, b, a + cell, b + cell).intersect(&vis),
                    sunken,
                );
            }
            cxi += 1;
        }
        ry += 1;
    }
}

struct Taps {
    first: usize,
    weights: Vec<f32>,
}

fn axis_taps(src: usize, dst: usize, from: usize, to: usize) -> Vec<Taps> {
    let k = src as f64 / dst as f64;
    (from..to)
        .map(|d| {
            let a = d as f64 * k;
            let b = ((d + 1) as f64 * k).min(src as f64);
            let first = (a.floor() as usize).min(src.saturating_sub(1));
            let end = (b.ceil() as usize).clamp(first + 1, src.max(first + 1));
            let mut weights: Vec<f32> = (first..end)
                .map(|i| ((i as f64 + 1.0).min(b) - (i as f64).max(a)).max(0.0) as f32)
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                for w in &mut weights {
                    *w /= sum;
                }
            }
            Taps { first, weights }
        })
        .collect()
}

fn downscale(src: &Image, size: (u32, u32), region: (i32, i32, i32, i32)) -> Option<Image> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (dw, dh) = (size.0 as usize, size.1 as usize);
    let (rx0, ry0) = (
        usize::try_from(region.0).ok()?,
        usize::try_from(region.1).ok()?,
    );
    let (rx1, ry1) = (
        usize::try_from(region.2).ok()?,
        usize::try_from(region.3).ok()?,
    );
    if rx1 <= rx0 || ry1 <= ry0 || rx1 > dw || ry1 > dh || dw == 0 || dh == 0 {
        return None;
    }
    let (rw, rh) = (rx1 - rx0, ry1 - ry0);
    let hx = axis_taps(sw, dw, rx0, rx1);
    let vy = axis_taps(sh, dh, ry0, ry1);
    let data = src.data();
    let row_of = |y: usize| -> Option<Vec<f32>> {
        let row = data.get(y * sw * 4..(y + 1) * sw * 4)?;
        let mut out = Vec::with_capacity(rw * 4);
        for t in &hx {
            let mut acc = [0f32; 4];
            for (w, p) in t
                .weights
                .iter()
                .zip(row.get(t.first * 4..)?.as_chunks::<4>().0.iter())
            {
                for (a, c) in acc.iter_mut().zip(p) {
                    *a += w * f32::from(*c);
                }
            }
            out.extend_from_slice(&acc);
        }
        Some(out)
    };
    let mut cache: Vec<(usize, Vec<f32>)> = Vec::new();
    let mut out = Vec::with_capacity(rw * rh * 4);
    for t in &vy {
        cache.retain(|(y, _)| *y >= t.first);
        for y in t.first..t.first + t.weights.len() {
            if !cache.iter().any(|(cy, _)| *cy == y) {
                cache.push((y, row_of(y)?));
            }
        }
        let mut acc = vec![0f32; rw * 4];
        for (w, y) in t.weights.iter().zip(t.first..) {
            let (_, r) = cache.iter().find(|(cy, _)| *cy == y)?;
            for (a, c) in acc.iter_mut().zip(r) {
                *a += w * c;
            }
        }
        out.extend(acc.iter().map(|v| (v + 0.5).clamp(0.0, 255.0) as u8));
    }
    Image::from_premultiplied(rw as u32, rh as u32, out)
}

pub(super) fn paint_grip(
    p: &mut crate::paint::Painter<'_>,
    x: i32,
    y: i32,
    hs: i32,
    w: i32,
    fill: rot_theme::Rgba,
    edge: rot_theme::Rgba,
) {
    let r = PxRect::new(x - hs / 2, y - hs / 2, x - hs / 2 + hs, y - hs / 2 + hs);
    p.fill(r, fill);
    p.frame(r, w, edge);
}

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
        paint_grip(p, x, y, hs, w, c.focused, c.background);
    }
}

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
                zoom: Zoom::default(),
                backdrop: Backdrop::Plain,
                smooth: false,
                wheel: Wheel::Pan,
                wheel_acc: 0.0,
                fitted: None,
                view: (0.0, 0.0),
                drag: None,
                pending: None,
                crop: None,
                annot: None,
                hover: None,
                empty: None,
                grab: 0.0,
            })
            .focusable(true),
        }
    }

    pub fn backdrop(mut self, b: Backdrop) -> ImageView {
        self.set_backdrop(b);
        self
    }

    pub fn set_backdrop(&mut self, b: Backdrop) -> bool {
        if self.canvas.delegate().backdrop == b {
            return false;
        }
        self.canvas.update(|d| d.backdrop = b);
        true
    }

    pub fn set_wheel(&mut self, w: Wheel) -> bool {
        if self.canvas.delegate().wheel == w {
            return false;
        }
        self.canvas.update(|d| d.wheel = w);
        true
    }

    pub fn set_smooth(&mut self, on: bool) -> bool {
        if self.canvas.delegate().smooth == on {
            return false;
        }
        self.canvas.update(|d| d.smooth = on);
        true
    }

    pub fn with_image(mut self, img: Image) -> ImageView {
        self.set_image(Some(img));
        self
    }

    pub fn set_empty(&mut self, empty: Option<Empty>) -> bool {
        if self.canvas.delegate().empty == empty {
            return false;
        }
        self.canvas.update(|d| d.empty = empty);
        true
    }

    pub fn set_image(&mut self, img: Option<Image>) -> bool {
        if self.image() == img.as_ref() {
            return false;
        }
        self.canvas.update(|d| d.set_image(img));
        self.canvas.set_offset(0.0, 0.0);
        true
    }

    pub fn set_frame(&mut self, img: Image) -> bool {
        let same = self
            .image()
            .is_some_and(|c| (c.width(), c.height()) == (img.width(), img.height()));
        if !same {
            return self.set_image(Some(img));
        }
        if self.image() == Some(&img) {
            return false;
        }
        self.canvas.update(|d| {
            d.mips = vec![img.clone()];
            d.fitted = None;
            d.image = Some(img);
        });
        true
    }

    pub fn image(&self) -> Option<&Image> {
        self.canvas.delegate().image.as_ref()
    }

    pub fn set_fit(&mut self, f: Fit) -> bool {
        if self.fit() == f {
            return false;
        }
        self.canvas.update(|d| d.zoom.set_fit(f));
        self.canvas.set_offset(0.0, 0.0);
        true
    }

    pub fn fit(&self) -> Fit {
        self.canvas.delegate().zoom.fit()
    }

    pub fn zoom(&self) -> f32 {
        let d = self.canvas.delegate();
        let vp = self.canvas.viewport();
        let mut z = d.zoom;
        z.resolve(d.size(), (vp.w(), vp.h()))
    }

    pub fn visible_rect(&self) -> (f32, f32, f32, f32) {
        let d = self.canvas.delegate();
        let vp = self.canvas.viewport();
        d.zoom
            .visible_rect(d.size(), (vp.w(), vp.h()), self.canvas.offset())
    }

    fn anchor_point(&self, around: Option<Point>) -> Point {
        let vp = self.canvas.viewport();
        let off = self.canvas.offset();
        let p = around.unwrap_or_else(|| Point::new(vp.w() / 2.0, vp.h() / 2.0));
        Point::new(p.x + off.0, p.y + off.1)
    }

    pub fn zoom_step(&mut self, dir: i32, around: Option<Point>) {
        let at = self.anchor_point(around);
        self.canvas.update(|d| d.zoom_step(dir, at));
    }

    pub fn set_zoom(&mut self, level: f32, around: Option<Point>) {
        let at = self.anchor_point(around);
        self.canvas.update(|d| d.zoom_level(level, at));
    }

    pub fn pan_to(&mut self, x: f32, y: f32) -> bool {
        self.canvas.set_offset(x, y)
    }

    pub fn offset(&self) -> (f32, f32) {
        self.canvas.offset()
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) -> bool {
        let o = self.canvas.offset();
        self.canvas.set_offset(o.0 + dx, o.1 + dy)
    }

    pub fn can_pan(&self) -> bool {
        let c = self.canvas.content();
        let vp = self.canvas.viewport();
        c.0 > vp.w() + 0.5 || c.1 > vp.h() + 0.5
    }

    pub fn zoom_by(&mut self, factor: f32, around: Option<Point>) {
        let at = self.anchor_point(around);
        self.canvas.update(|d| d.zoom_about(factor, at));
    }

    pub fn set_crop(&mut self, on: bool, ratio: Option<(u32, u32)>) -> bool {
        if !on && self.canvas.delegate().crop.is_none() {
            return false;
        }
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
                let fixed = crop_from_drag((r.x, r.y), (r.x1(), r.y + r.h), ratio, bounds);
                if let Some(c) = &mut d.crop {
                    c.rect = Some(fixed).filter(|f| f.w > 0 && f.h > 0);
                }
            }
            d.init_crop();
        });
        true
    }

    pub fn crop(&self) -> Option<IRect> {
        self.canvas
            .delegate()
            .crop
            .as_ref()
            .and_then(|c| c.rect)
            .filter(|r| r.w > 0 && r.h > 0)
    }

    pub fn viewport(&self) -> Bounds {
        self.canvas.viewport()
    }

    pub fn set_annotating(&mut self, on: bool, style: Style, frame: (u32, u32)) -> bool {
        self.canvas.update(|d| {
            d.drag = None;
            if on {
                let a = d.annot.get_or_insert_with(|| Annotation::new(style, frame));
                a.frame = (frame.0 as f32, frame.1 as f32);
                a.editing = true;
            } else if let Some(a) = &mut d.annot {
                a.editing = false;
                a.deselect();
                a.tool = Tool::Select;
                if a.marks().is_empty() {
                    d.annot = None;
                }
            }
            true
        })
    }

    pub fn annotating(&self) -> bool {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .is_some_and(|a| a.editing)
    }

    pub fn tool(&self) -> Tool {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .map_or(Tool::Select, |a| a.tool)
    }

    pub fn set_tool(&mut self, tool: Tool) -> bool {
        self.canvas.update(|d| {
            if let Some(a) = &mut d.annot {
                a.tool = tool;
                if tool != Tool::Select {
                    a.deselect();
                }
            }
            true
        })
    }

    pub fn style(&self) -> Option<Style> {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .map(|a| a.style.clone())
    }

    pub fn selected_mark(&self) -> Option<Mark> {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .and_then(|a| a.selected().cloned())
    }

    pub fn restyle(&mut self, style: Style) -> Option<Arc<[Mark]>> {
        self.canvas
            .update(|d| d.annot.as_mut().and_then(|a| a.restyle(style)))
    }

    pub fn marks(&self) -> Arc<[Mark]> {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .map_or_else(|| Arc::from(Vec::new()), Annotation::marks)
    }

    pub fn set_marks(&mut self, marks: Arc<[Mark]>, style: Style, frame: (u32, u32)) -> bool {
        self.canvas.update(|d| {
            if marks.is_empty() && d.annot.as_ref().is_some_and(|a| !a.editing) {
                d.annot = None;
                return true;
            }
            d.annot
                .get_or_insert_with(|| Annotation::new(style, frame))
                .set_marks(marks, frame);
            true
        })
    }

    pub fn deselect(&mut self) -> bool {
        self.canvas
            .update(|d| d.annot.as_mut().is_some_and(Annotation::deselect))
    }

    pub fn delete_selected(&mut self) -> Option<Arc<[Mark]>> {
        self.canvas
            .update(|d| d.annot.as_mut().and_then(Annotation::delete_selected))
    }

    pub fn nudge(&mut self, dx: f32, dy: f32) -> Option<Arc<[Mark]>> {
        self.canvas
            .update(|d| d.annot.as_mut().and_then(|a| a.nudge(dx, dy)))
    }

    pub fn text_target(&self) -> Option<(String, String)> {
        self.canvas
            .delegate()
            .annot
            .as_ref()
            .and_then(Annotation::text_target)
    }

    pub fn set_text(&mut self, text: &str) -> Option<Arc<[Mark]>> {
        self.canvas
            .update(|d| d.annot.as_mut().and_then(|a| a.set_text(text)))
    }

    pub fn cancel_text(&mut self) -> bool {
        self.canvas.update(|d| {
            if let Some(a) = &mut d.annot {
                a.cancel_text();
            }
            true
        })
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
