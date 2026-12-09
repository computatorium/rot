//! [`SplitPane`]: two children side by side (or stacked) with a divider the
//! user drags.
//!
//! The first child is `position` logical px long along the split axis, the
//! second takes the rest; the divider between them is a grab zone of the
//! theme's small step (`Metrics::sm`) with a 1 px separator line in its
//! middle. Behaviour (drag, F6, collapse), geometry ([`split_rects`], pure)
//! and drawing are apart; the node's layout only decides the pane's own
//! size, so give it no padding. The app stores the position it wants to
//! keep when [`Event::Changed`] arrives at the end of a drag.
//!
//! ```no_run
//! # use rot_ui::*;
//! # let mut ui = Ui::new(&theme::builtin_tokens());
//! let split = ui.add(ui.root(), SplitPane::new(Direction::Row).position(220.0).min(120.0, 200.0),
//!                    Layout::column().grow(1.0));
//! let side = ui.add(split, Container::new(), Layout::column());
//! let main = ui.add(split, Container::new(), Layout::column().grow(1.0));
//! ```

use crate::geom::{Bounds, PxRect, snap};
use crate::layout::{Align, Arrange, Direction, Layout, Size, Space};
use crate::widget::{
    Access, BUTTON_LEFT, Chrome, CursorShape, Cx, Event, Input, MeasureCx, PaintCx, Role, Widget,
};

/// The three boxes of a split inside `b`: first pane, divider, second pane.
/// `position` (the first pane's length) is clamped so neither pane drops
/// below its minimum while that is possible; `rtl` puts the first pane on
/// the right of a row. Collapsed: the second pane takes everything.
pub fn split_rects(
    b: Bounds,
    dir: Direction,
    position: f32,
    min: (f32, f32),
    grab: f32,
    collapsed: bool,
    rtl: bool,
) -> (Bounds, Bounds, Bounds) {
    let empty = |x: f32, y: f32| Bounds::new(x, y, x, y);
    if collapsed {
        return (empty(b.x0, b.y0), empty(b.x0, b.y0), b);
    }
    let total = match dir {
        Direction::Row => b.w(),
        Direction::Column => b.h(),
    };
    let p = clamp_position(position, total, min, grab);
    match dir {
        Direction::Row if !rtl => (
            Bounds::new(b.x0, b.y0, b.x0 + p, b.y1),
            Bounds::new(b.x0 + p, b.y0, b.x0 + p + grab, b.y1),
            Bounds::new(b.x0 + p + grab, b.y0, b.x1, b.y1),
        ),
        Direction::Row => (
            Bounds::new(b.x1 - p, b.y0, b.x1, b.y1),
            Bounds::new(b.x1 - p - grab, b.y0, b.x1 - p, b.y1),
            Bounds::new(b.x0, b.y0, b.x1 - p - grab, b.y1),
        ),
        Direction::Column => (
            Bounds::new(b.x0, b.y0, b.x1, b.y0 + p),
            Bounds::new(b.x0, b.y0 + p, b.x1, b.y0 + p + grab),
            Bounds::new(b.x0, b.y0 + p + grab, b.x1, b.y1),
        ),
    }
}

/// `position` kept inside what `total` leaves after the divider and the
/// minimum of the second pane, and at least the first pane's minimum (that
/// wins when both cannot be met).
pub fn clamp_position(position: f32, total: f32, min: (f32, f32), grab: f32) -> f32 {
    let p = if position.is_finite() { position } else { 0.0 };
    let hi = (total - grab - min.1).max(min.0);
    p.clamp(min.0, hi).max(0.0)
}

/// Two panes and a divider.
pub struct SplitPane {
    dir: Direction,
    position: f32,
    min: (f32, f32),
    collapsed: bool,
    /// Divider thickness of the last measure (logical px).
    grab: f32,
    /// While dragging: the pointer's distance from the divider's start edge.
    drag: Option<f32>,
    hover: bool,
}

impl SplitPane {
    /// `Row`: the first pane on the left (right in right-to-left), `Column`:
    /// on top.
    pub fn new(dir: Direction) -> SplitPane {
        SplitPane {
            dir,
            position: 0.0,
            min: (0.0, 0.0),
            collapsed: false,
            grab: 0.0,
            drag: None,
            hover: false,
        }
    }
    /// The first pane's length (logical px).
    pub fn position(mut self, p: f32) -> SplitPane {
        self.position = p.max(0.0);
        self
    }
    /// Smallest lengths of the first and second pane.
    pub fn min(mut self, first: f32, second: f32) -> SplitPane {
        self.min = (first.max(0.0), second.max(0.0));
        self
    }
    pub fn collapsed(mut self, c: bool) -> SplitPane {
        self.collapsed = c;
        self
    }

    /// The first pane's length as set or last dragged.
    pub fn get_position(&self) -> f32 {
        self.position
    }
    /// Move the divider; true if it changed.
    pub fn set_position(&mut self, p: f32) -> bool {
        let p = if p.is_finite() {
            p.max(0.0)
        } else {
            return false;
        };
        let changed = p != self.position;
        self.position = p;
        changed
    }
    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }
    /// Hide (true) or show the first pane and the divider; true if it
    /// changed.
    pub fn set_collapsed(&mut self, c: bool) -> bool {
        let changed = c != self.collapsed;
        self.collapsed = c;
        if c {
            self.drag = None;
            self.hover = false;
        }
        changed
    }

    fn rects(&self, b: Bounds, rtl: bool) -> (Bounds, Bounds, Bounds) {
        split_rects(
            b,
            self.dir,
            self.position,
            self.min,
            self.grab,
            self.collapsed,
            rtl,
        )
    }

    /// Distance of a pointer position from the start edge of the pane
    /// (left, right in right-to-left rows, or top).
    fn along(&self, b: Bounds, rtl: bool, x: f32, y: f32) -> f32 {
        match self.dir {
            Direction::Row if rtl => b.x1 - x,
            Direction::Row => x - b.x0,
            Direction::Column => y - b.y0,
        }
    }

    fn total(&self, b: Bounds) -> f32 {
        match self.dir {
            Direction::Row => b.w(),
            Direction::Column => b.h(),
        }
    }
}

impl Widget for SplitPane {
    fn chrome(&mut self, cx: &mut MeasureCx<'_>) -> Chrome {
        self.grab = cx.theme.metrics.sm;
        let along = if self.collapsed {
            self.min.1
        } else {
            self.min.0 + self.grab + self.min.1
        };
        Chrome {
            inset: [0.0; 4],
            min: match self.dir {
                Direction::Row => (along, 0.0),
                Direction::Column => (0.0, along),
            },
        }
    }

    /// Two panes in a line with the divider's grab zone as the gap.
    fn arrange(&self, own: &mut Layout) {
        own.arrange = Arrange::Flex;
        own.direction = self.dir;
        own.align = Align::Stretch;
        own.wrap = false;
        own.gap = Space::Px(if self.collapsed { 0.0 } else { self.grab });
    }

    /// The first pane is `position` long and gives way down to its minimum;
    /// the second starts at nothing, takes what is left and keeps its
    /// minimum: the same clamp as [`clamp_position`], done by flexbox.
    fn child_layout(&self, index: usize, child: &mut Layout) {
        let (len, min) = match index {
            0 => (Size::Px(self.position), self.min.0),
            1 => (Size::Px(0.0), self.min.1),
            _ => return,
        };
        child.grow = if index == 0 { 0.0 } else { 1.0 };
        child.shrink = 1.0;
        match self.dir {
            Direction::Row => {
                child.width = len;
                child.min_w = min;
            }
            Direction::Column => {
                child.height = len;
                child.min_h = min;
            }
        }
    }

    fn child_shown(&self, index: usize) -> bool {
        !(self.collapsed && index == 0)
    }

    fn cycles_panes(&self) -> bool {
        true
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        if self.collapsed {
            return;
        }
        let (_, d, _) = self.rects(cx.bounds, cx.rtl);
        let zone = snap(d, cx.scale);
        if zone.is_empty() {
            return;
        }
        if self.hover || self.drag.is_some() {
            let hot = cx.look(&cx.theme.toolbar);
            if let Some(bg) = hot.bg_hover {
                cx.painter.fill(zone, bg);
            }
        }
        let look = cx.look(&cx.theme.separator);
        let Some(c) = look.bg else { return };
        let t = cx.line(cx.theme.metrics.border);
        let line = match self.dir {
            Direction::Row => {
                let x = zone.x0 + (zone.w() - t) / 2;
                PxRect::new(x, zone.y0, x + t, zone.y1)
            }
            Direction::Column => {
                let y = zone.y0 + (zone.h() - t) / 2;
                PxRect::new(zone.x0, y, zone.x1, y + t)
            }
        };
        cx.painter.fill(line, c);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let rtl = cx.rtl;
        let (_, d, _) = self.rects(cx.bounds, rtl);
        match ev {
            Input::PointerMove { x, y } => {
                if let Some(grab) = self.drag {
                    let p = clamp_position(
                        self.along(cx.bounds, rtl, *x, *y) - grab,
                        self.total(cx.bounds),
                        self.min,
                        self.grab,
                    );
                    if p != self.position {
                        self.position = p;
                        cx.relayout();
                    }
                    return true;
                }
                let on = !self.collapsed && d.contains(*x, *y);
                if on != self.hover {
                    self.hover = on;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                if self.hover {
                    self.hover = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if !self.collapsed && d.contains(*x, *y) => {
                let p = clamp_position(self.position, self.total(cx.bounds), self.min, self.grab);
                self.drag = Some(self.along(cx.bounds, rtl, *x, *y) - p);
                self.position = p;
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } if self.drag.take().is_some() => {
                cx.emit(Event::Changed(cx.id));
                cx.repaint();
                true
            }
            _ => false,
        }
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn cursor(&self) -> CursorShape {
        if !(self.hover || self.drag.is_some()) {
            return CursorShape::Default;
        }
        match self.dir {
            Direction::Row => CursorShape::ResizeCol,
            Direction::Column => CursorShape::ResizeRow,
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Group,
            ..Access::default()
        }
    }
}

