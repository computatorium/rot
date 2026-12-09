use crate::geom::{Edges, Orient, PxRect, Rect};
use rot_base::px;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Side {
    #[default]
    Left,

    Right,

    Top,

    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Layout {
    MasterStack { side: Side },

    CenteredMaster,

    Grid,

    Columns,

    Rows,

    Monocle,

    Dwindle,

    Spiral,

    Deck,
}

impl Default for Layout {
    fn default() -> Self {
        Layout::MasterStack { side: Side::Left }
    }
}

impl Layout {
    pub fn overlapping(self) -> bool {
        matches!(self, Layout::Monocle | Layout::Deck)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct LayoutParams {
    pub master_count: u32,

    pub master_ratio: f64,

    pub gaps_inner: f64,

    pub gaps_outer: f64,

    pub smart_gaps: bool,
}

impl Default for LayoutParams {
    fn default() -> Self {
        Self {
            master_count: 1,
            master_ratio: 0.55,
            gaps_inner: 3.0,
            gaps_outer: 3.0,
            smart_gaps: true,
        }
    }
}

impl LayoutParams {
    pub fn ratio(&self) -> f64 {
        if self.master_ratio.is_nan() {
            0.55
        } else {
            self.master_ratio.clamp(0.05, 0.95)
        }
    }

    pub(crate) fn gaps(&self, shown: usize) -> (f64, f64) {
        if self.smart_gaps && shown <= 1 {
            (0.0, 0.0)
        } else {
            (self.gaps_outer.max(0.0), self.gaps_inner.max(0.0))
        }
    }
}

pub fn arrange(layout: Layout, params: &LayoutParams, area: Rect, n: usize) -> Vec<Rect> {
    let frame = Frame::for_layout(layout, params, area, n);
    let mut out = Vec::with_capacity(n);
    cells(layout, params, frame.inner, n, &mut |c| {
        out.push(frame.logical(c, 0));
    });
    out
}

pub fn arrange_px(
    layout: Layout,
    params: &LayoutParams,
    area: Rect,
    n: usize,
    scale: f64,
) -> Vec<PxRect> {
    let frame = Frame::for_layout(layout, params, area, n);
    let mut out = Vec::with_capacity(n);
    cells(layout, params, frame.inner, n, &mut |c| {
        out.push(frame.px(c, 0, scale));
    });
    out
}

pub(crate) const NOGAP_TOP: u8 = 1;
pub(crate) const NOGAP_BOTTOM: u8 = 2;
pub(crate) const NOGAP_LEFT: u8 = 4;
pub(crate) const NOGAP_RIGHT: u8 = 8;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub inner: Edges,
    gi: f64,
}

impl Frame {
    pub fn new(area: Rect, outer: f64, inner: f64) -> Self {
        let e = Edges::of(area);
        let shrink = |a: f64, b: f64| {
            if b - a > 2.0 * outer {
                (a + outer, b - outer)
            } else {
                let m = (a + b) / 2.0;
                (m, m)
            }
        };
        let (x0, x1) = shrink(e.x0, e.x1);
        let (y0, y1) = shrink(e.y0, e.y1);
        Self {
            inner: Edges { x0, y0, x1, y1 },
            gi: inner,
        }
    }

    pub(crate) fn for_layout(layout: Layout, params: &LayoutParams, area: Rect, n: usize) -> Self {
        let shown = if layout == Layout::Monocle { 1 } else { n };
        let (o, i) = params.gaps(shown);
        Self::new(area, o, i)
    }

    fn inner_sides(&self, c: Edges, nogap: u8) -> [bool; 4] {
        [
            nogap & NOGAP_LEFT == 0 && c.x0 != self.inner.x0,
            nogap & NOGAP_TOP == 0 && c.y0 != self.inner.y0,
            nogap & NOGAP_RIGHT == 0 && c.x1 != self.inner.x1,
            nogap & NOGAP_BOTTOM == 0 && c.y1 != self.inner.y1,
        ]
    }

    pub fn logical(&self, c: Edges, nogap: u8) -> Rect {
        let s = self.inner_sides(c, nogap);
        let g = |b: bool| if b { self.gi / 2.0 } else { 0.0 };
        let x = c.x0 + g(s[0]);
        let y = c.y0 + g(s[1]);
        let w = (c.x1 - g(s[2]) - x).max(0.0);
        let h = (c.y1 - g(s[3]) - y).max(0.0);
        Rect::new(x, y, w, h)
    }

    pub fn px(&self, c: Edges, nogap: u8, scale: f64) -> PxRect {
        let s = self.inner_sides(c, nogap);
        let gi = px(self.gi, scale).max(0);

        let lead = |b: bool| if b { (gi + 1) / 2 } else { 0 };
        let trail = |b: bool| if b { gi / 2 } else { 0 };
        let x0 = px(c.x0, scale) + lead(s[0]);
        let y0 = px(c.y0, scale) + lead(s[1]);
        let x1 = px(c.x1, scale) - trail(s[2]);
        let y1 = px(c.y1, scale) - trail(s[3]);
        PxRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

pub(crate) fn cells(
    layout: Layout,
    params: &LayoutParams,
    a: Edges,
    n: usize,
    sink: &mut impl FnMut(Edges),
) {
    if n == 0 {
        return;
    }
    let m = (params.master_count as usize).min(n);
    let ratio = params.ratio();
    let even = |sink: &mut dyn FnMut(Edges), a: Edges, o: Orient, count: usize| {
        for k in 0..count {
            sink(a.slice(o, k, count));
        }
    };
    match layout {
        Layout::MasterStack { side } => master_stack(a, side, m, n, ratio, sink),
        Layout::Columns => even(sink, a, Orient::H, n),
        Layout::Rows => even(sink, a, Orient::V, n),
        Layout::Monocle => (0..n).for_each(|_| sink(a)),
        Layout::Grid => {
            let mut cols = 1;
            while cols * cols < n {
                cols += 1;
            }
            let rows = n.div_ceil(cols);
            for i in 0..n {
                let (r, c) = (i / cols, i % cols);
                let in_row = if r + 1 == rows { n - cols * r } else { cols };
                sink(a.slice(Orient::V, r, rows).slice(Orient::H, c, in_row));
            }
        }
        Layout::CenteredMaster => {
            let s = n - m;
            if m == 0 || s <= 1 {
                return master_stack(a, Side::Left, m, n, ratio, sink);
            }
            let side = (a.w() - a.w() * ratio) / 2.0;
            let (left, rest) = a.split_at(Orient::H, a.x0 + side);
            let (center, right) = rest.split_at(Orient::H, a.x1 - side);
            even(sink, center, Orient::V, m);
            let (nr, nl) = (s.div_ceil(2), s / 2);
            for j in 0..s {
                let (col, count) = if j % 2 == 0 { (right, nr) } else { (left, nl) };
                sink(col.slice(Orient::V, j / 2, count));
            }
        }
        Layout::Deck => {
            if m == 0 {
                return (0..n).for_each(|_| sink(a));
            }
            if m == n {
                return master_stack(a, Side::Left, m, n, ratio, sink);
            }
            let (master, stack) = a.split_at(Orient::H, a.x0 + a.w() * ratio);
            even(sink, master, Orient::V, m);
            (m..n).for_each(|_| sink(stack));
        }
        Layout::Dwindle | Layout::Spiral => {
            let mut rem = a;
            for i in 0..n {
                if i + 1 == n {
                    sink(rem);
                    break;
                }
                let f = if i == 0 { ratio } else { 0.5 };
                let turn = if layout == Layout::Spiral {
                    i % 4
                } else {
                    i % 2
                };
                let (o, take_first) = match turn {
                    0 => (Orient::H, true),
                    1 => (Orient::V, true),
                    2 => (Orient::H, false),
                    _ => (Orient::V, false),
                };
                let (lo, hi) = match o {
                    Orient::H => (rem.x0, rem.x1),
                    Orient::V => (rem.y0, rem.y1),
                };
                let at = if take_first {
                    lo + (hi - lo) * f
                } else {
                    hi - (hi - lo) * f
                };
                let (first, second) = rem.split_at(o, at);
                if take_first {
                    sink(first);
                    rem = second;
                } else {
                    sink(second);
                    rem = first;
                }
            }
        }
    }
}

fn master_stack(
    a: Edges,
    side: Side,
    m: usize,
    n: usize,
    ratio: f64,
    sink: &mut impl FnMut(Edges),
) {
    let o = match side {
        Side::Left | Side::Right => Orient::V,
        Side::Top | Side::Bottom => Orient::H,
    };
    if m == 0 || m == n {
        for k in 0..n {
            sink(a.slice(o, k, n));
        }
        return;
    }
    let (master, stack) = match side {
        Side::Left => a.split_at(Orient::H, a.x0 + a.w() * ratio),
        Side::Top => a.split_at(Orient::V, a.y0 + a.h() * ratio),
        Side::Right => {
            let (s, m) = a.split_at(Orient::H, a.x1 - a.w() * ratio);
            (m, s)
        }
        Side::Bottom => {
            let (s, m) = a.split_at(Orient::V, a.y1 - a.h() * ratio);
            (m, s)
        }
    };
    for k in 0..m {
        sink(master.slice(o, k, m));
    }
    for k in 0..n - m {
        sink(stack.slice(o, k, n - m));
    }
}
