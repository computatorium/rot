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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Frame, px_of, ui_with};
    use crate::{Container, Id, Key, KeyPress, Layout, TextInput, Ui};

    fn rects(b: Bounds, p: f32, min: (f32, f32), collapsed: bool, rtl: bool) -> [Bounds; 3] {
        let (a, d, c) = split_rects(b, Direction::Row, p, min, 6.0, collapsed, rtl);
        [a, d, c]
    }

    #[test]
    fn panes_and_divider_tile_the_box_and_respect_the_minimums() {
        let b = Bounds::new(10.0, 0.0, 410.0, 100.0);
        let [a, d, c] = rects(b, 150.0, (50.0, 80.0), false, false);
        assert_eq!(
            (a.x0, a.x1, d.x0, d.x1, c.x0, c.x1),
            (10.0, 160.0, 160.0, 166.0, 166.0, 410.0)
        );
        // Too far right: the second pane keeps its minimum.
        let [a, _, c] = rects(b, 900.0, (50.0, 80.0), false, false);
        assert_eq!((a.w(), c.w()), (314.0, 80.0));
        // Too far left: the first pane keeps its minimum.
        assert_eq!(rects(b, 0.0, (50.0, 80.0), false, false)[0].w(), 50.0);
        // Not both satisfiable: the first minimum wins, the rest is clipped.
        assert_eq!(rects(b, 0.0, (300.0, 300.0), false, false)[0].w(), 300.0);
        // Right to left mirrors a row; a column stacks.
        let [a, d, c] = rects(b, 150.0, (0.0, 0.0), false, true);
        assert_eq!(
            (c.x0, c.x1, d.x0, d.x1, a.x0, a.x1),
            (10.0, 254.0, 254.0, 260.0, 260.0, 410.0)
        );
        let (a, d, c) = split_rects(b, Direction::Column, 30.0, (0.0, 0.0), 6.0, false, false);
        assert_eq!((a.y1, d.y0, d.y1, c.y0), (30.0, 30.0, 36.0, 36.0));
        // Collapsed: the second pane has it all.
        let [a, d, c] = rects(b, 150.0, (0.0, 0.0), true, false);
        assert!(a.w() == 0.0 && d.w() == 0.0);
        assert_eq!(c, b);
    }

    struct Built {
        split: Id<SplitPane>,
        first: Id<Container>,
        second: Id<Container>,
        a: Id<TextInput>,
        b: Id<TextInput>,
    }

    fn build(scale: f32) -> (Ui, Built) {
        let mut ids = None;
        let ui = ui_with(400.0, 200.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column());
            let split = ui.add(
                r,
                SplitPane::new(Direction::Row)
                    .position(120.0)
                    .min(60.0, 60.0),
                Layout::row().grow(1.0).align(crate::Align::Stretch),
            );
            let first = ui.add(split, Container::new(), Layout::column());
            let a = ui.add(first, TextInput::new(), Layout::default());
            let second = ui.add(split, Container::new(), Layout::column().grow(1.0));
            let b = ui.add(second, TextInput::new(), Layout::default());
            ids = Some(Built {
                split,
                first,
                second,
                a,
                b,
            });
        });
        (ui, ids.expect("built"))
    }

    #[test]
    fn children_follow_the_position_and_the_divider_line_is_exact() {
        for scale in [1.0, 1.5] {
            let (mut ui, t) = build(scale);
            ui.layout();
            let sb = ui.bounds(t.split).expect("split");
            let (fb, nb) = (
                ui.bounds(t.first).expect("first"),
                ui.bounds(t.second).expect("second"),
            );
            let g = ui.theme().metrics.sm;
            assert_eq!((fb.x0, fb.x1), (sb.x0, sb.x0 + 120.0), "scale {scale}");
            assert_eq!((nb.x0, nb.x1), (sb.x0 + 120.0 + g, sb.x1));
            let mut f = Frame::new(&ui);
            f.paint(&mut ui);
            let c = ui.theme().tokens.colors.clone();
            let sp = px_of(&ui, t.split);
            let x = crate::geom::snap(Bounds::new(fb.x1, sb.y0, fb.x1 + g, sb.y1), scale);
            let line = crate::geom::line_px(1.0, scale);
            let lx = x.x0 + (x.w() - line) / 2;
            let y = sp.y0 + sp.h() / 2;
            assert_eq!(f.px(lx, y), c.separator, "the 1 px line, scale {scale}");
            assert_eq!(f.px(lx - 1, y), c.background);
            assert_eq!(f.px(lx + line, y), c.background);
        }
    }

    #[test]
    fn dragging_the_divider_moves_it_within_the_minimums_and_reports_at_the_end() {
        let (mut ui, t) = build(1.0);
        ui.layout();
        let sb = ui.bounds(t.split).expect("split");
        let g = ui.theme().metrics.sm;
        let (x, y) = (sb.x0 + 120.0 + g / 2.0, sb.y0 + 20.0);
        ui.pointer_move(x, y);
        assert_eq!(ui.cursor(), CursorShape::ResizeCol);
        ui.pointer_button(BUTTON_LEFT, true, 0);
        ui.pointer_move(x + 50.0, y);
        assert_eq!(ui.get(t.split).map(SplitPane::get_position), Some(170.0));
        assert!(
            std::iter::from_fn(|| ui.next_event()).next().is_none(),
            "no event while dragging"
        );
        ui.pointer_move(x + 900.0, y);
        assert_eq!(
            ui.get(t.split).map(SplitPane::get_position),
            Some(sb.w() - g - 60.0)
        );
        ui.pointer_button(BUTTON_LEFT, false, 10);
        assert_eq!(
            std::iter::from_fn(|| ui.next_event()).collect::<Vec<_>>(),
            [Event::Changed(t.split.id())]
        );
        ui.layout();
        assert_eq!(ui.bounds(t.second).map(|b| b.w()), Some(60.0));
    }

    #[test]
    fn collapsing_hides_the_first_pane_and_f6_moves_between_panes() {
        let (mut ui, t) = build(1.0);
        ui.layout();
        ui.set_focus(Some(t.a.id()));
        ui.key(KeyPress::new(Key::F(6)));
        assert_eq!(ui.focused(), Some(t.b.id()));
        ui.key(KeyPress::new(Key::F(6)));
        assert_eq!(ui.focused(), Some(t.a.id()));
        assert!(ui.update(t.split, |w| w.set_collapsed(true)));
        ui.layout();
        assert_eq!(ui.bounds(t.first).map(|b| b.w()), Some(0.0));
        let sb = ui.bounds(t.split).expect("split");
        assert_eq!(ui.bounds(t.second), Some(sb));
        assert_eq!(ui.focused(), None, "focus left the hidden pane");
        assert!(ui.update(t.split, |w| w.set_collapsed(false)));
        ui.layout();
        assert!(ui.bounds(t.first).is_some_and(|b| b.w() > 0.0));
    }
}
