use rot_codec::Frame;
use rot_text::{Align, Canvas, PixelOrder, TextStyle, TextSystem, mul255};
use rot_theme::Rgba;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use super::{Mark, Pt, Redaction, Shape, Span, TextBox};

const BAND_PIXELS: usize = 1 << 22;
const HEAD_LENGTH: f32 = 4.0;
const HEAD_SPREAD: f32 = 0.45;
const BLUR_PASSES: usize = 3;
const REDACT_UNIT: f32 = 4.0;
const REDACT_FLOOR: f32 = 16.0;

#[derive(Clone, Copy, Debug)]
pub struct Map {
    pub kx: f32,
    pub ky: f32,
    pub ox: f32,
    pub oy: f32,
}

impl Map {
    const IDENTITY: Map = Map {
        kx: 1.0,
        ky: 1.0,
        ox: 0.0,
        oy: 0.0,
    };

    fn transform(self) -> Transform {
        Transform::from_row(self.kx, 0.0, 0.0, self.ky, self.ox, self.oy)
    }
}

fn skia_rect(s: Span) -> Option<Rect> {
    let n = s.normalized();
    Rect::from_ltrb(
        n.a.x,
        n.a.y,
        n.b.x.max(n.a.x + 0.01),
        n.b.y.max(n.a.y + 0.01),
    )
}

fn paint_of(c: rot_theme::Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

fn line_path(a: Pt, b: Pt) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(a.x, a.y);
    pb.line_to(b.x, b.y);
    pb.finish()
}

fn arrow_path(a: Pt, b: Pt, width: f32) -> Option<Path> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx.hypot(dy);
    let mut pb = PathBuilder::new();
    pb.move_to(a.x, a.y);
    pb.line_to(b.x, b.y);
    if len > f32::EPSILON {
        let head = (width * HEAD_LENGTH).min(len * 0.5).max(width);
        let (ux, uy) = (dx / len, dy / len);
        for side in [HEAD_SPREAD, -HEAD_SPREAD] {
            let (s, c) = side.sin_cos();
            let (rx, ry) = (ux * c - uy * s, ux * s + uy * c);
            pb.move_to(b.x, b.y);
            pb.line_to(b.x - rx * head, b.y - ry * head);
        }
    }
    pb.finish()
}

fn pen_path(points: &[Pt]) -> Option<Path> {
    let first = points.first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.x, first.y);
    if points.len() == 1 {
        pb.line_to(first.x, first.y);
        return pb.finish();
    }
    let at = |i: isize| -> Pt {
        let clamped = i.clamp(0, points.len() as isize - 1) as usize;
        points.get(clamped).copied().unwrap_or(*first)
    };
    for i in 0..points.len() as isize - 1 {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        pb.cubic_to(
            p1.x + (p2.x - p0.x) / 6.0,
            p1.y + (p2.y - p0.y) / 6.0,
            p2.x - (p3.x - p1.x) / 6.0,
            p2.y - (p3.y - p1.y) / 6.0,
            p2.x,
            p2.y,
        );
    }
    pb.finish()
}

fn stroke_of(width: f32) -> Stroke {
    Stroke {
        width: width.max(0.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn draw_text(pm: &mut Pixmap, t: &TextBox, mark: &Mark, map: Map, ts: &mut TextSystem) {
    let n = t.area.normalized();
    let style = TextStyle {
        families: if t.font.is_empty() {
            Vec::new()
        } else {
            vec![t.font.clone()]
        },
        size: mark.width,
        weight: 400.0,
        italic: false,
        monospace: false,
        tabular_numerals: false,
        ligatures: true,
        line_height: 1.2,
        align: Align::Start,
        features: Vec::new(),
        variations: Vec::new(),
    };
    let layout = ts.layout(&t.text, &style, Some(n.width() * map.kx), map.kx);
    let (w, h) = (pm.width(), pm.height());
    let mut canvas = Canvas::new(pm.data_mut(), w, h, PixelOrder::Rgba);
    let (fx, fy) = (n.a.x * map.kx + map.ox, n.a.y * map.ky + map.oy);
    let (cx0, cy0) = (fx.floor() as i32, fy.floor() as i32);
    let (cx1, cy1) = (
        (n.b.x * map.kx + map.ox).ceil() as i32,
        (n.b.y * map.ky + map.oy).ceil() as i32,
    );
    let c = canvas.clip;
    canvas.clip = (c.0.max(cx0), c.1.max(cy0), c.2.min(cx1), c.3.min(cy1));
    ts.draw(
        &layout,
        &mut canvas,
        (n.a.x * map.kx + map.ox, n.a.y * map.ky + map.oy),
        mark.stroke,
    );
}

fn draw_mark(pm: &mut Pixmap, mark: &Mark, map: Map, ts: &mut TextSystem) {
    let tf = map.transform();
    let stroke = stroke_of(mark.width);
    let line = |pm: &mut Pixmap, path: Option<Path>| {
        if let Some(path) = path {
            pm.stroke_path(&path, &paint_of(mark.stroke), &stroke, tf, None);
        }
    };
    match &mark.shape {
        Shape::Line(s) => line(pm, line_path(s.a, s.b)),
        Shape::Arrow(s) => line(pm, arrow_path(s.a, s.b, mark.width)),
        Shape::Pen(points) => line(pm, pen_path(points)),
        Shape::Rect(s) | Shape::Ellipse(s) => {
            let Some(r) = skia_rect(*s) else { return };
            let path = if matches!(mark.shape, Shape::Rect(_)) {
                Some(PathBuilder::from_rect(r))
            } else {
                PathBuilder::from_oval(r)
            };
            let Some(path) = path else { return };
            if let Some(fill) = mark.fill {
                pm.fill_path(&path, &paint_of(fill), FillRule::Winding, tf, None);
            }
            if mark.width > 0.0 {
                pm.stroke_path(&path, &paint_of(mark.stroke), &stroke, tf, None);
            }
        }
        Shape::Redact(s, Redaction::Solid) => {
            let n = s.normalized();
            let (x0, y0) = (n.a.x.floor(), n.a.y.floor());
            if let Some(r) = Rect::from_ltrb(
                x0,
                y0,
                n.b.x.ceil().max(x0 + 1.0),
                n.b.y.ceil().max(y0 + 1.0),
            ) {
                let mut p = paint_of(Rgba {
                    a: 255,
                    ..mark.stroke
                });
                p.anti_alias = false;
                pm.fill_path(&PathBuilder::from_rect(r), &p, FillRule::Winding, tf, None);
            }
        }
        Shape::Text(t) => draw_text(pm, t, mark, map, ts),
        Shape::Redact(..) | Shape::Highlight(_) => {}
    }
}

pub fn paint(pm: &mut Pixmap, marks: &[Mark], map: Map, ts: &mut TextSystem) {
    for m in marks {
        draw_mark(pm, m, map, ts);
    }
}

struct Region {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn region_of(area: Span, fw: u32, fh: u32) -> Option<Region> {
    let n = area.normalized();
    let x0 = n.a.x.floor().clamp(0.0, fw as f32) as usize;
    let y0 = n.a.y.floor().clamp(0.0, fh as f32) as usize;
    let x1 = n.b.x.ceil().clamp(0.0, fw as f32) as usize;
    let y1 = n.b.y.ceil().clamp(0.0, fh as f32) as usize;
    (x1 > x0 && y1 > y0).then(|| Region {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

fn extract(data: &[u8], fw: usize, r: &Region) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.w * r.h * 4);
    for row in data.chunks_exact(fw * 4).skip(r.y).take(r.h) {
        if let Some(line) = row.get(r.x * 4..(r.x + r.w) * 4) {
            out.extend_from_slice(line);
        }
    }
    out
}

fn insert(data: &mut [u8], fw: usize, r: &Region, buf: &[u8]) {
    for (row, src) in data
        .chunks_exact_mut(fw * 4)
        .skip(r.y)
        .take(r.h)
        .zip(buf.chunks_exact(r.w * 4))
    {
        if let Some(line) = row.get_mut(r.x * 4..(r.x + r.w) * 4) {
            line.copy_from_slice(src);
        }
    }
}

fn pixelate(buf: &mut [u8], w: usize, h: usize, block: usize) {
    let block = block.max(1);
    for by in (0..h).step_by(block) {
        for bx in (0..w).step_by(block) {
            let (ex, ey) = ((bx + block).min(w), (by + block).min(h));
            let mut sum = [0u64; 4];
            for y in by..ey {
                for x in bx..ex {
                    if let Some(p) = buf.get((y * w + x) * 4..(y * w + x) * 4 + 4) {
                        for (s, c) in sum.iter_mut().zip(p) {
                            *s += u64::from(*c);
                        }
                    }
                }
            }
            let n = ((ex - bx) * (ey - by)) as u64;
            let avg = sum.map(|s| ((s + n / 2) / n.max(1)) as u8);
            for y in by..ey {
                for x in bx..ex {
                    if let Some(p) = buf.get_mut((y * w + x) * 4..(y * w + x) * 4 + 4) {
                        p.copy_from_slice(&avg);
                    }
                }
            }
        }
    }
}

pub fn strength(size: f32, area: Span) -> f32 {
    let n = area.normalized();
    (size * REDACT_UNIT)
        .max(REDACT_FLOOR)
        .max(n.width().min(n.height()) / 2.0)
}

fn redact_buf(buf: &mut [u8], w: usize, h: usize, kind: Redaction, block: f32) {
    let block = block.max(1.0) as usize;
    match kind {
        Redaction::Pixelate => pixelate(buf, w, h, block),
        Redaction::Blur => rot_codec::box_blur(buf, w, h, block, BLUR_PASSES),
        Redaction::Solid => {}
    }
}

pub fn preview_redaction(
    data: &[u8],
    w: u32,
    h: u32,
    area: Span,
    kind: Redaction,
    block: f32,
) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    let r = region_of(area, w, h)?;
    let mut buf = extract(data, w as usize, &r);
    redact_buf(&mut buf, r.w, r.h, kind, block);
    Some((r.x as i32, r.y as i32, r.w as u32, r.h as u32, buf))
}

fn pixel_op(frame: &mut Frame, m: &Mark) {
    let fw = frame.w as usize;
    let (area, kind) = match &m.shape {
        Shape::Redact(area, kind) => (*area, Some(*kind)),
        Shape::Highlight(area) => (*area, None),
        _ => return,
    };
    let Some(r) = region_of(area, frame.w, frame.h) else {
        return;
    };
    let mut buf = extract(&frame.rgba, fw, &r);
    match kind {
        Some(Redaction::Solid) => {
            for p in buf.as_chunks_mut::<4>().0 {
                *p = [m.stroke.r, m.stroke.g, m.stroke.b, 255];
            }
        }
        Some(kind) => redact_buf(&mut buf, r.w, r.h, kind, strength(m.width, area)),
        None => {
            let a = u32::from(m.stroke.a);
            for p in buf.as_chunks_mut::<4>().0 {
                for (v, c) in p.iter_mut().zip([m.stroke.r, m.stroke.g, m.stroke.b]) {
                    let d = u32::from(*v);
                    *v = (mul255(d, 255 - a) + mul255(mul255(d, u32::from(c)), a)) as u8;
                }
            }
        }
    }
    insert(&mut frame.rgba, fw, &r, &buf);
}

fn composite(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        let a = u32::from(s[3]);
        if a == 0 {
            continue;
        }
        let inv = 255 - a;
        let da = u32::from(d[3]);
        if da == 255 {
            for (dc, sc) in d.iter_mut().zip(s).take(3) {
                *dc = (u32::from(*sc) + mul255(u32::from(*dc), inv)) as u8;
            }
        } else {
            let out_a = a + mul255(da, inv);
            for (dc, sc) in d.iter_mut().zip(s).take(3) {
                let under = mul255(mul255(u32::from(*dc), da), inv);
                *dc = (((u32::from(*sc) + under) * 255 + out_a / 2) / out_a.max(1)).min(255) as u8;
            }
            d[3] = out_a as u8;
        }
    }
}

fn reach(m: &Mark) -> f32 {
    match &m.shape {
        Shape::Text(_) => 1.0,
        _ => m.width * HEAD_LENGTH + 2.0,
    }
}

fn draw_run(frame: &mut Frame, run: &[&Mark], ts: &mut TextSystem) {
    if run.is_empty() {
        return;
    }
    let (w, h) = (frame.w as usize, frame.h as usize);
    let rows = (BAND_PIXELS / w.max(1)).clamp(16, h.max(16));
    let mut y0 = 0usize;
    while y0 < h {
        let bh = rows.min(h - y0);
        let (top, bottom) = (y0 as f32, (y0 + bh) as f32);
        let mut band: Option<Pixmap> = None;
        for m in run {
            let b = m.bounds();
            let r = reach(m);
            if b.b.y + r < top || b.a.y - r > bottom {
                continue;
            }
            if band.is_none() {
                band = Pixmap::new(frame.w, bh as u32);
            }
            if let Some(pm) = band.as_mut() {
                let map = Map {
                    oy: -top,
                    ..Map::IDENTITY
                };
                draw_mark(pm, m, map, ts);
            }
        }
        if let Some(pm) = band
            && let Some(dst) = frame.rgba.get_mut(y0 * w * 4..(y0 + bh) * w * 4)
        {
            composite(dst, pm.data());
        }
        y0 += bh;
    }
}

pub fn flatten(frame: &mut Frame, marks: &[Mark]) {
    if marks.is_empty() {
        return;
    }
    let mut ts = TextSystem::new();
    let mut run: Vec<&Mark> = Vec::new();
    for m in marks {
        if m.composes_with_pixels() || matches!(m.shape, Shape::Redact(..)) {
            draw_run(frame, &run, &mut ts);
            run.clear();
            pixel_op(frame, m);
        } else {
            run.push(m);
        }
    }
    draw_run(frame, &run, &mut ts);
}
