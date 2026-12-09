//! Logical and physical rectangles, directions and pixel snapping.

/// A rectangle in logical (scale-independent) coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width (never negative in values produced by this crate).
    pub w: f64,
    /// Height (never negative in values produced by this crate).
    pub h: f64,
}

impl Rect {
    /// Construct from origin and size.
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// Right edge (`x + w`).
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    /// Bottom edge (`y + h`).
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// Centre point.
    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }

    /// True when the two rectangles overlap with positive area.
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// Translate by `(dx, dy)`.
    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PxRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
}

impl PxRect {
    /// Construct from origin and size.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// Right edge (exclusive).
    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    /// Bottom edge (exclusive).
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// Area in pixels.
    pub fn area(&self) -> i64 {
        i64::from(self.w) * i64::from(self.h)
    }

    /// True when the two rectangles overlap with positive area.
    pub fn intersects(&self, o: &PxRect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
}

/// A logical point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// A direction for focus and movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Dir {
    /// Towards smaller x.
    Left,
    /// Towards larger x.
    Right,
    /// Towards smaller y.
    Up,
    /// Towards larger y.
    Down,
}

impl Dir {
    /// The axis a split must have for this direction to move along it.
    pub fn orient(self) -> Orient {
        match self {
            Dir::Left | Dir::Right => Orient::H,
            Dir::Up | Dir::Down => Orient::V,
        }
    }

    /// True for `Right` and `Down` (towards larger coordinates).
    pub fn forward(self) -> bool {
        matches!(self, Dir::Right | Dir::Down)
    }
}

/// Split orientation: `H` places children side by side (left to right),
/// `V` stacks them top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Orient {
    /// Horizontal: children side by side.
    H,
    /// Vertical: children on top of each other.
    V,
}

/// Snap a logical rectangle to physical pixels at `scale`.
///
/// Compositor geometry keeps `f64` origin + size (`Rect`, `PxRect`) because
/// window rectangles are stored and compared that way, but every edge is
/// rounded by the one shared rule, [`rot_base::px`], so a window edge and a
/// toolkit edge at the same logical coordinate land on the same pixel.
///
/// The four *edges* are rounded independently and the size derived from
/// them, so two rectangles whose logical edges are the same `f64` (e.g.
/// `a.x + a.w == b.x`) land on the same physical pixel and never leave a
/// gap or overlap, at any fractional scale.
pub fn snap(r: Rect, scale: f64) -> PxRect {
    let x0 = rot_base::px(r.x, scale);
    let y0 = rot_base::px(r.y, scale);
    let x1 = rot_base::px(r.x + r.w, scale);
    let y1 = rot_base::px(r.y + r.h, scale);
    PxRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// Edge representation used internally so shared edges are the same value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edges {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Edges {
    pub fn of(r: Rect) -> Self {
        Self {
            x0: r.x,
            y0: r.y,
            x1: r.x + r.w,
            y1: r.y + r.h,
        }
    }

    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }

    /// Slice `k` of `count` equal slices along `o` (H = columns, V = rows).
    /// The first and last slices reuse the outer edges exactly.
    pub fn slice(&self, o: Orient, k: usize, count: usize) -> Edges {
        self.slice_weighted(o, k as f64, (k + 1) as f64, count as f64)
    }

    /// Slice covering the cumulative fraction `[from/total, to/total]`.
    pub fn slice_weighted(&self, o: Orient, from: f64, to: f64, total: f64) -> Edges {
        let edge = |a: f64, b: f64, t: f64| {
            if t <= 0.0 {
                a
            } else if t >= total {
                b
            } else {
                a + (b - a) * t / total
            }
        };
        match o {
            Orient::H => Edges {
                x0: edge(self.x0, self.x1, from),
                x1: edge(self.x0, self.x1, to),
                ..*self
            },
            Orient::V => Edges {
                y0: edge(self.y0, self.y1, from),
                y1: edge(self.y0, self.y1, to),
                ..*self
            },
        }
    }

    /// Split at a position along `o`: returns (before, after).
    pub fn split_at(&self, o: Orient, at: f64) -> (Edges, Edges) {
        match o {
            Orient::H => (Edges { x1: at, ..*self }, Edges { x0: at, ..*self }),
            Orient::V => (Edges { y1: at, ..*self }, Edges { y0: at, ..*self }),
        }
    }
}
