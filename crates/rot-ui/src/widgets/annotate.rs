use std::sync::Arc;

use rot_theme::Rgba;

use crate::geom::{PxRect, px};
use crate::image::Image;
use crate::marks::{self, Grip, Map, Mark, Pt, Redaction, Shape, Span, TextBox, Tool};
use crate::widget::PaintCx;

const PEN_STEP: f32 = 0.25;
const TEXT_BOX_EM: (f32, f32) = (10.0, 2.0);

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub stroke: Rgba,
    pub fill: Option<Rgba>,
    pub size: f32,
    pub font: String,
    pub redaction: Redaction,
}

impl Style {
    pub fn of(&self, m: &Mark) -> Style {
        let mut out = self.clone();
        out.stroke = m.stroke;
        out.size = m.width;
        match &m.shape {
            Shape::Rect(_) | Shape::Ellipse(_) => out.fill = m.fill,
            Shape::Text(t) => out.font = t.font.clone(),
            Shape::Redact(_, k) => out.redaction = *k,
            _ => {}
        }
        out
    }
}

enum Gesture {
    Draw(Pt),
    Move { grab: Pt, orig: Mark },
    Grip { grip: Grip, orig: Mark },
}

struct Cached {
    mark: Mark,
    level: usize,
    x: i32,
    y: i32,
    image: Image,
}

pub struct Annotation {
    pub(crate) editing: bool,
    pub(crate) frame: (f32, f32),
    pub(crate) tool: Tool,
    pub(crate) style: Style,
    marks: Arc<[Mark]>,
    selected: Option<usize>,
    live: Option<Mark>,
    gesture: Option<Gesture>,
    pending_text: Option<Mark>,
    cache: Vec<Cached>,
}

impl Annotation {
    pub fn new(style: Style, frame: (u32, u32)) -> Annotation {
        Annotation {
            frame: (frame.0 as f32, frame.1 as f32),
            editing: false,
            tool: Tool::Select,
            style,
            marks: Arc::from(Vec::new()),
            selected: None,
            live: None,
            gesture: None,
            pending_text: None,
            cache: Vec::new(),
        }
    }

    pub fn marks(&self) -> Arc<[Mark]> {
        self.marks.clone()
    }

    pub fn set_marks(&mut self, marks: Arc<[Mark]>, frame: (u32, u32)) {
        self.frame = (frame.0 as f32, frame.1 as f32);
        self.marks = marks;
        self.live = None;
        self.gesture = None;
        self.pending_text = None;
        if self.selected.is_some_and(|i| i >= self.marks.len()) {
            self.selected = None;
        }
    }

    pub fn selected(&self) -> Option<&Mark> {
        self.selected.and_then(|i| self.marks.get(i))
    }

    pub fn deselect(&mut self) -> bool {
        self.selected.take().is_some()
    }

    pub fn is_busy(&self) -> bool {
        self.gesture.is_some()
    }

    fn replace(&mut self, i: usize, m: Mark) -> Arc<[Mark]> {
        let mut v = self.marks.to_vec();
        if let Some(slot) = v.get_mut(i) {
            *slot = m;
        }
        self.marks = Arc::from(v);
        self.marks.clone()
    }

    pub fn restyle(&mut self, style: Style) -> Option<Arc<[Mark]>> {
        self.style = style;
        let i = self.selected?;
        let old = self.marks.get(i)?;
        let font = self.style.font.clone();
        let mut m = old.clone();
        m.stroke = self.style.stroke;
        m.width = self.style.size;
        match &mut m.shape {
            Shape::Rect(_) | Shape::Ellipse(_) => m.fill = self.style.fill,
            Shape::Text(t) => t.font = font,
            Shape::Redact(_, k) => *k = self.style.redaction,
            _ => {}
        }
        (m != *old).then(|| self.replace(i, m))
    }

    pub fn delete_selected(&mut self) -> Option<Arc<[Mark]>> {
        let i = self.selected.take()?;
        let mut v = self.marks.to_vec();
        if i >= v.len() {
            return None;
        }
        v.remove(i);
        self.marks = Arc::from(v);
        Some(self.marks.clone())
    }

    pub fn nudge(&mut self, dx: f32, dy: f32) -> Option<Arc<[Mark]>> {
        let i = self.selected?;
        let moved = self.marks.get(i)?.translate(dx, dy);
        Some(self.replace(i, moved))
    }

    pub fn text_target(&self) -> Option<(String, String)> {
        let m = self.pending_text.as_ref().or_else(|| self.selected())?;
        match &m.shape {
            Shape::Text(t) => Some((t.text.clone(), t.font.clone())),
            _ => None,
        }
    }

    pub fn set_text(&mut self, text: &str) -> Option<Arc<[Mark]>> {
        if let Some(mut m) = self.pending_text.take() {
            if let Shape::Text(t) = &mut m.shape {
                t.text = text.to_string();
            }
            if m.is_degenerate() {
                return None;
            }
            let mut v = self.marks.to_vec();
            v.push(m);
            self.selected = Some(v.len() - 1);
            self.marks = Arc::from(v);
            return Some(self.marks.clone());
        }
        let i = self.selected?;
        let mut m = self.marks.get(i)?.clone();
        match &mut m.shape {
            Shape::Text(t) if t.text != text => t.text = text.to_string(),
            _ => return None,
        }
        if m.is_degenerate() {
            return self.delete_selected();
        }
        Some(self.replace(i, m))
    }

    pub fn cancel_text(&mut self) {
        self.pending_text = None;
    }

    fn build(&self, from: Pt, to: Pt) -> Mark {
        let s = &self.style;
        let span = Span::new(from, to);
        let shape = match self.tool {
            Tool::Arrow => Shape::Arrow(span),
            Tool::Line => Shape::Line(span),
            Tool::Ellipse => Shape::Ellipse(span),
            Tool::Highlight => Shape::Highlight(span),
            Tool::Redact => Shape::Redact(span, s.redaction),
            Tool::Text => Shape::Text(TextBox {
                area: span,
                text: String::new(),
                font: s.font.clone(),
            }),
            Tool::Pen => Shape::Pen(vec![from]),
            Tool::Rect | Tool::Select => Shape::Rect(span),
        };
        let fill = matches!(self.tool, Tool::Rect | Tool::Ellipse)
            .then_some(s.fill)
            .flatten();
        Mark::new(shape, s.stroke, fill, s.size)
    }

    pub fn press(&mut self, at: Pt, tol: f32) -> bool {
        if self.tool == Tool::Select
            && let Some(i) = self.selected
            && let Some(m) = self.marks.get(i)
            && let Some(grip) = m.grip_at(at, tol)
        {
            self.gesture = Some(Gesture::Grip {
                grip,
                orig: m.clone(),
            });
            return true;
        }
        if self.tool == Tool::Select {
            self.selected = marks::top_hit(&self.marks, at, tol);
            return match self.selected.and_then(|i| self.marks.get(i)) {
                Some(m) => {
                    self.gesture = Some(Gesture::Move {
                        grab: at,
                        orig: m.clone(),
                    });
                    true
                }
                None => false,
            };
        }
        self.selected = None;
        self.live = Some(self.build(at, at));
        self.gesture = Some(Gesture::Draw(at));
        true
    }

    pub fn drag(&mut self, to: Pt, tol: f32) {
        match &self.gesture {
            Some(Gesture::Draw(from)) => {
                let from = *from;
                if self.tool == Tool::Pen {
                    if let Some(Mark {
                        shape: Shape::Pen(points),
                        ..
                    }) = &mut self.live
                    {
                        let far = points
                            .last()
                            .is_none_or(|l| (l.x - to.x).hypot(l.y - to.y) >= tol * PEN_STEP);
                        if far {
                            points.push(to);
                        }
                    }
                } else {
                    self.live = Some(self.build(from, to));
                }
            }
            Some(Gesture::Move { grab, orig }) => {
                self.live = Some(orig.translate(to.x - grab.x, to.y - grab.y));
            }
            Some(Gesture::Grip { grip, orig }) => {
                self.live = Some(orig.drag_grip(*grip, to));
            }
            None => {}
        }
    }

    pub fn release(&mut self) -> Release {
        let gesture = self.gesture.take();
        let live = self.live.take();
        let (Some(g), Some(m)) = (gesture, live) else {
            return Release::None;
        };
        match g {
            Gesture::Draw(_) => {
                if let Shape::Text(t) = &m.shape {
                    let em = m.width;
                    let mut m = m.clone();
                    let n = t.area.normalized();
                    if n.width() < em || n.height() < em {
                        let b = Pt::new(n.a.x + em * TEXT_BOX_EM.0, n.a.y + em * TEXT_BOX_EM.1);
                        if let Shape::Text(t) = &mut m.shape {
                            t.area = Span::new(n.a, b);
                        }
                    }
                    self.pending_text = Some(m);
                    return Release::Text;
                }
                if m.is_degenerate() {
                    return Release::None;
                }
                let mut v = self.marks.to_vec();
                v.push(m);
                self.selected = Some(v.len() - 1);
                self.marks = Arc::from(v);
                Release::Edited
            }
            Gesture::Move { orig, .. } | Gesture::Grip { orig, .. } => {
                let Some(i) = self.selected else {
                    return Release::None;
                };
                if m == orig {
                    return Release::None;
                }
                self.replace(i, m);
                Release::Edited
            }
        }
    }

    pub fn double_click(&mut self, at: Pt, tol: f32) -> bool {
        let Some(i) = marks::top_hit(&self.marks, at, tol) else {
            return false;
        };
        self.selected = Some(i);
        self.marks
            .get(i)
            .is_some_and(|m| matches!(m.shape, Shape::Text(_)))
    }

    fn display(&self) -> Vec<Mark> {
        let mut out = self.marks.to_vec();
        match (&self.live, self.selected, &self.gesture) {
            (Some(m), Some(i), Some(Gesture::Move { .. } | Gesture::Grip { .. })) => {
                if let Some(slot) = out.get_mut(i) {
                    *slot = m.clone();
                }
            }
            (Some(m), _, Some(Gesture::Draw(_))) => out.push(m.clone()),
            _ => {}
        }
        out
    }

    fn redaction_image(&mut self, m: &Mark, mip: &Image) -> Option<(i32, i32, Image)> {
        let level = mip.width() as usize;
        if let Some(i) = self
            .cache
            .iter()
            .position(|c| c.level == level && c.mark == *m)
        {
            let c = self.cache.swap_remove(i);
            let out = (c.x, c.y, c.image.clone());
            self.cache.push(c);
            return Some(out);
        }
        let Shape::Redact(span, kind) = &m.shape else {
            return None;
        };
        let (kx, ky) = (
            mip.width() as f32 / self.frame.0.max(1.0),
            mip.height() as f32 / self.frame.1.max(1.0),
        );
        let area = Span::new(
            Pt::new(span.a.x * kx, span.a.y * ky),
            Pt::new(span.b.x * kx, span.b.y * ky),
        );
        let block = marks::strength(m.width, *span) * kx;
        let (x, y, w, h, buf) =
            marks::preview_redaction(mip.data(), mip.width(), mip.height(), area, *kind, block)?;
        let image = Image::from_premultiplied(w, h, buf)?;
        self.cache.push(Cached {
            mark: m.clone(),
            level,
            x,
            y,
            image: image.clone(),
        });
        Some((x, y, image))
    }

    pub fn paint(&mut self, cx: &mut PaintCx<'_, '_>, dest: PxRect, mip: &Image) {
        let vis = dest.intersect(&cx.painter.clip());
        let (fw, fh) = self.frame;
        if vis.is_empty() || fw <= 0.0 || fh <= 0.0 {
            return;
        }
        let shown = self.display();
        let (kx, ky) = (dest.w() as f32 / fw, dest.h() as f32 / fh);
        let map = Map {
            kx,
            ky,
            ox: (dest.x0 - vis.x0) as f32,
            oy: (dest.y0 - vis.y0) as f32,
        };
        let (mx, my) = (
            dest.w() as f32 / mip.width().max(1) as f32,
            dest.h() as f32 / mip.height().max(1) as f32,
        );
        let mut run: Vec<Mark> = Vec::new();
        let mut keep = Vec::new();
        for m in &shown {
            if !m.composes_with_pixels() {
                run.push(m.clone());
                continue;
            }
            self.flush(cx, &run, vis, map);
            run.clear();
            if let Shape::Highlight(s) = &m.shape {
                let n = s.normalized();
                let r = PxRect::new(
                    dest.x0 + px(n.a.x * kx, 1.0),
                    dest.y0 + px(n.a.y * ky, 1.0),
                    dest.x0 + px(n.b.x * kx, 1.0),
                    dest.y0 + px(n.b.y * ky, 1.0),
                );
                cx.painter.multiply(r, m.stroke);
            } else if let Some((x, y, image)) = self.redaction_image(m, mip) {
                let r = PxRect::new(
                    dest.x0 + px(x as f32 * mx, 1.0),
                    dest.y0 + px(y as f32 * my, 1.0),
                    dest.x0 + px((x + image.width() as i32) as f32 * mx, 1.0),
                    dest.y0 + px((y + image.height() as i32) as f32 * my, 1.0),
                );
                cx.painter.image_nearest(&image, r, None);
                keep.push(m.clone());
            }
        }
        self.flush(cx, &run, vis, map);
        let level = mip.width() as usize;
        self.cache
            .retain(|c| c.level == level && keep.contains(&c.mark));
        if self.editing {
            self.paint_chrome(cx, dest, (kx, ky));
        }
    }

    fn flush(&mut self, cx: &mut PaintCx<'_, '_>, run: &[Mark], vis: PxRect, map: Map) {
        if run.is_empty() {
            return;
        }
        let Some(mut pm) = tiny_skia::Pixmap::new(vis.w() as u32, vis.h() as u32) else {
            return;
        };
        marks::paint(&mut pm, run, map, cx.text);
        cx.painter.overlay(vis, pm.data());
    }

    fn paint_chrome(&mut self, cx: &mut PaintCx<'_, '_>, dest: PxRect, k: (f32, f32)) {
        let Some(m) = self
            .display()
            .get(self.selected.unwrap_or(usize::MAX))
            .cloned()
        else {
            return;
        };
        let c = &cx.theme.tokens.colors;
        let (focus, back) = (c.focused, c.background);
        let w = cx.line(cx.theme.metrics.border);
        let hs = px(cx.theme.metrics.sm, cx.scale).max(w * 2);
        let to = |p: Pt| (dest.x0 + px(p.x, k.0), dest.y0 + px(p.y, k.1));
        let b = m.bounds();
        let (a0, a1) = (to(b.a), to(b.b));
        let p = &mut *cx.painter;
        if !matches!(m.shape, Shape::Arrow(_) | Shape::Line(_)) {
            p.frame(
                PxRect::new(a0.0, a0.1, a1.0.max(a0.0 + 1), a1.1.max(a0.1 + 1)),
                w,
                focus,
            );
        }
        if self.tool == Tool::Select {
            for (_, at) in m.grips() {
                let (x, y) = to(at);
                super::image_view::paint_grip(p, x, y, hs, w, focus, back);
            }
        }
    }
}

pub enum Release {
    None,
    Edited,
    Text,
}
