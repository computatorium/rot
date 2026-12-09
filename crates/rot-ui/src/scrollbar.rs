//! Scrollbar maths and drawing, shared by scroll areas ([`crate::Ui`]),
//! [`crate::List`] and the standalone [`crate::ScrollBar`] widget.
//!
//! Everything works in whole physical pixels along the bar's axis: the
//! track length, thumb length and thumb position are integers, so the thumb
//! always sits on exact pixels and the maths is testable without painting.
//! Look (classic track + bevelled thumb, or the overlay variant with only a
//! thumb) comes from `Theme::scrollbar`.

use crate::geom::PxRect;
use crate::paint::Painter;
use crate::theme::{Edge, Look};

/// Thumb placement along the track, in physical pixels from the track's
/// start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub pos: i32,
    pub len: i32,
}

/// Thumb for a view of `viewport` out of `content` (same unit) scrolled to
/// `offset`, on a track of `track` px. `None` when everything fits. The
/// thumb is proportional to the visible part but never shorter than
/// `min_len` (or the track).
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

/// Scroll offset for a thumb whose start is at `pos` (dragging).
pub fn offset_at(track: i32, thumb_len: i32, pos: i32, max_offset: f32) -> f32 {
    let free = track - thumb_len;
    if free <= 0 {
        return 0.0;
    }
    (pos.clamp(0, free) as f32 / free as f32) * max_offset
}

/// Where a point on the track is relative to the thumb.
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

/// Offset after a click on the track outside the thumb: one page toward the
/// click (a page keeps one line of overlap).
pub fn page_to(offset: f32, viewport: f32, line: f32, max_offset: f32, p: Part) -> f32 {
    let page = (viewport - line).max(line);
    let o = match p {
        Part::Before => offset - page,
        Part::After => offset + page,
        Part::Thumb => offset,
    };
    o.clamp(0.0, max_offset)
}

/// Draw one bar: `track` is the whole strip, `thumb` the thumb rectangle
/// (both physical). `dragging` uses the pressed colour.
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

/// A vertical strip's rectangles for a thumb.
pub fn vertical_rects(strip: PxRect, t: Thumb) -> PxRect {
    PxRect::new(
        strip.x0,
        strip.y0 + t.pos,
        strip.x1,
        strip.y0 + t.pos + t.len,
    )
}

/// A horizontal strip's thumb rectangle.
pub fn horizontal_rects(strip: PxRect, t: Thumb) -> PxRect {
    PxRect::new(
        strip.x0 + t.pos,
        strip.y0,
        strip.x0 + t.pos + t.len,
        strip.y1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_thumb_when_everything_fits() {
        assert_eq!(thumb(100, 100.0, 100.0, 0.0, 10), None);
        assert_eq!(thumb(100, 100.0, 100.4, 0.0, 10), None);
        assert_eq!(thumb(0, 10.0, 100.0, 0.0, 10), None);
    }

    #[test]
    fn thumb_length_is_proportional_and_has_a_minimum() {
        // Half visible: half the track.
        assert_eq!(thumb(200, 100.0, 200.0, 0.0, 14).unwrap().len, 100);
        // 1/100 visible: clamped up to the minimum.
        assert_eq!(thumb(200, 10.0, 1000.0, 0.0, 14).unwrap().len, 14);
        // A minimum larger than the track is the track.
        assert_eq!(thumb(10, 10.0, 1000.0, 0.0, 14).unwrap().len, 10);
    }

    #[test]
    fn thumb_position_spans_the_free_track() {
        let t0 = thumb(200, 100.0, 400.0, 0.0, 14).unwrap();
        assert_eq!((t0.pos, t0.len), (0, 50));
        let end = thumb(200, 100.0, 400.0, 300.0, 14).unwrap();
        assert_eq!(end.pos, 150, "last offset puts the thumb at the end");
        let mid = thumb(200, 100.0, 400.0, 150.0, 14).unwrap();
        assert_eq!(mid.pos, 75);
        // Out-of-range offsets clamp.
        assert_eq!(thumb(200, 100.0, 400.0, -9.0, 14).unwrap().pos, 0);
        assert_eq!(thumb(200, 100.0, 400.0, 999.0, 14).unwrap().pos, 150);
    }

    #[test]
    fn dragging_inverts_the_position_maths() {
        assert_eq!(offset_at(200, 50, 0, 300.0), 0.0);
        assert_eq!(offset_at(200, 50, 150, 300.0), 300.0);
        assert_eq!(offset_at(200, 50, 75, 300.0), 150.0);
        assert_eq!(offset_at(200, 50, 400, 300.0), 300.0, "past the end clamps");
        assert_eq!(offset_at(50, 50, 10, 300.0), 0.0);
        // Round trip through every offset step stays within one pixel.
        for off in (0..=300).step_by(7) {
            let t = thumb(200, 100.0, 400.0, off as f32, 14).unwrap();
            let back = offset_at(200, t.len, t.pos, 300.0);
            assert!(
                (back - off as f32).abs() <= 300.0 / 150.0,
                "{off} -> {back}"
            );
        }
    }

    #[test]
    fn click_to_page_moves_one_page_toward_the_click() {
        let t = Thumb { pos: 50, len: 40 };
        assert_eq!(part(t, 10), Part::Before);
        assert_eq!(part(t, 50), Part::Thumb);
        assert_eq!(part(t, 89), Part::Thumb);
        assert_eq!(part(t, 90), Part::After);
        assert_eq!(page_to(100.0, 100.0, 20.0, 300.0, Part::After), 180.0);
        assert_eq!(page_to(100.0, 100.0, 20.0, 300.0, Part::Before), 20.0);
        assert_eq!(page_to(10.0, 100.0, 20.0, 300.0, Part::Before), 0.0);
        assert_eq!(page_to(290.0, 100.0, 20.0, 300.0, Part::After), 300.0);
        assert_eq!(page_to(100.0, 100.0, 20.0, 300.0, Part::Thumb), 100.0);
    }
}
