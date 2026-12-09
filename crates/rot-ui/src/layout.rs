//! Layout description and the pure flex/grid algorithms.
//!
//! One pass: children are measured bottom-up (intrinsic size, given the
//! width available to a column), then arranged top-down. No constraint
//! iteration. Everything here is logical pixels on edges (see
//! [`crate::geom`]); positions are accumulated so neighbouring edges are
//! bit-identical and snap to one physical pixel.

use crate::geom::Bounds;
use crate::theme::Metrics;

/// A spacing value: a step of the theme's density scale, or explicit
/// logical pixels. Steps follow `appearance.density` live.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Space {
    #[default]
    None,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
    Px(f32),
}

impl Space {
    pub fn resolve(self, m: &Metrics) -> f32 {
        match self {
            Space::None => 0.0,
            Space::Xs => m.xs,
            Space::Sm => m.sm,
            Space::Md => m.md,
            Space::Lg => m.lg,
            Space::Xl => m.xl,
            Space::Xxl => m.xxl,
            Space::Px(v) => v,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    Row,
    #[default]
    Column,
}

/// Cross-axis alignment of children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
}

/// Main-axis distribution of leftover space (when nothing grows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// A preferred size along one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    /// The content's intrinsic size.
    #[default]
    Auto,
    /// Fixed logical pixels.
    Px(f32),
}

/// How a node arranges its children.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Arrange {
    /// Flexbox-like line in one direction.
    #[default]
    Flex,
    /// Equal-width columns; rows as tall as their tallest cell.
    Grid { columns: u16 },
    /// Like `Flex` (column), with a vertical scroll offset and clipping.
    Scroll,
    /// Every child gets the inner bounds, placed at its measured size by
    /// its own [`Layout::anchor`] (`Stretch` fills that axis). Later
    /// children paint above earlier ones and are hit first: controls over
    /// a video, badges over an image.
    Overlay,
}

/// Per-node layout properties. Builder methods keep call sites short:
/// `Layout::column().gap(Space::Sm).pad(Space::Md)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub arrange: Arrange,
    pub direction: Direction,
    pub gap: Space,
    pub pad_x: Space,
    pub pad_y: Space,
    pub align: Align,
    /// Overrides the parent's `align` for this node.
    pub align_self: Option<Align>,
    /// Where this node sits inside an [`Arrange::Overlay`] parent
    /// (horizontal, vertical).
    pub anchor: OverlayAnchor,
    pub justify: Justify,
    pub grow: f32,
    pub shrink: f32,
    pub width: Size,
    pub height: Size,
    pub min_w: f32,
    pub max_w: f32,
    pub min_h: f32,
    pub max_h: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            arrange: Arrange::Flex,
            direction: Direction::Column,
            gap: Space::None,
            pad_x: Space::None,
            pad_y: Space::None,
            align: Align::Stretch,
            align_self: None,
            anchor: (Align::Stretch, Align::Stretch),
            justify: Justify::Start,
            grow: 0.0,
            shrink: 1.0,
            width: Size::Auto,
            height: Size::Auto,
            min_w: 0.0,
            max_w: f32::INFINITY,
            min_h: 0.0,
            max_h: f32::INFINITY,
        }
    }
}

impl Layout {
    pub fn row() -> Layout {
        Layout {
            direction: Direction::Row,
            align: Align::Center,
            ..Layout::default()
        }
    }
    pub fn column() -> Layout {
        Layout::default()
    }
    pub fn grid(columns: u16) -> Layout {
        Layout {
            arrange: Arrange::Grid {
                columns: columns.max(1),
            },
            ..Layout::default()
        }
    }
    /// Children stacked on top of each other (see [`Arrange::Overlay`]).
    pub fn overlay() -> Layout {
        Layout {
            arrange: Arrange::Overlay,
            ..Layout::default()
        }
    }
    /// A child of an overlay, placed at its measured size by this
    /// child-side anchor (`Stretch` fills that axis). Rows mirror `Start`
    /// and `End` horizontally for right-to-left.
    pub fn anchor(x: Align, y: Align) -> Layout {
        Layout {
            anchor: (x, y),
            ..Layout::default()
        }
    }
    /// Vertical scroll area.
    pub fn scroll() -> Layout {
        Layout {
            arrange: Arrange::Scroll,
            grow: 1.0,
            ..Layout::default()
        }
    }
    pub fn gap(mut self, g: Space) -> Layout {
        self.gap = g;
        self
    }
    pub fn pad(mut self, p: Space) -> Layout {
        self.pad_x = p;
        self.pad_y = p;
        self
    }
    pub fn pad_xy(mut self, x: Space, y: Space) -> Layout {
        self.pad_x = x;
        self.pad_y = y;
        self
    }
    pub fn align(mut self, a: Align) -> Layout {
        self.align = a;
        self
    }
    pub fn align_self(mut self, a: Align) -> Layout {
        self.align_self = Some(a);
        self
    }
    pub fn justify(mut self, j: Justify) -> Layout {
        self.justify = j;
        self
    }
    pub fn grow(mut self, g: f32) -> Layout {
        self.grow = g;
        self
    }
    pub fn shrink(mut self, s: f32) -> Layout {
        self.shrink = s;
        self
    }
    pub fn width(mut self, w: f32) -> Layout {
        self.width = Size::Px(w);
        self
    }
    pub fn height(mut self, h: f32) -> Layout {
        self.height = Size::Px(h);
        self
    }
    pub fn min_w(mut self, w: f32) -> Layout {
        self.min_w = w;
        self
    }
    pub fn max_w(mut self, w: f32) -> Layout {
        self.max_w = w;
        self
    }
    pub fn min_h(mut self, h: f32) -> Layout {
        self.min_h = h;
        self
    }
    pub fn max_h(mut self, h: f32) -> Layout {
        self.max_h = h;
        self
    }

    /// Apply fixed size and min/max to a measured size.
    pub fn constrain(&self, w: f32, h: f32) -> (f32, f32) {
        let w = match self.width {
            Size::Px(v) => v,
            Size::Auto => w,
        };
        let h = match self.height {
            Size::Px(v) => v,
            Size::Auto => h,
        };
        (
            w.min(self.max_w).max(self.min_w),
            h.min(self.max_h).max(self.min_h),
        )
    }
}

/// One child as the flex algorithm sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexItem {
    /// Measured (or fixed) size along the main axis.
    pub main: f32,
    /// Measured size along the cross axis.
    pub cross: f32,
    pub grow: f32,
    pub shrink: f32,
    pub min_main: f32,
    pub max_main: f32,
    pub align: Align,
}

/// Place `items` along `dir` inside `inner`. Returns one box per item.
/// `rtl` mirrors rows (columns are unaffected).
pub fn flex(
    dir: Direction,
    items: &[FlexItem],
    inner: Bounds,
    gap: f32,
    justify: Justify,
    rtl: bool,
) -> Vec<Bounds> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let (m0, m1, c0, c1) = match dir {
        Direction::Row => (inner.x0, inner.x1, inner.y0, inner.y1),
        Direction::Column => (inner.y0, inner.y1, inner.x0, inner.x1),
    };
    let avail = (m1 - m0).max(0.0);
    let gaps = gap * (n - 1) as f32;
    let mut sizes: Vec<f32> = items.iter().map(|i| i.main).collect();
    let used: f32 = sizes.iter().sum::<f32>() + gaps;
    let free = avail - used;
    let mut filled = false;
    if free > 0.0 {
        let total_grow: f32 = items.iter().map(|i| i.grow).sum();
        if total_grow > 0.0 {
            let mut clamped = false;
            for (s, it) in sizes.iter_mut().zip(items) {
                let want = *s + free * it.grow / total_grow;
                *s = want.min(it.max_main);
                clamped |= *s < want;
            }
            filled = !clamped;
        }
    } else if free < 0.0 {
        let total: f32 = items.iter().map(|i| i.shrink * i.main).sum();
        if total > 0.0 {
            for (s, it) in sizes.iter_mut().zip(items) {
                *s = (*s + free * it.shrink * it.main / total).max(it.min_main);
            }
        }
    }
    let leftover = (avail - sizes.iter().sum::<f32>() - gaps).max(0.0);
    let (mut pos, between) = if filled {
        (m0, gap)
    } else {
        match justify {
            Justify::Start => (m0, gap),
            Justify::Center => (m0 + leftover / 2.0, gap),
            Justify::End => (m0 + leftover, gap),
            Justify::SpaceBetween if n > 1 => (m0, gap + leftover / (n - 1) as f32),
            Justify::SpaceBetween => (m0, gap),
        }
    };
    let mut out = Vec::with_capacity(n);
    for (i, (s, it)) in sizes.iter().zip(items).enumerate() {
        let a = pos;
        pos += s;
        // The last growing item ends exactly on the container edge.
        let b = if filled && i == n - 1 { m1 } else { pos };
        pos = b + between;
        let cross_len = (c1 - c0).max(0.0);
        let cs = it.cross.min(cross_len);
        let (ca, cb) = match it.align {
            Align::Stretch => (c0, c1),
            Align::Start => (c0, c0 + cs),
            Align::End => (c1 - cs, c1),
            Align::Center => {
                let a = c0 + ((cross_len - cs) / 2.0).floor();
                (a, a + cs)
            }
        };
        out.push(match dir {
            Direction::Row => Bounds::new(a, ca, b, cb),
            Direction::Column => Bounds::new(ca, a, cb, b),
        });
    }
    if rtl && dir == Direction::Row {
        let s = inner.x0 + inner.x1;
        for r in &mut out {
            *r = Bounds::new(s - r.x1, r.y0, s - r.x0, r.y1);
        }
    }
    out
}

/// Where a child sits inside an overlay: horizontal, vertical.
pub type OverlayAnchor = (Align, Align);

/// Place overlay children: each is `(anchor, measured size)`; every one is
/// positioned inside `inner` on its own. `rtl` mirrors `Start`/`End`
/// horizontally.
pub fn overlay(items: &[(OverlayAnchor, (f32, f32))], inner: Bounds, rtl: bool) -> Vec<Bounds> {
    let axis = |a: Align, lo: f32, hi: f32, size: f32| -> (f32, f32) {
        let len = (hi - lo).max(0.0);
        let s = size.min(len);
        match a {
            Align::Stretch => (lo, hi),
            Align::Start => (lo, lo + s),
            Align::End => (hi - s, hi),
            Align::Center => {
                let a = lo + ((len - s) / 2.0).floor();
                (a, a + s)
            }
        }
    };
    items
        .iter()
        .map(|((ax, ay), (w, h))| {
            let ax = match (rtl, ax) {
                (true, Align::Start) => Align::End,
                (true, Align::End) => Align::Start,
                (_, a) => *a,
            };
            let (x0, x1) = axis(ax, inner.x0, inner.x1, *w);
            let (y0, y1) = axis(*ay, inner.y0, inner.y1, *h);
            Bounds::new(x0, y0, x1, y1)
        })
        .collect()
}

/// Equal-width grid. `heights` are the measured cell heights in order.
pub fn grid(columns: usize, heights: &[f32], inner: Bounds, gap: f32, rtl: bool) -> Vec<Bounds> {
    let cols = columns.max(1);
    let w = ((inner.w() - gap * (cols - 1) as f32) / cols as f32).max(0.0);
    let col_edges: Vec<(f32, f32)> = (0..cols)
        .map(|c| {
            let x0 = inner.x0 + c as f32 * (w + gap);
            let x1 = if c == cols - 1 { inner.x1 } else { x0 + w };
            if rtl {
                let s = inner.x0 + inner.x1;
                (s - x1, s - x0)
            } else {
                (x0, x1)
            }
        })
        .collect();
    let mut out = Vec::with_capacity(heights.len());
    let mut y = inner.y0;
    for row in heights.chunks(cols) {
        let h = row.iter().copied().fold(0.0, f32::max);
        let y1 = y + h;
        for (c, _) in row.iter().enumerate() {
            out.push(Bounds::new(col_edges[c].0, y, col_edges[c].1, y1));
        }
        y = y1 + gap;
    }
    out
}

/// Intrinsic size of a flex line from its children's sizes.
pub fn flex_content(dir: Direction, sizes: &[(f32, f32)], gap: f32) -> (f32, f32) {
    let gaps = gap * sizes.len().saturating_sub(1) as f32;
    match dir {
        Direction::Row => (
            sizes.iter().map(|s| s.0).sum::<f32>() + gaps,
            sizes.iter().map(|s| s.1).fold(0.0, f32::max),
        ),
        Direction::Column => (
            sizes.iter().map(|s| s.0).fold(0.0, f32::max),
            sizes.iter().map(|s| s.1).sum::<f32>() + gaps,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::snap;

    fn item(main: f32, grow: f32) -> FlexItem {
        FlexItem {
            main,
            cross: 10.0,
            grow,
            shrink: 1.0,
            min_main: 0.0,
            max_main: f32::INFINITY,
            align: Align::Stretch,
        }
    }

    #[test]
    fn grow_fills_exactly_and_edges_are_shared() {
        let inner = Bounds::new(3.3, 0.0, 403.7, 20.0);
        let items = [item(50.0, 1.0), item(30.0, 0.0), item(10.0, 2.0)];
        let r = flex(Direction::Row, &items, inner, 0.0, Justify::Start, false);
        assert_eq!(r[0].x0, inner.x0);
        assert_eq!(r[0].x1, r[1].x0);
        assert_eq!(r[1].x1, r[2].x0);
        assert_eq!(r[2].x1, inner.x1);
        assert!((r[1].w() - 30.0).abs() < 1e-4);
        // Leftover split 1:2.
        let extra0 = r[0].w() - 50.0;
        let extra2 = r[2].w() - 10.0;
        assert!((extra2 - 2.0 * extra0).abs() < 1e-3);
        for s in [1.0, 1.25, 1.5, 2.0, 2.5] {
            let p: Vec<_> = r.iter().map(|b| snap(*b, s)).collect();
            assert_eq!(p[0].x1, p[1].x0);
            assert_eq!(p[1].x1, p[2].x0);
            assert_eq!(p.iter().map(|q| q.w()).sum::<i32>(), snap(inner, s).w());
        }
    }

    #[test]
    fn gaps_justify_and_alignment() {
        let inner = Bounds::new(0.0, 0.0, 100.0, 40.0);
        let mut a = item(20.0, 0.0);
        a.align = Align::Center;
        let mut b = item(20.0, 0.0);
        b.align = Align::End;
        let r = flex(Direction::Row, &[a, b], inner, 10.0, Justify::End, false);
        assert_eq!(r[0].x0, 50.0);
        assert_eq!(r[1].x0, 80.0);
        assert_eq!(r[1].x1, 100.0);
        assert_eq!((r[0].y0, r[0].y1), (15.0, 25.0));
        assert_eq!((r[1].y0, r[1].y1), (30.0, 40.0));
        let r = flex(
            Direction::Row,
            &[a, b],
            inner,
            0.0,
            Justify::SpaceBetween,
            false,
        );
        assert_eq!((r[0].x0, r[1].x1), (0.0, 100.0));
        let r = flex(Direction::Row, &[a, b], inner, 0.0, Justify::Center, false);
        assert_eq!((r[0].x0, r[1].x1), (30.0, 70.0));
    }

    #[test]
    fn shrink_respects_min_and_max_caps_growth() {
        let inner = Bounds::new(0.0, 0.0, 100.0, 10.0);
        let mut a = item(80.0, 0.0);
        a.min_main = 70.0;
        let b = item(80.0, 0.0);
        let r = flex(Direction::Row, &[a, b], inner, 0.0, Justify::Start, false);
        assert!(r[0].w() >= 70.0);
        assert!(r[1].w() < 80.0);
        let mut c = item(10.0, 1.0);
        c.max_main = 30.0;
        let r = flex(
            Direction::Column,
            &[c],
            inner.inset(0.0, 0.0),
            0.0,
            Justify::Start,
            false,
        );
        assert_eq!(r[0].h(), 10.0, "column main axis is height");
        let tall = Bounds::new(0.0, 0.0, 10.0, 100.0);
        let r = flex(Direction::Column, &[c], tall, 0.0, Justify::Start, false);
        assert_eq!(r[0].h(), 30.0);
    }

    #[test]
    fn rtl_mirrors_rows_exactly() {
        let inner = Bounds::new(10.0, 0.0, 110.0, 10.0);
        let items = [item(20.0, 0.0), item(30.0, 1.0)];
        let l = flex(Direction::Row, &items, inner, 5.0, Justify::Start, false);
        let r = flex(Direction::Row, &items, inner, 5.0, Justify::Start, true);
        assert_eq!(r[0].x1, inner.x1);
        assert_eq!(r[1].x0, inner.x0);
        assert_eq!(l[0].w(), r[0].w());
    }

    #[test]
    fn grid_columns_tile_the_width() {
        let inner = Bounds::new(0.0, 0.0, 301.0, 100.0);
        let r = grid(3, &[10.0, 20.0, 5.0, 7.0], inner, 4.0, false);
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].x0, 0.0);
        assert_eq!(r[2].x1, 301.0);
        assert_eq!(r[0].h(), 20.0);
        assert_eq!(r[3].y0, 24.0);
        assert_eq!(r[3].x0, r[0].x0);
        assert!((r[1].x0 - r[0].x1 - 4.0).abs() < 1e-4);
    }

    #[test]
    fn overlay_children_anchor_inside_the_inner_bounds() {
        let inner = Bounds::new(10.0, 20.0, 110.0, 70.0);
        let items = [
            ((Align::Stretch, Align::Stretch), (5.0, 5.0)),
            ((Align::Center, Align::End), (40.0, 10.0)),
            ((Align::Start, Align::Start), (30.0, 12.0)),
            ((Align::End, Align::Center), (500.0, 20.0)),
        ];
        let r = overlay(&items, inner, false);
        assert_eq!(r[0], inner, "stretch fills both axes");
        assert_eq!(r[1], Bounds::new(40.0, 60.0, 80.0, 70.0));
        assert_eq!(r[2], Bounds::new(10.0, 20.0, 40.0, 32.0));
        assert_eq!((r[3].x0, r[3].x1), (10.0, 110.0), "clamped to the width");
        assert_eq!((r[3].y0, r[3].y1), (35.0, 55.0));
        let m = overlay(&items, inner, true);
        assert_eq!(
            (m[2].x0, m[2].x1),
            (80.0, 110.0),
            "Start is the right in rtl"
        );
        assert_eq!(m[1], r[1], "centre does not move");
    }

    #[test]
    fn content_size_sums_main_and_maxes_cross() {
        let s = [(10.0, 5.0), (20.0, 8.0)];
        assert_eq!(flex_content(Direction::Row, &s, 2.0), (32.0, 8.0));
        assert_eq!(flex_content(Direction::Column, &s, 2.0), (20.0, 15.0));
    }
}
