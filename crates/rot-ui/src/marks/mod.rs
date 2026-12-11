mod raster;

use rot_theme::Rgba;

pub use raster::{Map, flatten, paint, preview_redaction, strength};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Pt {
        Pt { x, y }
    }

    fn dist(self, o: Pt) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub a: Pt,
    pub b: Pt,
}

impl Span {
    pub fn new(a: Pt, b: Pt) -> Span {
        Span { a, b }
    }

    pub fn normalized(self) -> Span {
        Span {
            a: Pt::new(self.a.x.min(self.b.x), self.a.y.min(self.b.y)),
            b: Pt::new(self.a.x.max(self.b.x), self.a.y.max(self.b.y)),
        }
    }

    pub fn width(self) -> f32 {
        (self.b.x - self.a.x).abs()
    }

    pub fn height(self) -> f32 {
        (self.b.y - self.a.y).abs()
    }

    pub fn contains(self, p: Pt, slack: f32) -> bool {
        let n = self.normalized();
        p.x >= n.a.x - slack && p.x <= n.b.x + slack && p.y >= n.a.y - slack && p.y <= n.b.y + slack
    }

    fn grow(self, by: f32) -> Span {
        let n = self.normalized();
        Span::new(
            Pt::new(n.a.x - by, n.a.y - by),
            Pt::new(n.b.x + by, n.b.y + by),
        )
    }

    fn map(self, f: impl Fn(Pt) -> Pt) -> Span {
        Span::new(f(self.a), f(self.b))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redaction {
    Solid,
    Pixelate,
    Blur,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub area: Span,
    pub text: String,
    pub font: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Arrow(Span),
    Line(Span),
    Rect(Span),
    Ellipse(Span),
    Pen(Vec<Pt>),
    Text(TextBox),
    Highlight(Span),
    Redact(Span, Redaction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Pen,
    Text,
    Highlight,
    Redact,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Select,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Pen,
        Tool::Text,
        Tool::Highlight,
        Tool::Redact,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Arrow => "Arrow",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Pen => "Pen",
            Tool::Text => "Text",
            Tool::Highlight => "Highlight",
            Tool::Redact => "Blur",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Start,
    End,
    Nw,
    Ne,
    Sw,
    Se,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub stroke: Rgba,
    pub fill: Option<Rgba>,
    pub width: f32,
}

fn seg_dist(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 <= f32::EPSILON {
        return p.dist(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    p.dist(Pt::new(a.x + t * dx, a.y + t * dy))
}

impl Mark {
    pub fn new(shape: Shape, stroke: Rgba, fill: Option<Rgba>, width: f32) -> Mark {
        Mark {
            shape,
            stroke,
            fill,
            width,
        }
    }

    pub fn bounds(&self) -> Span {
        match &self.shape {
            Shape::Arrow(s)
            | Shape::Line(s)
            | Shape::Rect(s)
            | Shape::Ellipse(s)
            | Shape::Highlight(s)
            | Shape::Redact(s, _) => s.normalized(),
            Shape::Text(t) => t.area.normalized(),
            Shape::Pen(points) => {
                let first = points.first().copied().unwrap_or_default();
                let mut s = Span::new(first, first);
                for p in points {
                    s.a = Pt::new(s.a.x.min(p.x), s.a.y.min(p.y));
                    s.b = Pt::new(s.b.x.max(p.x), s.b.y.max(p.y));
                }
                s
            }
        }
    }

    pub fn hit(&self, p: Pt, tol: f32) -> bool {
        let reach = tol + self.width * 0.5;
        match &self.shape {
            Shape::Arrow(s) | Shape::Line(s) => seg_dist(p, s.a, s.b) <= reach,
            Shape::Pen(points) => {
                if let [only] = points.as_slice() {
                    return p.dist(*only) <= reach;
                }
                points.windows(2).any(|w| match w {
                    [a, b] => seg_dist(p, *a, *b) <= reach,
                    _ => false,
                })
            }
            Shape::Rect(s) => {
                if self.fill.is_some() {
                    s.contains(p, reach)
                } else {
                    s.grow(reach).contains(p, 0.0) && !s.grow(-reach).contains(p, 0.0)
                }
            }
            Shape::Ellipse(s) => {
                let n = s.normalized();
                let (rx, ry) = (n.width() * 0.5, n.height() * 0.5);
                if rx <= f32::EPSILON || ry <= f32::EPSILON {
                    return s.contains(p, reach);
                }
                let (cx, cy) = ((n.a.x + n.b.x) * 0.5, (n.a.y + n.b.y) * 0.5);
                let q = (((p.x - cx) / rx).powi(2) + ((p.y - cy) / ry).powi(2)).sqrt();
                if self.fill.is_some() {
                    q <= 1.0 + reach / rx.min(ry)
                } else {
                    (q - 1.0).abs() * rx.min(ry) <= reach
                }
            }
            Shape::Text(_) | Shape::Highlight(_) | Shape::Redact(..) => {
                self.bounds().contains(p, tol)
            }
        }
    }

    pub fn grips(&self) -> Vec<(Grip, Pt)> {
        match &self.shape {
            Shape::Arrow(s) | Shape::Line(s) => vec![(Grip::Start, s.a), (Grip::End, s.b)],
            _ => {
                let n = self.bounds();
                vec![
                    (Grip::Nw, n.a),
                    (Grip::Ne, Pt::new(n.b.x, n.a.y)),
                    (Grip::Sw, Pt::new(n.a.x, n.b.y)),
                    (Grip::Se, n.b),
                ]
            }
        }
    }

    pub fn composes_with_pixels(&self) -> bool {
        matches!(
            self.shape,
            Shape::Highlight(_) | Shape::Redact(_, Redaction::Pixelate | Redaction::Blur)
        )
    }

    pub fn grip_at(&self, p: Pt, tol: f32) -> Option<Grip> {
        let b = self.bounds();
        if b.width().max(b.height()) < tol * 3.0 {
            return None;
        }
        self.grips()
            .into_iter()
            .find(|(_, at)| at.dist(p) <= tol)
            .map(|(g, _)| g)
    }

    pub fn drag_grip(&self, grip: Grip, to: Pt) -> Mark {
        let mut out = self.clone();
        match (&mut out.shape, grip) {
            (Shape::Arrow(s) | Shape::Line(s), Grip::Start) => s.a = to,
            (Shape::Arrow(s) | Shape::Line(s), Grip::End) => s.b = to,
            _ => {
                let n = self.bounds();
                let fixed = match grip {
                    Grip::Nw | Grip::Start => n.b,
                    Grip::Se | Grip::End => n.a,
                    Grip::Ne => Pt::new(n.a.x, n.b.y),
                    Grip::Sw => Pt::new(n.b.x, n.a.y),
                };
                return self.remap(n, Span::new(fixed, to).normalized());
            }
        }
        out
    }

    pub fn translate(&self, dx: f32, dy: f32) -> Mark {
        self.mapped(|p| Pt::new(p.x + dx, p.y + dy))
    }

    pub fn remap(&self, from: Span, to: Span) -> Mark {
        let (fw, fh) = (
            from.width().max(f32::EPSILON),
            from.height().max(f32::EPSILON),
        );
        let (kx, ky) = (to.width() / fw, to.height() / fh);
        self.mapped(|p| {
            Pt::new(
                to.a.x + (p.x - from.a.x) * kx,
                to.a.y + (p.y - from.a.y) * ky,
            )
        })
    }

    fn mapped(&self, f: impl Fn(Pt) -> Pt) -> Mark {
        let shape = match &self.shape {
            Shape::Arrow(s) => Shape::Arrow(s.map(&f)),
            Shape::Line(s) => Shape::Line(s.map(&f)),
            Shape::Rect(s) => Shape::Rect(s.map(&f)),
            Shape::Ellipse(s) => Shape::Ellipse(s.map(&f)),
            Shape::Highlight(s) => Shape::Highlight(s.map(&f)),
            Shape::Redact(s, k) => Shape::Redact(s.map(&f), *k),
            Shape::Pen(points) => Shape::Pen(points.iter().map(|p| f(*p)).collect()),
            Shape::Text(t) => Shape::Text(TextBox {
                area: t.area.map(&f),
                text: t.text.clone(),
                font: t.font.clone(),
            }),
        };
        Mark {
            shape,
            ..self.clone()
        }
    }

    pub fn is_degenerate(&self) -> bool {
        match &self.shape {
            Shape::Pen(points) => points.is_empty(),
            Shape::Text(t) => t.text.trim().is_empty(),
            Shape::Arrow(s) | Shape::Line(s) => s.a.dist(s.b) < 1.0,
            _ => {
                let b = self.bounds();
                b.width() < 1.0 || b.height() < 1.0
            }
        }
    }
}

pub fn top_hit(marks: &[Mark], p: Pt, tol: f32) -> Option<usize> {
    marks.iter().rposition(|m| m.hit(p, tol))
}
