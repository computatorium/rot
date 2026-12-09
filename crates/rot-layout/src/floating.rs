//! Floating-window placement, clamping and edge snapping.

use crate::geom::{Point, Rect};

/// Cascade step, logical px.
const CASCADE_STEP: f64 = 32.0;

/// Where a new floating window goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Position {
    /// Centred in the area.
    #[default]
    Center,
    /// Centred on the pointer, kept inside the area.
    UnderPointer,
    /// Offset diagonally from the top-left by the number of existing windows.
    Cascade,
    /// First spot (reading order) overlapping no existing window, else cascade.
    Smart,
}

/// Place a `size` window in `area` given the `existing` floating windows
/// there. `pointer` is used by [`Position::UnderPointer`] (centre if `None`).
/// The size is clamped to the area.
pub fn place(
    pos: Position,
    size: (f64, f64),
    area: Rect,
    existing: &[Rect],
    pointer: Option<Point>,
) -> Rect {
    let (w, h) = (
        size.0.clamp(1.0, area.w.max(1.0)),
        size.1.clamp(1.0, area.h.max(1.0)),
    );
    let centered = |c: Point| {
        let x = (c.x - w / 2.0).clamp(area.x, (area.right() - w).max(area.x));
        let y = (c.y - h / 2.0).clamp(area.y, (area.bottom() - h).max(area.y));
        Rect::new(x, y, w, h)
    };
    let cascade = || {
        let fit = |span: f64, len: f64| ((span - len) / CASCADE_STEP).floor().max(0.0) as usize + 1;
        let k = existing.len() % fit(area.w, w).min(fit(area.h, h));
        let off = k as f64 * CASCADE_STEP;
        Rect::new(area.x + off, area.y + off, w, h)
    };
    match pos {
        Position::Center => centered(area.center()),
        Position::UnderPointer => centered(pointer.unwrap_or(area.center())),
        Position::Cascade => cascade(),
        Position::Smart => {
            let mut xs: Vec<f64> = std::iter::once(area.x)
                .chain(existing.iter().map(Rect::right))
                .filter(|x| x + w <= area.right())
                .collect();
            let mut ys: Vec<f64> = std::iter::once(area.y)
                .chain(existing.iter().map(Rect::bottom))
                .filter(|y| y + h <= area.bottom())
                .collect();
            xs.sort_by(f64::total_cmp);
            ys.sort_by(f64::total_cmp);
            for &y in &ys {
                for &x in &xs {
                    let r = Rect::new(x, y, w, h);
                    if !existing.iter().any(|e| e.intersects(&r)) {
                        return r;
                    }
                }
            }
            cascade()
        }
    }
}

/// Move `r` so at least `min_visible` logical px of it (or all of it, if
/// smaller) overlap `area` on each axis. Size is unchanged.
pub fn clamp_visible(r: Rect, area: Rect, min_visible: f64) -> Rect {
    let axis = |pos: f64, len: f64, lo: f64, hi: f64| {
        let keep = min_visible.min(len).min(hi - lo).max(0.0);
        pos.clamp(lo + keep - len, (hi - keep).max(lo + keep - len))
    };
    Rect::new(
        axis(r.x, r.w, area.x, area.right()),
        axis(r.y, r.h, area.y, area.bottom()),
        r.w,
        r.h,
    )
}

/// Snap a moving floating rect to nearby edges: on each axis independently,
/// the rect's near or far edge jumps to the closest edge of any `targets`
/// rect (pass the output area and other windows) within `threshold`.
/// Moves only; never resizes.
pub fn snap_floating(r: Rect, targets: &[Rect], threshold: f64) -> Rect {
    let best = |lo: f64, hi: f64, edges: &mut dyn Iterator<Item = f64>| {
        let mut d: Option<f64> = None;
        for e in edges {
            for cand in [e - lo, e - hi] {
                if cand.abs() <= threshold && d.is_none_or(|b| cand.abs() < b.abs()) {
                    d = Some(cand);
                }
            }
        }
        d.unwrap_or(0.0)
    };
    let dx = best(
        r.x,
        r.right(),
        &mut targets.iter().flat_map(|t| [t.x, t.right()]),
    );
    let dy = best(
        r.y,
        r.bottom(),
        &mut targets.iter().flat_map(|t| [t.y, t.bottom()]),
    );
    r.offset(dx, dy)
}
