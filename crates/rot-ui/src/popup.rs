use crate::geom::Bounds;
use crate::ui::Ui;
use crate::widget::{Event, KeyPress, Widget};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Side {
    fn parts(self) -> (i8, i8) {
        match self {
            Side::None => (0, 0),
            Side::Top => (0, -1),
            Side::Bottom => (0, 1),
            Side::Left => (-1, 0),
            Side::Right => (1, 0),
            Side::TopLeft => (-1, -1),
            Side::TopRight => (1, -1),
            Side::BottomLeft => (-1, 1),
            Side::BottomRight => (1, 1),
        }
    }

    fn from_parts(x: i8, y: i8) -> Side {
        match (x, y) {
            (0, 0) => Side::None,
            (0, -1) => Side::Top,
            (0, 1) => Side::Bottom,
            (-1, 0) => Side::Left,
            (1, 0) => Side::Right,
            (-1, -1) => Side::TopLeft,
            (1, -1) => Side::TopRight,
            (-1, 1) => Side::BottomLeft,
            _ => Side::BottomRight,
        }
    }

    fn flip_x(self) -> Side {
        let (x, y) = self.parts();
        Side::from_parts(-x, y)
    }

    fn flip_y(self) -> Side {
        let (x, y) = self.parts();
        Side::from_parts(x, -y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adjust {
    pub flip_x: bool,
    pub flip_y: bool,
    pub slide_x: bool,
    pub slide_y: bool,
}

impl Adjust {
    pub const ALL: Adjust = Adjust {
        flip_x: true,
        flip_y: true,
        slide_x: true,
        slide_y: true,
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> IRect {
        IRect { x, y, w, h }
    }
    pub fn x1(&self) -> i32 {
        self.x + self.w
    }
    pub fn y1(&self) -> i32 {
        self.y + self.h
    }

    pub fn around(b: Bounds) -> IRect {
        let (x0, y0) = (b.x0.floor() as i32, b.y0.floor() as i32);
        IRect::new(
            x0,
            y0,
            (b.x1.ceil() as i32 - x0).max(1),
            (b.y1.ceil() as i32 - y0).max(1),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Positioner {
    pub anchor_rect: IRect,
    pub anchor: Side,
    pub gravity: Side,
    pub adjust: Adjust,
    pub offset: (i32, i32),

    pub size: (i32, i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub rect: IRect,
    pub flipped_x: bool,
    pub flipped_y: bool,
}

fn axis(a0: i32, alen: i32, anchor: i8, gravity: i8, off: i32, len: i32) -> i32 {
    let p = match anchor {
        -1 => a0,
        1 => a0 + alen,
        _ => a0 + alen / 2,
    };
    let start = match gravity {
        -1 => p - len,
        1 => p,
        _ => p - len / 2,
    };
    start + off
}

impl Positioner {
    fn unconstrained(&self, anchor: Side, gravity: Side) -> IRect {
        let (ax, ay) = anchor.parts();
        let (gx, gy) = gravity.parts();
        let r = &self.anchor_rect;
        IRect::new(
            axis(r.x, r.w, ax, gx, self.offset.0, self.size.0),
            axis(r.y, r.h, ay, gy, self.offset.1, self.size.1),
            self.size.0,
            self.size.1,
        )
    }

    pub fn place(&self, bounds: IRect) -> Placement {
        let mut anchor = self.anchor;
        let mut gravity = self.gravity;
        let mut r = self.unconstrained(anchor, gravity);
        let out_x = |r: &IRect| r.x < bounds.x || r.x1() > bounds.x1();
        let out_y = |r: &IRect| r.y < bounds.y || r.y1() > bounds.y1();
        let (mut fx, mut fy) = (false, false);
        if self.adjust.flip_x && out_x(&r) {
            let f = self.unconstrained(anchor.flip_x(), gravity.flip_x());
            if !out_x(&f) {
                anchor = anchor.flip_x();
                gravity = gravity.flip_x();
                fx = true;
                r = f;
            }
        }
        if self.adjust.flip_y && out_y(&r) {
            let f = self.unconstrained(anchor.flip_y(), gravity.flip_y());
            if !out_y(&f) {
                r = IRect::new(r.x, f.y, r.w, r.h);
                fy = true;
            }
        }
        if self.adjust.slide_x {
            if r.x1() > bounds.x1() {
                r.x = bounds.x1() - r.w;
            }
            if r.x < bounds.x {
                r.x = bounds.x;
            }
        }
        if self.adjust.slide_y {
            if r.y1() > bounds.y1() {
                r.y = bounds.y1() - r.h;
            }
            if r.y < bounds.y {
                r.y = bounds.y;
            }
        }
        Placement {
            rect: r,
            flipped_x: fx,
            flipped_y: fy,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupResult {
    Chosen(Vec<usize>),

    Index(usize),

    Navigate(i8),

    Dismissed,
}

pub trait PopupContent {
    fn build(&mut self, ui: &mut Ui);

    fn event(&mut self, _ui: &mut Ui, _e: Event) -> Option<PopupResult> {
        None
    }

    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> KeyAction {
        KeyAction::Pass
    }

    fn placed(&mut self, _ui: &mut Ui, _rect: IRect) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Pass,

    Used,

    Close(PopupResult),
}

pub struct WidgetPopup<W: Widget>(Option<W>);

impl<W: Widget> WidgetPopup<W> {
    pub fn boxed(w: W) -> Box<dyn PopupContent> {
        Box::new(WidgetPopup(Some(w)))
    }
}

impl<W: Widget> PopupContent for WidgetPopup<W> {
    fn build(&mut self, ui: &mut Ui) {
        if let Some(w) = self.0.take() {
            let root = ui.root();
            let id = ui.add(
                root,
                w,
                crate::Layout::default()
                    .grow(1.0)
                    .align_self(crate::Align::Stretch),
            );
            ui.set_focus(Some(id.id()));
        }
    }
}

pub struct PopupSpec {
    pub anchor_rect: Bounds,
    pub anchor: Side,
    pub gravity: Side,
    pub adjust: Adjust,
    pub offset: (i32, i32),

    pub min_width: f32,

    pub grab: bool,
    pub content: Box<dyn PopupContent>,
}

impl PopupSpec {
    pub fn below(anchor_rect: Bounds, content: Box<dyn PopupContent>) -> PopupSpec {
        PopupSpec {
            anchor_rect,
            anchor: Side::BottomLeft,
            gravity: Side::BottomRight,
            adjust: Adjust {
                flip_y: true,
                slide_x: true,
                slide_y: true,
                ..Adjust::default()
            },
            offset: (0, 0),
            min_width: 0.0,
            grab: true,
            content,
        }
    }

    pub fn at_point(x: f32, y: f32, content: Box<dyn PopupContent>) -> PopupSpec {
        PopupSpec {
            anchor_rect: Bounds::new(x, y, x + 1.0, y + 1.0),
            anchor: Side::TopLeft,
            gravity: Side::BottomRight,
            adjust: Adjust::ALL,
            offset: (0, 0),
            min_width: 0.0,
            grab: true,
            content,
        }
    }

    pub fn beside(anchor_rect: Bounds, content: Box<dyn PopupContent>) -> PopupSpec {
        PopupSpec {
            anchor_rect,
            anchor: Side::TopRight,
            gravity: Side::BottomRight,
            adjust: Adjust {
                flip_x: true,
                slide_x: true,
                slide_y: true,
                ..Adjust::default()
            },
            offset: (0, 0),
            min_width: 0.0,
            grab: true,
            content,
        }
    }
}
