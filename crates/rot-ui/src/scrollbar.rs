use crate::geom::PxRect;
use crate::paint::Painter;
use crate::theme::{Edge, Look};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub pos: i32,
    pub len: i32,
}

pub fn thumb(track: i32, viewport: f32, content: f32, offset: f32, min_len: i32) -> Option<Thumb> {
    if track <= 0 || content <= viewport + 0.5 || viewport <= 0.0 {
        return None;
    }
    let len = (crate::geom::px(track as f32 * viewport / content, 1.0))
        .max(min_len.min(track))
        .min(track);
    let max_off = content - viewport;
    let free = track - len;
    let pos = crate::geom::px((offset / max_off).clamp(0.0, 1.0) * free as f32, 1.0);
    Some(Thumb {
        pos: pos.clamp(0, free),
        len,
    })
}

pub fn offset_at(track: i32, thumb_len: i32, pos: i32, max_offset: f32) -> f32 {
    let free = track - thumb_len;
    if free <= 0 {
        return 0.0;
    }
    (pos.clamp(0, free) as f32 / free as f32) * max_offset
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Before,
    Thumb,
    After,
}

pub fn part(t: Thumb, at: i32) -> Part {
    if at < t.pos {
        Part::Before
    } else if at >= t.pos + t.len {
        Part::After
    } else {
        Part::Thumb
    }
}

pub fn page_to(offset: f32, viewport: f32, line: f32, max_offset: f32, p: Part) -> f32 {
    let page = (viewport - line).max(line);
    let o = match p {
        Part::Before => offset - page,
        Part::After => offset + page,
        Part::Thumb => offset,
    };
    o.clamp(0.0, max_offset)
}

pub fn paint(
    painter: &mut Painter<'_>,
    look: &Look,
    bevel_w: i32,
    track: PxRect,
    thumb: PxRect,
    dragging: bool,
) {
    if !look.overlay
        && let Some(bg) = look.bg
    {
        painter.fill(track, bg);
    }
    let c = if dragging {
        look.bg_pressed
    } else {
        look.bg_hover
    };
    if let Some(c) = c {
        painter.fill(thumb, c);
    }
    match look.edge {
        Edge::Raised => painter.bevel(thumb, bevel_w, true, look.bevel_light, look.bevel_dark),
        Edge::Sunken => painter.bevel(thumb, bevel_w, false, look.bevel_light, look.bevel_dark),
        Edge::Border => painter.frame(thumb, bevel_w, look.border),
        Edge::Flat => {}
    }
}

pub fn vertical_rects(strip: PxRect, t: Thumb) -> PxRect {
    PxRect::new(
        strip.x0,
        strip.y0 + t.pos,
        strip.x1,
        strip.y0 + t.pos + t.len,
    )
}

pub fn horizontal_rects(strip: PxRect, t: Thumb) -> PxRect {
    PxRect::new(
        strip.x0 + t.pos,
        strip.y0,
        strip.x0 + t.pos + t.len,
        strip.y1,
    )
}
