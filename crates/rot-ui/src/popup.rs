//! Popups: what a widget (or the app) asks for, and the positioner maths.
//!
//! A popup is a child surface (`xdg_popup`) with its own small [`Ui`],
//! owned by the surface that requested it (a window, a layer surface or
//! another popup). The requester describes it with a [`PopupSpec`]; the
//! platform layer creates the surface, grabs the seat for menus and combos,
//! routes keys and pointer to it, and hands the outcome back to the opening
//! widget as [`crate::Input::Popup`]. Popups are dismissed by the compositor
//! on an outside click (`popup_done`), and by their content on Esc or a
//! choice; closing one closes everything opened from it.
//!
//! [`Positioner`] mirrors `xdg_positioner` (anchor, gravity, constraint
//! adjustment: flip, slide) so the expected geometry can be computed and
//! tested without a compositor; the platform layer sends the very same
//! parameters to the compositor, which does the real placement.

use crate::geom::Bounds;
use crate::ui::Ui;
use crate::widget::{Event, KeyPress, Widget};

/// Edge or corner of the anchor rectangle / direction popup grows in
/// (`xdg_positioner.anchor` and `.gravity`).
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
        // (x, y): -1 left/top, 0 centre, 1 right/bottom.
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

/// What the compositor may do when the popup does not fit
/// (`xdg_positioner.constraint_adjustment`; resize is not offered: menus
/// and lists size themselves).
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

/// Integer rectangle (x, y, w, h) in the parent surface's coordinates.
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
    /// Smallest integer rectangle covering logical bounds.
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

/// Parameters of `xdg_positioner`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Positioner {
    pub anchor_rect: IRect,
    pub anchor: Side,
    pub gravity: Side,
    pub adjust: Adjust,
    pub offset: (i32, i32),
    /// Popup size (logical px).
    pub size: (i32, i32),
}

/// Result of [`Positioner::place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub rect: IRect,
    pub flipped_x: bool,
    pub flipped_y: bool,
}

/// Position of one axis: anchor coordinate on the anchor rect, gravity
/// direction, popup length.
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

    /// Place the popup inside `bounds` (the area it may use, in the same
    /// coordinates as the anchor rectangle) the way `xdg_positioner` does:
    /// first flip an axis when it is constrained and the flipped placement
    /// is not, then slide into view (left/top edge wins when it cannot all
    /// fit).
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

/// How a popup ended (delivered to the opening widget as
/// [`crate::Input::Popup`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupResult {
    /// A menu item was chosen: the index path from the opened menu down
    /// through submenus.
    Chosen(Vec<usize>),
    /// An entry of a list was chosen.
    Index(usize),
    /// Left (-1) / Right (+1) at the edge of a menu: move to the
    /// neighbouring menu of the bar.
    Navigate(i8),
    /// Closed without a choice (Esc, outside click).
    Dismissed,
}

/// The inside of a popup: a small app of its own. It populates the popup's
/// [`Ui`] and may turn that Ui's events into a result. Widgets that talk to
/// the platform themselves (menu panels) need nothing but `build`.
pub trait PopupContent {
    /// Add the widgets under `ui.root()`.
    fn build(&mut self, ui: &mut Ui);
    /// An event of the popup's Ui. Return a result to close the popup.
    fn event(&mut self, _ui: &mut Ui, _e: Event) -> Option<PopupResult> {
        None
    }
    /// Every key press first (list navigation from a search field…).
    /// Return a result to close the popup, `Some(None)`-style consumption
    /// is expressed through [`KeyAction`].
    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> KeyAction {
        KeyAction::Pass
    }
    /// The compositor placed (or re-placed) the popup at `rect`, relative
    /// to the parent surface; `ui` already has the new size.
    fn placed(&mut self, _ui: &mut Ui, _rect: IRect) {}
}

/// What a popup's content did with a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Let the popup's Ui handle it.
    Pass,
    /// Consumed.
    Used,
    /// Consumed and the popup is done.
    Close(PopupResult),
}

/// A popup whose content is one widget.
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

/// A request to open a popup.
pub struct PopupSpec {
    /// In the requesting surface's logical coordinates.
    pub anchor_rect: Bounds,
    pub anchor: Side,
    pub gravity: Side,
    pub adjust: Adjust,
    pub offset: (i32, i32),
    /// The popup is at least this wide (combo boxes: as wide as the box).
    pub min_width: f32,
    /// Grab the seat: keyboard goes to the popup and an outside click
    /// dismisses it (menus, combos). Tooltips do not grab.
    pub grab: bool,
    pub content: Box<dyn PopupContent>,
}

impl PopupSpec {
    /// Below the anchor, left edges aligned, flipping up and sliding when
    /// it does not fit (menu bar titles, combo boxes).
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

    /// At a point, growing right and down (context menus).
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

    /// Beside the anchor on its right, top edges aligned, flipping to the
    /// left when needed (submenus).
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(anchor_rect: IRect, anchor: Side, gravity: Side, adjust: Adjust) -> Positioner {
        Positioner {
            anchor_rect,
            anchor,
            gravity,
            adjust,
            offset: (0, 0),
            size: (100, 50),
        }
    }

    const SCREEN: IRect = IRect::new(0, 0, 800, 600);

    #[test]
    fn unconstrained_placement_follows_anchor_and_gravity() {
        let p = pos(
            IRect::new(10, 20, 80, 24),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust::default(),
        );
        assert_eq!(p.place(SCREEN).rect, IRect::new(10, 44, 100, 50));
        let p = pos(
            IRect::new(10, 20, 80, 24),
            Side::TopRight,
            Side::BottomRight,
            Adjust::default(),
        );
        assert_eq!(p.place(SCREEN).rect, IRect::new(90, 20, 100, 50));
        let p = pos(
            IRect::new(100, 100, 40, 40),
            Side::None,
            Side::None,
            Adjust::default(),
        );
        assert_eq!(p.place(SCREEN).rect, IRect::new(70, 95, 100, 50));
        let mut p = pos(
            IRect::new(0, 0, 10, 10),
            Side::TopLeft,
            Side::BottomRight,
            Adjust::default(),
        );
        p.offset = (3, 4);
        assert_eq!(p.place(SCREEN).rect, IRect::new(3, 4, 100, 50));
    }

    #[test]
    fn flips_when_constrained_and_the_flip_fits() {
        // Below the anchor would cross the bottom edge: flips above.
        let mut p = pos(
            IRect::new(10, 570, 80, 24),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust {
                flip_y: true,
                ..Adjust::default()
            },
        );
        let r = p.place(SCREEN);
        assert!(r.flipped_y && !r.flipped_x);
        assert_eq!(r.rect, IRect::new(10, 520, 100, 50));
        // Submenu at the right edge flips to the left side of its parent.
        p = pos(
            IRect::new(720, 100, 80, 24),
            Side::TopRight,
            Side::BottomRight,
            Adjust {
                flip_x: true,
                ..Adjust::default()
            },
        );
        let r = p.place(SCREEN);
        assert!(r.flipped_x);
        assert_eq!(r.rect, IRect::new(620, 100, 100, 50));
    }

    #[test]
    fn does_not_flip_when_the_flip_does_not_fit_either() {
        let p = pos(
            IRect::new(10, 20, 80, 24),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust {
                flip_y: true,
                ..Adjust::default()
            },
        );
        // A bounds area too short for the popup on both sides of the anchor.
        let tiny = IRect::new(0, 0, 800, 60);
        let r = p.place(tiny);
        assert!(!r.flipped_y);
        assert_eq!(r.rect.y, 44);
    }

    #[test]
    fn slides_into_view_and_the_leading_edge_wins() {
        let p = pos(
            IRect::new(760, 10, 30, 20),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust {
                slide_x: true,
                ..Adjust::default()
            },
        );
        assert_eq!(p.place(SCREEN).rect.x, 700);
        let p = pos(
            IRect::new(-30, 10, 30, 20),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust {
                slide_x: true,
                ..Adjust::default()
            },
        );
        assert_eq!(p.place(SCREEN).rect.x, 0);
        // Wider than the bounds: pinned to the left edge.
        let mut p = pos(
            IRect::new(10, 10, 30, 20),
            Side::BottomLeft,
            Side::BottomRight,
            Adjust {
                slide_x: true,
                ..Adjust::default()
            },
        );
        p.size = (900, 50);
        assert_eq!(p.place(SCREEN).rect.x, 0);
    }

    #[test]
    fn flip_happens_before_slide() {
        // Context menu at the bottom-right corner: both flips, no slide.
        let p = pos(
            IRect::new(790, 590, 1, 1),
            Side::TopLeft,
            Side::BottomRight,
            Adjust::ALL,
        );
        let r = p.place(SCREEN);
        assert!(r.flipped_x && r.flipped_y);
        assert_eq!(r.rect, IRect::new(691, 541, 100, 50));
    }

    #[test]
    fn rect_around_bounds_covers_fractions() {
        assert_eq!(
            IRect::around(Bounds::new(1.4, 2.6, 10.2, 5.1)),
            IRect::new(1, 2, 10, 4)
        );
    }
}
