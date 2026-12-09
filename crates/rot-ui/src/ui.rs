//! The retained tree: nodes, layout pass, damage, paint pass, focus and
//! input routing. No Wayland here — the platform layer feeds input in and
//! takes damage, requests and events out, so all of this is testable
//! headless.

use std::any::Any;
use std::collections::VecDeque;

use rot_text::TextSystem;
use rot_theme::Tokens;

use crate::geom::{Bounds, Damage, PxRect, snap};
use crate::layout::{Arrange, Direction, FlexItem, Layout, flex, flex_content, grid};
use crate::paint::Painter;
use crate::theme::{LookOverride, Theme};
use crate::widget::{
    Access, Container, CursorShape, Cx, Event, Id, ImeState, Input, Key, KeyPress, PaintCx,
    Request, Widget, WidgetId,
};

/// App-wide restyling hook.
type AppStyle = Box<dyn Fn(&mut Theme)>;

struct Node {
    parent: Option<WidgetId>,
    children: Vec<WidgetId>,
    layout: Layout,
    look: Option<LookOverride>,
    widget: Box<dyn Widget>,
    bounds: Bounds,
    px: PxRect,
    /// Effective clip from scrolling ancestors (physical).
    clip: PxRect,
    measured: (f32, f32),
    /// Vertical scroll offset and content height (`Arrange::Scroll`).
    scroll: f32,
    content_h: f32,
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// One node as exported for accessibility.
#[derive(Clone, Debug)]
pub struct AccessNode {
    pub id: WidgetId,
    pub children: Vec<WidgetId>,
    pub access: Access,
    pub bounds: Bounds,
    pub focusable: bool,
}

/// Double/triple click detection window.
const MULTI_CLICK_MS: u32 = 400;
const MULTI_CLICK_PX: f32 = 4.0;

/// The widget tree of one surface.
pub struct Ui {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: WidgetId,
    theme: Theme,
    app_style: Option<AppStyle>,
    text: TextSystem,
    scale: f32,
    size: (f32, f32),
    rtl: bool,
    focus: Option<WidgetId>,
    hover: Option<WidgetId>,
    capture: Option<(WidgetId, u32)>,
    pointer: Option<(f32, f32)>,
    last_click: Option<(WidgetId, u32, f32, f32, u8)>,
    last_click_time: Option<u32>,
    window_focused: bool,
    events: VecDeque<Event>,
    requests: Vec<Request>,
    damage: Damage,
    needs_layout: bool,
    quit: bool,
    a11y_dirty: bool,
}

impl Ui {
    /// A tree with a background-painting column as root.
    pub fn new(tokens: &Tokens) -> Ui {
        Ui::with_text_system(tokens, TextSystem::new())
    }

    pub fn with_text_system(tokens: &Tokens, text: TextSystem) -> Ui {
        let mut ui = Ui {
            slots: Vec::new(),
            free: Vec::new(),
            root: WidgetId {
                index: 0,
                generation: 0,
            },
            theme: Theme::from_tokens(tokens),
            app_style: None,
            text,
            scale: 1.0,
            size: (0.0, 0.0),
            rtl: false,
            focus: None,
            hover: None,
            capture: None,
            pointer: None,
            last_click: None,
            last_click_time: None,
            window_focused: true,
            events: VecDeque::new(),
            requests: Vec::new(),
            damage: Damage::default(),
            needs_layout: true,
            quit: false,
            a11y_dirty: true,
        };
        ui.root = ui.insert(
            None,
            Box::new(Container::with_background()),
            Layout::column(),
        );
        ui
    }

    // ── tree ────────────────────────────────────────────────────────────

    fn insert(&mut self, parent: Option<WidgetId>, w: Box<dyn Widget>, layout: Layout) -> WidgetId {
        let node = Node {
            parent,
            children: Vec::new(),
            layout,
            look: None,
            widget: w,
            bounds: Bounds::default(),
            px: PxRect::default(),
            clip: PxRect::default(),
            measured: (0.0, 0.0),
            scroll: 0.0,
            content_h: 0.0,
        };
        let id = if let Some(i) = self.free.pop() {
            let s = &mut self.slots[i as usize];
            s.generation += 1;
            s.node = Some(node);
            WidgetId {
                index: i,
                generation: s.generation,
            }
        } else {
            self.slots.push(Slot {
                generation: 0,
                node: Some(node),
            });
            WidgetId {
                index: (self.slots.len() - 1) as u32,
                generation: 0,
            }
        };
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            pn.children.push(id);
        }
        self.needs_layout = true;
        self.a11y_dirty = true;
        id
    }

    fn node(&self, id: WidgetId) -> Option<&Node> {
        let s = self.slots.get(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_ref()
    }

    fn node_mut(&mut self, id: WidgetId) -> Option<&mut Node> {
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        s.node.as_mut()
    }

    pub fn root(&self) -> WidgetId {
        self.root
    }

    /// Add `w` as the last child of `parent`.
    pub fn add<W: Widget>(&mut self, parent: impl Into<WidgetId>, w: W, layout: Layout) -> Id<W> {
        Id::new(self.insert(Some(parent.into()), Box::new(w), layout))
    }

    /// Remove a node and its subtree.
    pub fn remove(&mut self, id: impl Into<WidgetId>) {
        let id = id.into();
        if id == self.root {
            return;
        }
        let Some(n) = self.node(id) else { return };
        let (parent, px) = (n.parent, n.px);
        if let Some(p) = parent
            && let Some(pn) = self.node_mut(p)
        {
            pn.children.retain(|c| *c != id);
        }
        self.damage.add(px);
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            if let Some(n) = self.slots[i.index as usize].node.take() {
                stack.extend(n.children);
                self.free.push(i.index);
            }
            for r in [&mut self.focus, &mut self.hover] {
                if *r == Some(i) {
                    *r = None;
                }
            }
            if self.capture.is_some_and(|(c, _)| c == i) {
                self.capture = None;
            }
        }
        self.needs_layout = true;
        self.a11y_dirty = true;
    }

    pub fn children(&self, id: impl Into<WidgetId>) -> &[WidgetId] {
        self.node(id.into()).map_or(&[], |n| &n.children)
    }

    pub fn get<W: Widget>(&self, id: Id<W>) -> Option<&W> {
        let any: &dyn Any = self.node(id.id)?.widget.as_ref();
        any.downcast_ref()
    }

    /// Mutable access; the node is re-measured and repainted.
    pub fn get_mut<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.needs_layout = true;
        self.a11y_dirty = true;
        let n = self.node_mut(id.id)?;
        let (px, clip) = (n.px, n.clip);
        self.damage.add(px.intersect(&clip));
        let n = self.node_mut(id.id)?;
        let any: &mut dyn Any = n.widget.as_mut();
        any.downcast_mut()
    }

    pub fn layout_of(&self, id: impl Into<WidgetId>) -> Option<Layout> {
        self.node(id.into()).map(|n| n.layout)
    }

    pub fn set_layout(&mut self, id: impl Into<WidgetId>, l: Layout) {
        if let Some(n) = self.node_mut(id.into()) {
            n.layout = l;
            self.needs_layout = true;
        }
    }

    /// Per-instance appearance change (behaviour untouched).
    pub fn set_look(&mut self, id: impl Into<WidgetId>, o: LookOverride) {
        let id = id.into();
        if let Some(n) = self.node_mut(id) {
            n.look = Some(o);
            self.needs_layout = true;
            self.damage_node(id);
        }
    }

    /// Logical bounds of a node from the last layout.
    pub fn bounds(&self, id: impl Into<WidgetId>) -> Option<Bounds> {
        self.node(id.into()).map(|n| n.bounds)
    }

    // ── theme, scale, size ──────────────────────────────────────────────

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn text_system(&mut self) -> &mut TextSystem {
        &mut self.text
    }

    /// Live theme change: everything is re-measured and repainted.
    pub fn set_tokens(&mut self, t: &Tokens) {
        self.theme = Theme::from_tokens(t);
        if let Some(f) = &self.app_style {
            f(&mut self.theme);
        }
        self.invalidate_all();
    }

    /// App-wide restyling, re-applied after every token change.
    pub fn set_app_style(&mut self, f: impl Fn(&mut Theme) + 'static) {
        f(&mut self.theme);
        self.app_style = Some(Box::new(f));
        self.invalidate_all();
    }

    /// Mirror rows for right-to-left locales.
    pub fn set_rtl(&mut self, rtl: bool) {
        if self.rtl != rtl {
            self.rtl = rtl;
            self.invalidate_all();
        }
    }

    fn invalidate_all(&mut self) {
        for s in &mut self.slots {
            if let Some(n) = &mut s.node {
                n.widget.invalidate();
            }
        }
        self.needs_layout = true;
        self.a11y_dirty = true;
        self.damage_all();
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Logical size of the surface.
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// Physical buffer size for the current size and scale.
    pub fn buffer_size(&self) -> (u32, u32) {
        let p = snap(Bounds::from_size(self.size.0, self.size.1), self.scale);
        (p.w().max(1) as u32, p.h().max(1) as u32)
    }

    /// New logical size and/or scale; repaints everything.
    pub fn resize(&mut self, w: f32, h: f32, scale: f32) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        if (w, h) == self.size && scale == self.scale {
            return;
        }
        if scale != self.scale {
            for s in &mut self.slots {
                if let Some(n) = &mut s.node {
                    n.widget.invalidate();
                }
            }
        }
        self.size = (w, h);
        self.scale = scale;
        self.needs_layout = true;
        self.damage_all();
    }

    fn full_px(&self) -> PxRect {
        let (w, h) = self.buffer_size();
        PxRect::new(0, 0, w as i32, h as i32)
    }

    pub fn damage_all(&mut self) {
        let r = self.full_px();
        self.damage.add(r);
    }

    fn damage_node(&mut self, id: WidgetId) {
        if let Some(n) = self.node(id) {
            let r = n.px.intersect(&n.clip);
            self.damage.add(r);
        }
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty() || self.needs_layout
    }

    /// Take the accumulated damage (physical, clipped to the surface).
    pub fn take_damage(&mut self) -> Vec<PxRect> {
        self.layout();
        let full = self.full_px();
        self.damage.clip_to(full);
        self.damage.take()
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    // ── layout ──────────────────────────────────────────────────────────

    /// Intrinsic size of the whole tree at a given width (for surfaces that
    /// size to content, like the launcher).
    pub fn preferred_size(&mut self, max_w: Option<f32>) -> (f32, f32) {
        let root = self.root;
        self.measure(root, max_w)
    }

    /// Run layout if anything changed. Nodes whose snapped box moved are
    /// damaged at their old and new position.
    pub fn layout(&mut self) {
        if !self.needs_layout {
            return;
        }
        self.needs_layout = false;
        let root = self.root;
        let (w, h) = self.size;
        self.measure(root, Some(w));
        let clip = self.full_px();
        self.arrange(root, Bounds::from_size(w, h), clip);
        self.a11y_dirty = true;
    }

    fn cx_parts(&mut self, id: WidgetId) -> Option<(&mut Box<dyn Widget>, Cx<'_>)> {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        let n = s.node.as_mut()?;
        let cx = Cx {
            theme: &self.theme,
            text: &mut self.text,
            scale: self.scale,
            bounds: n.bounds,
            id,
            focused,
            hovered,
            look: n.look.as_ref(),
            events: &mut self.events,
            requests: &mut self.requests,
            repaint: false,
            relayout: false,
            focus_me: false,
        };
        Some((&mut n.widget, cx))
    }

    fn measure(&mut self, id: WidgetId, max_w: Option<f32>) -> (f32, f32) {
        let Some(n) = self.node(id) else {
            return (0.0, 0.0);
        };
        let l = n.layout;
        let children = n.children.clone();
        let m = &self.theme.metrics;
        let (px_, py) = (l.pad_x.resolve(m), l.pad_y.resolve(m));
        let gap = l.gap.resolve(m);
        let fixed_w = match l.width {
            crate::layout::Size::Px(v) => Some(v),
            crate::layout::Size::Auto => None,
        };
        let avail = fixed_w
            .or(max_w)
            .map(|w| (w.min(l.max_w) - 2.0 * px_).max(0.0));
        let own = match self.cx_parts(id) {
            Some((w, mut cx)) => w.measure(&mut cx, avail),
            None => (0.0, 0.0),
        };
        let content = if children.is_empty() {
            (0.0, 0.0)
        } else {
            match l.arrange {
                Arrange::Flex | Arrange::Scroll => {
                    let dir = if l.arrange == Arrange::Scroll {
                        Direction::Column
                    } else {
                        l.direction
                    };
                    let child_w = if dir == Direction::Column {
                        avail
                    } else {
                        None
                    };
                    let sizes: Vec<_> =
                        children.iter().map(|c| self.measure(*c, child_w)).collect();
                    flex_content(dir, &sizes, gap)
                }
                Arrange::Grid { columns } => {
                    let cols = usize::from(columns.max(1));
                    let cw = avail.map(|a| ((a - gap * (cols - 1) as f32) / cols as f32).max(0.0));
                    let sizes: Vec<_> = children.iter().map(|c| self.measure(*c, cw)).collect();
                    let col_w = sizes.iter().map(|s| s.0).fold(0.0, f32::max);
                    let rows: f32 = sizes
                        .chunks(cols)
                        .map(|r| r.iter().map(|s| s.1).fold(0.0, f32::max))
                        .sum();
                    let nrows = sizes.len().div_ceil(cols);
                    (
                        col_w * cols as f32 + gap * (cols - 1) as f32,
                        rows + gap * nrows.saturating_sub(1) as f32,
                    )
                }
            }
        };
        let w = own.0.max(content.0) + 2.0 * px_;
        let h = own.1.max(content.1) + 2.0 * py;
        let size = l.constrain(w, h);
        if let Some(n) = self.node_mut(id) {
            n.measured = size;
        }
        size
    }

    fn arrange(&mut self, id: WidgetId, b: Bounds, clip: PxRect) {
        let scale = self.scale;
        let rtl = self.rtl;
        let m = self.theme.metrics;
        let Some(n) = self.node_mut(id) else { return };
        let old = n.px.intersect(&n.clip);
        n.bounds = b;
        n.px = snap(b, scale);
        n.clip = clip;
        let new = n.px.intersect(&clip);
        let l = n.layout;
        let children = n.children.clone();
        let scroll = n.scroll;
        if old != new {
            self.damage.add(old);
            self.damage.add(new);
        }
        if children.is_empty() {
            return;
        }
        let inner = b.inset(l.pad_x.resolve(&m), l.pad_y.resolve(&m));
        let gap = l.gap.resolve(&m);
        let items: Vec<(FlexItem, (f32, f32))> = children
            .iter()
            .map(|c| {
                let cn = self.node(*c).expect("child exists");
                let cl = cn.layout;
                let (mw, mh) = cn.measured;
                let dir = if l.arrange == Arrange::Scroll {
                    Direction::Column
                } else {
                    l.direction
                };
                let it = match dir {
                    Direction::Row => FlexItem {
                        main: mw,
                        cross: mh,
                        grow: cl.grow,
                        shrink: cl.shrink,
                        min_main: cl.min_w,
                        max_main: cl.max_w,
                        align: cl.align_self.unwrap_or(l.align),
                    },
                    Direction::Column => FlexItem {
                        main: mh,
                        cross: mw,
                        grow: cl.grow,
                        shrink: cl.shrink,
                        min_main: cl.min_h,
                        max_main: cl.max_h,
                        align: cl.align_self.unwrap_or(l.align),
                    },
                };
                (it, (mw, mh))
            })
            .collect();
        let (rects, child_clip) = match l.arrange {
            Arrange::Flex => (
                flex(
                    l.direction,
                    &items.iter().map(|i| i.0).collect::<Vec<_>>(),
                    inner,
                    gap,
                    l.justify,
                    rtl,
                ),
                clip,
            ),
            Arrange::Scroll => {
                let fl: Vec<FlexItem> = items
                    .iter()
                    .map(|i| FlexItem {
                        grow: 0.0,
                        shrink: 0.0,
                        ..i.0
                    })
                    .collect();
                let content_h =
                    fl.iter().map(|i| i.main).sum::<f32>() + gap * (fl.len() - 1) as f32;
                let max_scroll = (content_h - inner.h()).max(0.0);
                let s = scroll.clamp(0.0, max_scroll);
                if let Some(n) = self.node_mut(id) {
                    n.scroll = s;
                    n.content_h = content_h;
                }
                let area = Bounds::new(
                    inner.x0,
                    inner.y0 - s,
                    inner.x1,
                    inner.y0 - s + content_h.max(inner.h()),
                );
                (
                    flex(Direction::Column, &fl, area, gap, l.justify, rtl),
                    clip.intersect(&snap(inner, scale)),
                )
            }
            Arrange::Grid { columns } => (
                grid(
                    usize::from(columns.max(1)),
                    &items.iter().map(|i| i.1.1).collect::<Vec<_>>(),
                    inner,
                    gap,
                    rtl,
                ),
                clip,
            ),
        };
        for (c, r) in children.iter().zip(rects) {
            self.arrange(*c, r, child_clip);
        }
    }

    // ── painting ────────────────────────────────────────────────────────

    /// Repaint `region` (physical rects) into `painter`. Call
    /// [`Ui::take_damage`] first to know what changed.
    pub fn paint(&mut self, painter: &mut Painter<'_>, region: &[PxRect]) {
        self.layout();
        for r in region {
            let root = self.root;
            self.paint_node(painter, root, *r);
        }
    }

    fn paint_node(&mut self, painter: &mut Painter<'_>, id: WidgetId, region: PxRect) {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let pressed = self.capture.is_some_and(|(c, _)| c == id);
        let window_focused = self.window_focused;
        let scale = self.scale;
        let Some(s) = self.slots.get_mut(id.index as usize) else {
            return;
        };
        let Some(n) = s.node.as_mut() else { return };
        let clip = n.clip.intersect(&region);
        if clip.is_empty() || !n.px.intersects(&clip) {
            return;
        }
        painter.set_clip(clip);
        let mut cx = PaintCx {
            painter,
            theme: &self.theme,
            text: &mut self.text,
            scale,
            bounds: n.bounds,
            px: n.px,
            focused,
            hovered,
            pressed,
            window_focused,
            look: n.look.as_ref(),
        };
        n.widget.paint(&mut cx);
        let children = n.children.clone();
        for c in children {
            self.paint_node(painter, c, region);
        }
    }

    // ── focus ───────────────────────────────────────────────────────────

    pub fn focused(&self) -> Option<WidgetId> {
        self.focus
    }

    /// Focusable nodes in tree order.
    fn focus_chain(&self) -> Vec<WidgetId> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if n.widget.focusable() && !n.px.intersect(&n.clip).is_empty() {
                    out.push(id);
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    pub fn set_focus(&mut self, id: Option<WidgetId>) {
        if self.focus == id {
            return;
        }
        if let Some(old) = self.focus.take() {
            self.deliver(old, &Input::FocusOut);
            self.damage_node(old);
        }
        self.focus = id;
        if let Some(new) = id {
            self.deliver(new, &Input::FocusIn);
            self.damage_node(new);
            self.scroll_into_view(new);
        }
        self.a11y_dirty = true;
    }

    /// Move focus along the chain (`forward` = Tab). Returns false when the
    /// chain is empty.
    pub fn focus_next(&mut self, forward: bool) -> bool {
        self.layout();
        let chain = self.focus_chain();
        if chain.is_empty() {
            return false;
        }
        let pos = self.focus.and_then(|f| chain.iter().position(|c| *c == f));
        let next = match (pos, forward) {
            (None, true) => 0,
            (None, false) => chain.len() - 1,
            (Some(i), true) => (i + 1) % chain.len(),
            (Some(i), false) => (i + chain.len() - 1) % chain.len(),
        };
        self.set_focus(Some(chain[next]));
        true
    }

    fn scroll_into_view(&mut self, id: WidgetId) {
        let Some(b) = self.node(id).map(|n| n.bounds) else {
            return;
        };
        let mut p = self.node(id).and_then(|n| n.parent);
        let m = self.theme.metrics;
        while let Some(pid) = p {
            let Some(pn) = self.node(pid) else { return };
            if pn.layout.arrange == Arrange::Scroll {
                let inner = pn
                    .bounds
                    .inset(pn.layout.pad_x.resolve(&m), pn.layout.pad_y.resolve(&m));
                let mut s = pn.scroll;
                if b.y0 < inner.y0 {
                    s -= inner.y0 - b.y0;
                } else if b.y1 > inner.y1 {
                    s += b.y1 - inner.y1;
                }
                if s != pn.scroll {
                    let pn = self.node_mut(pid).expect("exists");
                    pn.scroll = s.max(0.0);
                    self.needs_layout = true;
                }
                return;
            }
            p = pn.parent;
        }
    }

    /// The surface gained or lost keyboard focus (focus rings follow).
    pub fn set_window_focused(&mut self, f: bool) {
        if self.window_focused != f {
            self.window_focused = f;
            if let Some(id) = self.focus {
                self.damage_node(id);
            }
        }
    }

    // ── input ───────────────────────────────────────────────────────────

    /// Deliver input to one widget and apply what it asked for.
    fn deliver(&mut self, id: WidgetId, ev: &Input) -> bool {
        let Some((w, mut cx)) = self.cx_parts(id) else {
            return false;
        };
        let used = w.input(&mut cx, ev);
        let (repaint, relayout, focus_me) = (cx.repaint, cx.relayout, cx.focus_me);
        if relayout {
            self.needs_layout = true;
            self.a11y_dirty = true;
        }
        if repaint || relayout {
            self.damage_node(id);
            self.a11y_dirty = true;
        }
        if focus_me {
            self.set_focus(Some(id));
        }
        used
    }

    fn hit(&self, x: f32, y: f32) -> Option<WidgetId> {
        let p = (
            (x * self.scale).floor() as i32,
            (y * self.scale).floor() as i32,
        );
        let inside = |n: &Node| {
            let r = n.px.intersect(&n.clip);
            p.0 >= r.x0 && p.0 < r.x1 && p.1 >= r.y0 && p.1 < r.y1
        };
        let mut cur = self.root;
        if !self.node(cur).is_some_and(inside) {
            return None;
        }
        'down: loop {
            let n = self.node(cur)?;
            for c in n.children.iter().rev() {
                if self.node(*c).is_some_and(inside) {
                    cur = *c;
                    continue 'down;
                }
            }
            return Some(cur);
        }
    }

    /// Cursor shape for the hovered widget.
    pub fn cursor(&self) -> CursorShape {
        self.hover
            .and_then(|h| self.node(h))
            .map_or(CursorShape::Default, |n| n.widget.cursor())
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.layout();
        self.pointer = Some((x, y));
        if let Some((c, _)) = self.capture {
            self.deliver(c, &Input::PointerMove { x, y });
            return;
        }
        let h = self.hit(x, y);
        if h != self.hover {
            if let Some(old) = self.hover {
                self.deliver(old, &Input::PointerLeave);
                self.damage_node(old);
            }
            self.hover = h;
            if let Some(new) = h {
                self.deliver(new, &Input::PointerEnter);
                self.damage_node(new);
            }
        }
        if let Some(h) = h {
            self.deliver(h, &Input::PointerMove { x, y });
        }
    }

    pub fn pointer_leave(&mut self) {
        self.pointer = None;
        if self.capture.is_none()
            && let Some(old) = self.hover.take()
        {
            self.deliver(old, &Input::PointerLeave);
            self.damage_node(old);
        }
    }

    /// Button press/release at the last pointer position. `time_ms` is the
    /// event timestamp (for double clicks).
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time_ms: u32) {
        self.layout();
        let Some((x, y)) = self.pointer else { return };
        if pressed {
            if self.capture.is_some() {
                return;
            }
            let Some(t) = self.hit(x, y) else { return };
            let repeat = matches!(self.last_click, Some((lt, lb, lx, ly, _))
                if lt == t
                    && lb == button
                    && (x - lx).abs() <= MULTI_CLICK_PX
                    && (y - ly).abs() <= MULTI_CLICK_PX)
                && self.click_time_ok(time_ms);
            let count = match self.last_click {
                Some((.., n)) if repeat => (n + 1).min(3),
                _ => 1,
            };
            self.last_click = Some((t, button, x, y, count));
            self.last_click_time = Some(time_ms);
            self.capture = Some((t, button));
            if self.node(t).is_some_and(|n| n.widget.focusable()) {
                self.set_focus(Some(t));
            }
            self.damage_node(t);
            self.deliver(
                t,
                &Input::Press {
                    button,
                    x,
                    y,
                    count,
                },
            );
        } else if let Some((c, b)) = self.capture
            && b == button
        {
            self.capture = None;
            let inside = self.hit(x, y) == Some(c);
            self.damage_node(c);
            self.deliver(
                c,
                &Input::Release {
                    button,
                    x,
                    y,
                    inside,
                },
            );
            // Hover may have changed while captured.
            self.pointer_move(x, y);
        }
    }

    /// Scroll at the pointer. Bubbles from the hovered widget to the first
    /// ancestor that consumes it; scroll areas consume vertical scrolling.
    pub fn scroll(&mut self, dx: f32, dy: f32, steps120_x: i32, steps120_y: i32) {
        self.layout();
        let Some((x, y)) = self.pointer else { return };
        let mut cur = self.hit(x, y);
        let ev = Input::Scroll {
            dx,
            dy,
            steps120_x,
            steps120_y,
        };
        let step = self.theme.metrics.control_h * 3.0;
        while let Some(id) = cur {
            if self.deliver(id, &ev) {
                return;
            }
            let Some(n) = self.node_mut(id) else { return };
            if n.layout.arrange == Arrange::Scroll && dy != 0.0 {
                let delta = if steps120_y != 0 {
                    step * steps120_y as f32 / 120.0
                } else {
                    dy
                };
                n.scroll = (n.scroll + delta).max(0.0);
                self.needs_layout = true;
                return;
            }
            cur = n.parent;
        }
    }

    /// Keyboard input after the application's own key handling: the
    /// focused widget first, then Tab/Shift+Tab focus movement, then Escape
    /// as [`Event::Cancel`]; anything left becomes [`Event::Key`].
    pub fn key(&mut self, k: KeyPress) {
        self.layout();
        if let Some(f) = self.focus
            && self.deliver(f, &Input::Key(k.clone()))
        {
            return;
        }
        match k.key {
            Key::Tab if !k.mods.ctrl && !k.mods.alt && self.focus_next(!k.mods.shift) => {}
            Key::Escape if k.mods == crate::widget::Mods::default() => {
                self.events.push_back(Event::Cancel)
            }
            _ => self.events.push_back(Event::Key(k)),
        }
    }

    /// Deliver clipboard text requested via [`Request::Paste`].
    pub fn paste(&mut self, target: WidgetId, text: String) {
        self.deliver(target, &Input::Paste(text));
    }

    /// Input-method input for the focused widget.
    pub fn ime_input(&mut self, ev: Input) {
        if let Some(f) = self.focus {
            self.deliver(f, &ev);
        }
    }

    /// IME state of the focused widget (caret rect in window coordinates).
    pub fn ime(&self) -> Option<ImeState> {
        self.focus
            .and_then(|f| self.node(f))
            .and_then(|n| n.widget.ime())
    }

    /// Tell the application the surface was closed.
    pub fn close_requested(&mut self) {
        self.events.push_back(Event::CloseRequested);
    }

    // ── accessibility ───────────────────────────────────────────────────

    /// Whether the accessibility tree changed since the last export.
    pub fn take_access_dirty(&mut self) -> bool {
        std::mem::take(&mut self.a11y_dirty)
    }

    /// Export the tree for accessibility (pre-order, root first).
    pub fn access_tree(&mut self) -> Vec<AccessNode> {
        self.layout();
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                out.push(AccessNode {
                    id,
                    children: n.children.clone(),
                    access: n.widget.access(),
                    bounds: n.bounds,
                    focusable: n.widget.focusable(),
                });
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    /// Assistive technology asked to activate a widget: it gets the
    /// keyboard activation (Space), the one path every control implements.
    pub fn activate(&mut self, id: WidgetId) {
        if self.node(id).is_some() {
            self.deliver(id, &Input::Key(KeyPress::new(Key::Space)));
        }
    }

    fn click_time_ok(&self, t: u32) -> bool {
        self.last_click_time
            .is_some_and(|lt| t.wrapping_sub(lt) <= MULTI_CLICK_MS)
    }
}
