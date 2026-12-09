#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    pub x: f64,

    pub y: f64,

    pub w: f64,

    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PxRect {
    pub x: i32,

    pub y: i32,

    pub w: i32,

    pub h: i32,
}

impl PxRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn area(&self) -> i64 {
        i64::from(self.w) * i64::from(self.h)
    }

    pub fn intersects(&self, o: &PxRect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Point {
    pub x: f64,

    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Dir {
    Left,

    Right,

    Up,

    Down,
}

impl Dir {
    pub fn orient(self) -> Orient {
        match self {
            Dir::Left | Dir::Right => Orient::H,
            Dir::Up | Dir::Down => Orient::V,
        }
    }

    pub fn forward(self) -> bool {
        matches!(self, Dir::Right | Dir::Down)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Orient {
    H,

    V,
}

pub fn snap(r: Rect, scale: f64) -> PxRect {
    let x0 = rot_base::px(r.x, scale);
    let y0 = rot_base::px(r.y, scale);
    let x1 = rot_base::px(r.x + r.w, scale);
    let y1 = rot_base::px(r.y + r.h, scale);
    PxRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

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

    pub fn slice(&self, o: Orient, k: usize, count: usize) -> Edges {
        self.slice_weighted(o, k as f64, (k + 1) as f64, count as f64)
    }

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

    pub fn split_at(&self, o: Orient, at: f64) -> (Edges, Edges) {
        match o {
            Orient::H => (Edges { x1: at, ..*self }, Edges { x0: at, ..*self }),
            Orient::V => (Edges { y1: at, ..*self }, Edges { y0: at, ..*self }),
        }
    }
}
