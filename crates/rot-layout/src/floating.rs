use crate::geom::{Point, Rect};

const CASCADE_STEP: f64 = 32.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Position {
    #[default]
    Center,

    UnderPointer,

    Cascade,

    Smart,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Snap {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    Full,
}

impl Snap {
    pub const NAMES: &'static [&'static str] = &[
        "left",
        "right",
        "top",
        "bottom",
        "top_left",
        "top_right",
        "bottom_left",
        "bottom_right",
        "center",
        "full",
    ];

    pub fn parse(s: &str) -> Option<Snap> {
        Some(match s {
            "left" => Snap::Left,
            "right" => Snap::Right,
            "top" => Snap::Top,
            "bottom" => Snap::Bottom,
            "top_left" => Snap::TopLeft,
            "top_right" => Snap::TopRight,
            "bottom_left" => Snap::BottomLeft,
            "bottom_right" => Snap::BottomRight,
            "center" => Snap::Center,
            "full" => Snap::Full,
            _ => return None,
        })
    }

    pub fn rect(self, area: Rect) -> Rect {
        let (hw, hh) = (area.w / 2.0, area.h / 2.0);
        let (mx, my) = (area.x + hw, area.y + hh);
        match self {
            Snap::Left => Rect::new(area.x, area.y, hw, area.h),
            Snap::Right => Rect::new(mx, area.y, hw, area.h),
            Snap::Top => Rect::new(area.x, area.y, area.w, hh),
            Snap::Bottom => Rect::new(area.x, my, area.w, hh),
            Snap::TopLeft => Rect::new(area.x, area.y, hw, hh),
            Snap::TopRight => Rect::new(mx, area.y, hw, hh),
            Snap::BottomLeft => Rect::new(area.x, my, hw, hh),
            Snap::BottomRight => Rect::new(mx, my, hw, hh),
            Snap::Center => Rect::new(area.x + area.w / 4.0, area.y + area.h / 4.0, hw, hh),
            Snap::Full => area,
        }
    }

    pub fn at_edge(p: Point, area: Rect, reach: f64) -> Option<Snap> {
        let left = p.x <= area.x + reach;
        let right = p.x >= area.right() - reach;
        let top = p.y <= area.y + reach;
        let bottom = p.y >= area.bottom() - reach;
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(Snap::TopLeft),
            (true, _, _, true) => Some(Snap::BottomLeft),
            (_, true, true, _) => Some(Snap::TopRight),
            (_, true, _, true) => Some(Snap::BottomRight),
            (true, ..) => Some(Snap::Left),
            (_, true, ..) => Some(Snap::Right),
            (_, _, true, _) => Some(Snap::Full),
            _ => None,
        }
    }
}
