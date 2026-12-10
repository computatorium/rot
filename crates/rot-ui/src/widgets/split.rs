use crate::geom::{Bounds, PxRect, px, snap};
use crate::layout::{Align, Arrange, Direction, Layout, Size, Space};
use crate::theme::{Metrics, WidthClass};
use crate::widget::{
    Access, BUTTON_LEFT, Chrome, CursorShape, Cx, Event, Input, Key, KeyPress, MeasureCx, Mods,
    PaintCx, Role, Widget,
};

const SIDE_ICON: &str = "sidebar";

pub(super) fn toggle_width(m: &Metrics) -> f32 {
    m.icon_sm + 2.0 * m.xs
}

pub(super) fn paint_toggle(cx: &mut PaintCx<'_, '_>, area: Bounds, hover: bool, active: bool) {
    let m = cx.theme.metrics;
    let area = snap(area, cx.scale);
    if area.is_empty() {
        return;
    }
    let look = cx.look(&cx.theme.toolbar);
    if hover && let Some(bg) = look.bg_hover {
        cx.painter.fill(area, bg);
    }
    let side = px(m.icon_sm, cx.scale);
    let inset = px(m.xs, cx.scale);
    let x = area.x0 + (area.w() - side) / 2;
    let dest = PxRect::new(x, area.y0 + inset, x + side, area.y0 + inset + side);
    let fg = if active { look.fg } else { look.muted };
    if let Some(img) = cx.icon(SIDE_ICON, side.max(1) as u32) {
        cx.painter.image(&img, dest, Some(fg));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    #[default]
    First,
    Second,
}

fn anchored_mins(anchor: Pane, min: (f32, f32)) -> (f32, f32) {
    match anchor {
        Pane::First => min,
        Pane::Second => (min.1, min.0),
    }
}

fn first_len(anchor: Pane, position: f32, total: f32, min: (f32, f32), grab: f32) -> f32 {
    let size = clamp_position(position, total, anchored_mins(anchor, min), grab);
    match anchor {
        Pane::First => size,
        Pane::Second => (total - grab - size).max(0.0),
    }
}

fn position_for(anchor: Pane, first: f32, total: f32, grab: f32) -> f32 {
    match anchor {
        Pane::First => first.max(0.0),
        Pane::Second => (total - grab - first).max(0.0),
    }
}

fn clamp_position(position: f32, total: f32, min: (f32, f32), grab: f32) -> f32 {
    let p = if position.is_finite() { position } else { 0.0 };
    let hi = (total - grab - min.1).max(min.0);
    p.clamp(min.0, hi).max(0.0)
}

pub struct SplitPane {
    dir: Direction,
    anchor: Pane,
    position: f32,
    min: (f32, f32),
    collapsed: bool,
    adaptive: bool,
    drawer: bool,
    narrow: bool,

    grab: f32,
    strip: f32,
    strip_hover: bool,

    drag: Option<f32>,
    hover: bool,
}

impl SplitPane {
    pub fn new(dir: Direction) -> SplitPane {
        SplitPane {
            dir,
            anchor: Pane::First,
            position: 0.0,
            min: (0.0, 0.0),
            collapsed: false,
            adaptive: false,
            drawer: false,
            narrow: false,
            grab: 0.0,
            strip: 0.0,
            strip_hover: false,
            drag: None,
            hover: false,
        }
    }

    pub fn side(m: &Metrics) -> SplitPane {
        SplitPane::new(Direction::Row)
            .position(m.sidebar_w)
            .min(m.sidebar_min_w, m.pane_min_w)
            .adaptive()
    }

    pub fn adaptive(mut self) -> SplitPane {
        self.adaptive = true;
        self
    }

    pub fn position(mut self, p: f32) -> SplitPane {
        self.position = p.max(0.0);
        self
    }

    pub fn fixed(mut self, pane: Pane) -> SplitPane {
        self.anchor = pane;
        self
    }

    pub fn min(mut self, first: f32, second: f32) -> SplitPane {
        self.min = (first.max(0.0), second.max(0.0));
        self
    }
    pub fn collapsed(mut self, c: bool) -> SplitPane {
        self.collapsed = c;
        self
    }

    pub fn get_position(&self) -> f32 {
        self.position
    }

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

    pub fn set_collapsed(&mut self, c: bool) -> bool {
        let changed = c != self.collapsed;
        self.collapsed = c;
        if c {
            self.drag = None;
            self.hover = false;
        }
        if self.narrow {
            self.drawer = !c;
        }
        changed
    }

    pub fn is_drawer_open(&self) -> bool {
        self.narrow && self.drawer
    }

    pub fn set_drawer(&mut self, open: bool) -> bool {
        let changed = self.narrow && open != self.drawer;
        if self.narrow {
            self.drawer = open;
        }
        changed
    }

    fn side_shown(&self) -> bool {
        if self.narrow {
            self.drawer
        } else {
            !self.collapsed
        }
    }

    fn strip_rect(&self, b: Bounds, rtl: bool) -> Bounds {
        if rtl {
            Bounds::new(b.x1 - self.strip, b.y0, b.x1, b.y1)
        } else {
            Bounds::new(b.x0, b.y0, b.x0 + self.strip, b.y1)
        }
    }

    fn divider(&self, b: Bounds, rtl: bool) -> Bounds {
        if self.collapsed || self.narrow {
            return Bounds::default();
        }
        let grab = self.grab;
        let p = first_len(self.anchor, self.position, self.total(b), self.min, grab);
        match self.dir {
            Direction::Row if !rtl => Bounds::new(b.x0 + p, b.y0, b.x0 + p + grab, b.y1),
            Direction::Row => Bounds::new(b.x1 - p - grab, b.y0, b.x1 - p, b.y1),
            Direction::Column => Bounds::new(b.x0, b.y0 + p, b.x1, b.y0 + p + grab),
        }
    }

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

impl SplitPane {
    fn paint_strip(&mut self, cx: &mut PaintCx<'_, '_>) {
        let area = self.strip_rect(cx.bounds, cx.rtl);
        paint_toggle(cx, area, self.strip_hover, self.drawer);
    }

    fn handle_strip(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let strip = self.strip_rect(cx.bounds, cx.rtl);
        match ev {
            Input::PointerMove { x, y } => {
                let on = strip.contains(*x, *y);
                if on != self.strip_hover {
                    self.strip_hover = on;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                if self.strip_hover {
                    self.strip_hover = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if strip.contains(*x, *y) => {
                self.toggle_drawer(cx);
                true
            }
            Input::Key(k) if self.drawer && k.key == Key::Escape && k.mods == Mods::default() => {
                self.toggle_drawer(cx);
                true
            }
            _ => false,
        }
    }

    fn toggle_drawer(&mut self, cx: &mut Cx<'_>) {
        self.drawer = !self.drawer;
        cx.relayout();
        cx.repaint();
    }
}

impl Widget for SplitPane {
    fn chrome(&mut self, cx: &mut MeasureCx<'_>) -> Chrome {
        let m = cx.theme.metrics;
        self.grab = m.sm;
        let narrow = self.adaptive && cx.width != WidthClass::Regular;
        if narrow != self.narrow {
            self.narrow = narrow;
            self.drawer = false;
            self.strip_hover = false;
            self.hover = false;
            self.drag = None;
        }
        self.strip = if narrow { toggle_width(&m) } else { 0.0 };
        let along = if self.collapsed || self.adaptive {
            self.min.1
        } else {
            self.min.0 + self.grab + self.min.1
        };
        let inset = match (self.strip > 0.0, cx.rtl) {
            (false, _) => [0.0; 4],
            (true, false) => [self.strip, 0.0, 0.0, 0.0],
            (true, true) => [0.0, 0.0, self.strip, 0.0],
        };
        Chrome {
            inset,
            min: match self.dir {
                Direction::Row => (along, 0.0),
                Direction::Column => (0.0, along),
            },
        }
    }

    fn arrange(&self, own: &mut Layout) {
        own.arrange = Arrange::Flex;
        own.direction = self.dir;
        own.align = Align::Stretch;
        own.wrap = false;
        own.gap = Space::Px(if self.collapsed || self.narrow {
            0.0
        } else {
            self.grab
        });
    }

    fn child_layout(&self, index: usize, child: &mut Layout) {
        let (pane, min) = match index {
            0 => (Pane::First, self.min.0),
            1 => (Pane::Second, self.min.1),
            _ => return,
        };
        if self.narrow {
            child.width = Size::Px(0.0);
            child.height = Size::Px(0.0);
            child.grow = 1.0;
            child.shrink = 1.0;
            child.min_w = 0.0;
            child.min_h = 0.0;
            return;
        }
        let fixed = pane == self.anchor;
        let len = Size::Px(if fixed { self.position } else { 0.0 });
        child.grow = if fixed { 0.0 } else { 1.0 };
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
        match index {
            0 => self.side_shown(),
            _ => !(self.narrow && self.drawer),
        }
    }

    fn cycles_panes(&self) -> bool {
        true
    }

    fn wants_global_keys(&self) -> bool {
        self.adaptive
    }

    fn global_key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        if !self.narrow || k.key != Key::F(9) || k.mods != Mods::default() {
            return false;
        }
        self.toggle_drawer(cx);
        true
    }

    fn child_picked(&mut self, cx: &mut Cx<'_>) {
        if self.narrow && self.drawer {
            self.toggle_drawer(cx);
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        if self.narrow {
            self.paint_strip(cx);
            return;
        }
        if self.collapsed {
            return;
        }
        let d = self.divider(cx.bounds, cx.rtl);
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
        if self.narrow {
            return self.handle_strip(cx, ev);
        }
        let d = self.divider(cx.bounds, rtl);
        match ev {
            Input::PointerMove { x, y } => {
                if let Some(grab) = self.drag {
                    let total = self.total(cx.bounds);
                    let first = self.along(cx.bounds, rtl, *x, *y) - grab;
                    let p = clamp_position(
                        position_for(self.anchor, first, total, self.grab),
                        total,
                        anchored_mins(self.anchor, self.min),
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
                let total = self.total(cx.bounds);
                let first = first_len(self.anchor, self.position, total, self.min, self.grab);
                self.drag = Some(self.along(cx.bounds, rtl, *x, *y) - first);
                self.position = position_for(self.anchor, first, total, self.grab);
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
