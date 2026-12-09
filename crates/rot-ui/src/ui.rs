//! The retained tree: nodes, layout pass, damage, paint pass, focus and
//! input routing. No Wayland here — the platform layer feeds input in and
//! takes damage, requests and events out, so all of this is testable
//! headless.

use std::any::Any;
use std::cell::{Ref, RefMut};
use std::collections::VecDeque;
use std::rc::Rc;

use rot_base::stats::{self, Stat};
use rot_text::TextSystem;
use rot_theme::Tokens;

use crate::dialog::{DialogId, DialogSpec};
use crate::env::Env;
use crate::geom::{Bounds, Damage, PxRect, px, snap};
use crate::image::IconKey;
use crate::layout::{
    Align, Arrange, Direction, FlexItem, Layout, flex, flex_content, grid, overlay as overlay_rects,
};
use crate::paint::Painter;
use crate::popup::PopupResult;
use crate::scrollbar::{self, Part, Thumb};
use crate::shortcut::{Scope, ShortcutError, Shortcuts};
use crate::theme::{Look, LookOverride, Metrics, Theme};
use crate::video::VideoPlace;
use crate::widget::{
    Access, BUTTON_LEFT, Container, CursorShape, Cx, Event, Id, ImeState, Input, Key, KeyPress,
    PaintCx, Request, SurfaceRequest, Widget, WidgetId,
};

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
    /// Scroll offset and content height the scrollbar was last damaged for.
    bar_state: (f32, f32),
    tooltip: Option<String>,
    /// Takes no input and paints muted (with its subtree).
    disabled: bool,
    /// Form field name ([`Ui::set_name`], dialog results).
    name: Option<String>,
    /// Takes no space and is not painted, hit, focused or exported.
    hidden: bool,
    /// MIME types dropped data may have, most wanted first
    /// ([`Ui::accept_drops`]).
    drops: Vec<String>,
}

/// The environment borrows one top-level pass (layout, paint, one input
/// call) holds while widgets run.
///
/// Invariant (core plan I1): taken once per pass by a top-level `Ui`
/// method, never nested and never held across an `App` callback. If the
/// environment is already borrowed the pass is skipped and
/// [`Stat::EnvReentry`] counted.
struct Guards<'e> {
    theme: Ref<'e, Theme>,
    text: RefMut<'e, TextSystem>,
}

impl<'e> Guards<'e> {
    fn take(env: &'e Env) -> Option<Guards<'e>> {
        match (env.text.try_borrow_mut(), env.theme_cell().try_borrow()) {
            (Ok(text), Ok(theme)) => Some(Guards { theme, text }),
            _ => {
                stats::count(Stat::EnvReentry);
                None
            }
        }
    }
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// A scroll area's bar: strip, thumb (physical px) and what drives it.
struct Bar {
    strip: PxRect,
    thumb: Thumb,
    clip: PxRect,
    look: Look,
    viewport: f32,
    max_offset: f32,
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
    /// The thread's shared environment (text system, theme, images).
    env: Rc<Env>,
    /// The [`Env::epoch`] this tree was last laid out under.
    seen_epoch: u64,
    /// The [`crate::image::ImageStore::generation`] already acted on.
    seen_images: u64,
    /// Widgets that painted a fallback for an icon still loading; damaged
    /// when it arrives.
    waiting: Vec<(WidgetId, IconKey)>,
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
    visible: bool,
    /// Last reported (fullscreen, maximized).
    window_state: (bool, bool),
    mods: crate::widget::Mods,
    events: VecDeque<Event>,
    requests: Vec<Request>,
    surfaces: Vec<SurfaceRequest>,
    /// Widgets that asked for popups (closed again when they are removed).
    popup_owners: Vec<WidgetId>,
    shortcuts: Shortcuts,
    /// Widgets offered every key first ([`Widget::wants_global_keys`]).
    global_keys: Vec<WidgetId>,
    /// Video widgets ([`Widget::native_surface`]) and where each was last
    /// placed.
    native: Vec<(WidgetId, Option<VideoPlace>)>,
    next_dialog: u32,
    /// App context of open dialogs ([`Ui::open_dialog_tagged`]).
    dialog_tags: Vec<(DialogId, Box<dyn Any>)>,
    /// The menu opened with [`Ui::open_menu_at`].
    app_menu: Option<crate::widgets::Menu>,
    /// A scroll-area scrollbar thumb being dragged: node and grab offset.
    sb_drag: Option<(WidgetId, i32)>,
    damage: Damage,
    needs_layout: bool,
    quit: bool,
    a11y_dirty: bool,
}

impl Ui {
    /// A tree with a background-painting column as root.
    pub fn new(tokens: &Tokens) -> Ui {
        Ui::with_env(Env::for_tokens(tokens))
    }

    /// A tree over an existing environment.
    fn with_env(env: Rc<Env>) -> Ui {
        let seen_epoch = env.epoch();
        let seen_images = env.images.try_borrow().map_or(0, |i| i.generation());
        let mut ui = Ui {
            slots: Vec::new(),
            free: Vec::new(),
            root: WidgetId {
                index: 0,
                generation: 0,
            },
            env,
            seen_epoch,
            seen_images,
            waiting: Vec::new(),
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
            visible: true,
            window_state: (false, false),
            mods: crate::widget::Mods::default(),
            events: VecDeque::new(),
            requests: Vec::new(),
            surfaces: Vec::new(),
            popup_owners: Vec::new(),
            shortcuts: Shortcuts::default(),
            global_keys: Vec::new(),
            native: Vec::new(),
            next_dialog: 1,
            dialog_tags: Vec::new(),
            app_menu: None,
            sb_drag: None,
            damage: Damage::default(),
            needs_layout: true,
            quit: false,
            a11y_dirty: true,
        };
        ui.root = ui.insert_node(
            None,
            None,
            Box::new(Container::with_background()),
            Layout::column(),
        );
        ui
    }

    // ── tree ────────────────────────────────────────────────────────────

    fn insert_node(
        &mut self,
        parent: Option<WidgetId>,
        index: Option<usize>,
        w: Box<dyn Widget>,
        layout: Layout,
    ) -> WidgetId {
        let global = w.wants_global_keys();
        let native = w.native_surface();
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
            bar_state: (0.0, 0.0),
            tooltip: None,
            disabled: false,
            name: None,
            hidden: false,
            drops: Vec::new(),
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
            let at = index.map_or(pn.children.len(), |i| i.min(pn.children.len()));
            pn.children.insert(at, id);
        }
        if global {
            self.global_keys.push(id);
        }
        if native {
            self.native.push((id, None));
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
        Id::new(self.insert_node(Some(parent.into()), None, Box::new(w), layout))
    }

    /// Add `w` as child number `index` of `parent` (the end when `index` is
    /// past it): a page inserted at the position of its new tab.
    pub fn insert<W: Widget>(
        &mut self,
        parent: impl Into<WidgetId>,
        index: usize,
        w: W,
        layout: Layout,
    ) -> Id<W> {
        Id::new(self.insert_node(Some(parent.into()), Some(index), Box::new(w), layout))
    }

    /// Remove a node and its subtree.
    pub fn remove(&mut self, id: impl Into<WidgetId>) {
        let id = id.into();
        if id == self.root {
            return;
        }
        let Some(n) = self.node(id) else { return };
        let (parent, px) = (n.parent, n.px);
        // Focus inside the removed subtree moves to the nearest focusable
        // neighbour (after it, else before it) instead of nowhere.
        let heir = self.focus.and_then(|f| {
            let mut sub = vec![id];
            let mut k = 0;
            while k < sub.len() {
                if let Some(n) = self.node(sub[k]) {
                    sub.extend(n.children.iter().copied());
                }
                k += 1;
            }
            if !sub.contains(&f) {
                return None;
            }
            let chain = self.focus_chain();
            let pos = chain.iter().position(|c| *c == f)?;
            chain[pos + 1..]
                .iter()
                .chain(chain[..pos].iter().rev())
                .find(|c| !sub.contains(c))
                .copied()
        });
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
            self.global_keys.retain(|g| *g != i);
            if self.native.iter().any(|(n, _)| *n == i) {
                self.native.retain(|(n, _)| *n != i);
                self.surfaces.push(SurfaceRequest::RemoveVideo(i));
            }
            if self.popup_owners.contains(&i) {
                self.popup_owners.retain(|o| *o != i);
                self.surfaces.push(SurfaceRequest::ClosePopupsOf(i));
            }
        }
        if let Some(h) = heir
            && self.focus.is_none()
        {
            self.set_focus(Some(h));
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

    /// Change a widget through `f`, which returns whether anything changed
    /// (widget setters return that). Only a change re-measures and repaints
    /// the node: periodic updates with equal values cost nothing.
    pub fn update<W: Widget>(&mut self, id: Id<W>, f: impl FnOnce(&mut W) -> bool) -> bool {
        let Some(n) = self.node_mut(id.id) else {
            return false;
        };
        let any: &mut dyn Any = n.widget.as_mut();
        let Some(w) = any.downcast_mut::<W>() else {
            return false;
        };
        if !f(w) {
            return false;
        }
        self.needs_layout = true;
        self.a11y_dirty = true;
        self.damage_node(id.id);
        true
    }

    /// Mutable access; the node is always re-measured and repainted (use
    /// [`Ui::update`] when the change may be a no-op).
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

    /// Mutable access that damages nothing and does not re-layout: for
    /// partial updates followed by [`Ui::damage_bounds`].
    pub fn get_mut_quiet<W: Widget>(&mut self, id: Id<W>) -> Option<&mut W> {
        self.a11y_dirty = true;
        let any: &mut dyn Any = self.node_mut(id.id)?.widget.as_mut();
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

    /// Disable or enable a widget and its subtree: no input, out of the
    /// focus chain, painted muted.
    pub fn set_disabled(&mut self, id: impl Into<WidgetId>, disabled: bool) {
        let id = id.into();
        let Some(n) = self.node_mut(id) else { return };
        if n.disabled == disabled {
            return;
        }
        n.disabled = disabled;
        self.a11y_dirty = true;
        self.damage_node(id);
        if disabled
            && let Some(f) = self.focus
            && self.is_disabled(f)
        {
            self.set_focus(None);
        }
    }

    /// Hide or show a widget and its subtree: a hidden node takes no space
    /// and is not painted, hit, focused or exported; its state is kept.
    pub fn set_hidden(&mut self, id: impl Into<WidgetId>, hidden: bool) {
        if let Some(n) = self.node_mut(id.into())
            && n.hidden != hidden
        {
            n.hidden = hidden;
            self.needs_layout = true;
            self.a11y_dirty = true;
        }
    }

    /// Children that take part in layout: not hidden, and only the shown
    /// page of a stack ([`Widget::stack_page`]).
    fn shown_children(&self, id: WidgetId) -> Vec<WidgetId> {
        let Some(n) = self.node(id) else {
            return Vec::new();
        };
        n.children
            .iter()
            .enumerate()
            .filter(|(i, c)| n.widget.child_shown(*i) && self.node(**c).is_some_and(|c| !c.hidden))
            .map(|(_, c)| *c)
            .collect()
    }

    /// Give a subtree that is no longer shown empty boxes (its old area is
    /// repainted; focus inside it is dropped).
    fn collapse(&mut self, id: WidgetId) {
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            let Some(n) = self.node_mut(i) else { continue };
            let old = n.px.intersect(&n.clip);
            if old.is_empty() && n.bounds == Bounds::default() {
                continue;
            }
            n.bounds = Bounds::default();
            n.px = PxRect::default();
            stack.extend(n.children.iter().copied());
            self.damage.add(old);
            if self.focus == Some(i) {
                self.focus = None;
                self.a11y_dirty = true;
            }
            if self.hover == Some(i) {
                self.hover = None;
            }
        }
    }

    /// Disabled itself or through an ancestor.
    pub fn is_disabled(&self, id: impl Into<WidgetId>) -> bool {
        let mut at = Some(id.into());
        while let Some(i) = at {
            let Some(n) = self.node(i) else { return false };
            if n.disabled {
                return true;
            }
            at = n.parent;
        }
        false
    }

    /// Name a form widget: its [`Widget::form_value`] is reported under
    /// `name` by [`Ui::form_values`] (and in dialog results).
    pub fn set_name(&mut self, id: impl Into<WidgetId>, name: impl Into<String>) {
        if let Some(n) = self.node_mut(id.into()) {
            n.name = Some(name.into());
        }
    }

    /// The widget named `name`, if any.
    pub fn named(&self, name: &str) -> Option<WidgetId> {
        self.slots.iter().enumerate().find_map(|(i, s)| {
            let n = s.node.as_ref()?;
            (n.name.as_deref() == Some(name)).then_some(WidgetId {
                index: i as u32,
                generation: s.generation,
            })
        })
    }

    /// Values of all named widgets, in tree order.
    pub fn form_values(&self) -> Vec<(String, crate::dialog::Value)> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if let (Some(name), Some(v)) = (&n.name, n.widget.form_value()) {
                    out.push((name.clone(), v));
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }

    /// Logical bounds of a node from the last layout.
    pub fn bounds(&self, id: impl Into<WidgetId>) -> Option<Bounds> {
        self.node(id.into()).map(|n| n.bounds)
    }

    // ── theme, scale, size ──────────────────────────────────────────────

    /// The environment this tree shares with every other `Ui` of the thread.
    pub fn env(&self) -> &Rc<Env> {
        &self.env
    }

    /// The thread's resolved theme. Do not hold the borrow across
    /// [`Ui::set_tokens`] or [`Ui::set_app_style`] (they skip and count
    /// [`Stat::EnvReentry`]).
    pub fn theme(&self) -> Ref<'_, Theme> {
        self.env.theme()
    }

    /// The density metrics of the current theme.
    fn metrics(&self) -> Metrics {
        self.env.theme().metrics
    }

    /// Live theme change for **every** `Ui` of the thread: the shared theme
    /// is rebuilt (app style re-applied) and the epoch bumped; this tree is
    /// re-measured and repainted now, the others at their next layout.
    pub fn set_tokens(&mut self, t: &Tokens) {
        if self.env.set_tokens(t) {
            self.sync_epoch();
        }
    }

    /// App-wide restyling, re-applied after every token change (shared by
    /// every `Ui` of the thread).
    pub fn set_app_style(&mut self, f: impl Fn(&mut Theme) + 'static) {
        self.env.set_app_style(f);
        self.sync_epoch();
    }

    /// Set the glyph rasterization policy of the output this surface is
    /// drawn on next (see [`rot_text::RenderConfig`]).
    pub fn set_render_config(&self, c: rot_text::RenderConfig) {
        match self.env.text.try_borrow_mut() {
            Ok(mut t) => t.set_render_config(c),
            Err(_) => stats::count(Stat::EnvReentry),
        }
    }

    /// Catch up with the environment: a changed epoch re-measures and
    /// repaints everything, finished icon loads damage the widgets that
    /// waited for them. Runs at the start of every layout; cheap when
    /// nothing changed.
    fn sync_env(&mut self) {
        self.env.sync();
        self.sync_epoch();
        let generation = match self.env.images.try_borrow() {
            Ok(images) => images.generation(),
            Err(_) => {
                stats::count(Stat::EnvReentry);
                return;
            }
        };
        if generation == self.seen_images {
            return;
        }
        self.seen_images = generation;
        let epoch = self.env.epoch();
        let waiting = std::mem::take(&mut self.waiting);
        let Ok(images) = self.env.images.try_borrow() else {
            self.waiting = waiting;
            return;
        };
        for (id, key) in waiting {
            if images.is_loading(key, epoch) {
                self.waiting.push((id, key));
            } else if let Some(n) = self.node(id) {
                let r = n.px.intersect(&n.clip);
                self.damage.add(r);
            }
        }
    }

    /// Invalidate everything if the environment's epoch moved.
    fn sync_epoch(&mut self) {
        let epoch = self.env.epoch();
        if epoch != self.seen_epoch {
            self.seen_epoch = epoch;
            self.waiting.clear();
            self.invalidate_all();
        }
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

    /// Damage only `b` (logical window coordinates) of a widget: row-level
    /// repaint after the app changed a few rows (see the table widget).
    pub fn damage_bounds(&mut self, id: impl Into<WidgetId>, b: Bounds) {
        let scale = self.scale;
        if let Some(n) = self.node(id.into()) {
            let r = snap(b, scale).intersect(&n.px).intersect(&n.clip);
            self.damage.add(r);
        }
        self.a11y_dirty = true;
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
    pub fn take_damage(&mut self) -> Damage {
        self.layout();
        let full = self.full_px();
        self.damage.clip_to(full);
        std::mem::take(&mut self.damage)
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }

    // ── window requests (top-level surfaces) ────────────────────────────

    /// Change the window title (main windows only; dialogs, popups and
    /// layer surfaces ignore it).
    pub fn set_title(&mut self, t: impl Into<String>) {
        self.surfaces.push(SurfaceRequest::SetTitle(t.into()));
    }

    /// Enter or leave fullscreen; the compositor's answer arrives as
    /// [`Event::WindowState`].
    pub fn set_fullscreen(&mut self, on: bool) {
        self.surfaces.push(SurfaceRequest::SetFullscreen(on));
    }

    /// Keep the screen from blanking or locking while `on` (a playing video,
    /// a presentation). Ignored, with one log line, when the compositor has
    /// no `zwp_idle_inhibit_manager_v1`. The inhibitor ends with the window.
    pub fn inhibit_idle(&mut self, on: bool) {
        self.surfaces.push(SurfaceRequest::InhibitIdle(on));
    }

    /// The compositor reported the window's state (platform layer):
    /// [`Event::WindowState`] when it differs from the last report.
    pub fn set_window_state(&mut self, fullscreen: bool, maximized: bool) {
        if self.window_state != (fullscreen, maximized) {
            self.window_state = (fullscreen, maximized);
            self.events.push_back(Event::WindowState {
                fullscreen,
                maximized,
            });
        }
    }

    // ── drag and drop (target) ──────────────────────────────────────────

    /// Let `id` take drops of these MIME types (most wanted first), e.g.
    /// `["text/uri-list", "text/plain"]`. The data arrives as
    /// [`Event::Dropped`]. An empty list ends it. Drops over a child that
    /// accepts nothing go to the nearest ancestor that does.
    pub fn accept_drops(&mut self, id: impl Into<WidgetId>, mimes: &[&str]) {
        if let Some(n) = self.node_mut(id.into()) {
            n.drops = mimes.iter().map(|m| (*m).to_string()).collect();
        }
    }

    /// The widget a drag at `(x, y)` offering `offered` would be dropped
    /// on, and the type it would be read as (platform layer).
    pub fn drop_target(
        &mut self,
        x: f32,
        y: f32,
        offered: &[String],
    ) -> Option<(WidgetId, String)> {
        self.layout();
        let mut at = self.hit(x, y);
        while let Some(id) = at {
            let n = self.node(id)?;
            if !self.is_disabled(id)
                && let Some(m) = n.drops.iter().find(|m| offered.contains(m))
            {
                return Some((id, m.clone()));
            }
            at = n.parent;
        }
        None
    }

    /// Data dropped on `target` (platform layer, once it has been read).
    pub fn dropped(&mut self, target: WidgetId, data: crate::ClipData) {
        if self.node(target).is_some() {
            self.events.push_back(Event::Dropped(target, data));
        }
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

    /// Popups and dialogs widgets (or the app) asked for since the last
    /// call. The platform layer creates the surfaces.
    pub fn take_surface_requests(&mut self) -> Vec<SurfaceRequest> {
        std::mem::take(&mut self.surfaces)
    }

    /// The outcome of a popup this surface's `owner` widget opened.
    pub fn popup_result(&mut self, owner: WidgetId, r: PopupResult) {
        if owner == self.root
            && let Some(mut m) = self.app_menu.take()
        {
            if let PopupResult::Chosen(path) = r
                && let Some(cmd) = m.activate(&path)
            {
                self.events.push_back(Event::Command(cmd));
            }
            return;
        }
        self.deliver(owner, &Input::Popup(r));
    }

    /// Open `menu` as a context menu at window position `at`; the chosen
    /// item arrives as [`Event::Command`]. `keyboard`: opened from the
    /// keyboard (the first item is selected).
    pub fn open_menu_at(
        &mut self,
        at: crate::widget::Point,
        menu: crate::widgets::Menu,
        keyboard: bool,
    ) {
        let mut panel =
            crate::widgets::MenuPanel::new(menu.with_accels(&self.shortcuts), false, false);
        if keyboard {
            panel = panel.select_first();
        }
        self.app_menu = Some(menu);
        self.surfaces.push(SurfaceRequest::OpenPopup {
            owner: self.root,
            spec: crate::popup::PopupSpec::at_point(
                at.x,
                at.y,
                crate::popup::WidgetPopup::boxed(panel),
            ),
        });
    }

    // ── clipboard ───────────────────────────────────────────────────────

    /// Offer `data` on the clipboard.
    pub fn set_clipboard(&mut self, data: impl Into<crate::ClipData>) {
        self.requests.push(Request::SetClipboard(data.into()));
    }

    /// Offer `data` as the primary selection.
    pub fn set_primary(&mut self, data: impl Into<crate::ClipData>) {
        self.requests.push(Request::SetPrimary(data.into()));
    }

    /// Read the best of `mimes` (most wanted first) from the clipboard; the
    /// data arrives as [`Event::Pasted`] for `target` (any widget id the
    /// app uses to tell pastes apart; widgets that take pastes themselves
    /// get them as input instead). Nothing arrives if no type is offered.
    pub fn paste_as(&mut self, target: impl Into<WidgetId>, mimes: &[&str]) {
        self.requests.push(Request::PasteAs {
            target: target.into(),
            primary: false,
            mimes: mimes.iter().map(|m| m.to_string()).collect(),
        });
    }

    /// Open a dialog window (modal unless the spec says otherwise); the app
    /// gets [`Event::DialogClosed`] with this id when it ends.
    pub fn open_dialog(&mut self, spec: DialogSpec) -> DialogId {
        let id = DialogId(self.next_dialog);
        self.next_dialog += 1;
        self.surfaces.push(SurfaceRequest::OpenDialog {
            id,
            spec: Box::new(spec),
        });
        id
    }

    /// [`Ui::open_dialog`] remembering `tag` (what the question is about)
    /// until the app takes it back with [`Ui::take_dialog_tag`] when the
    /// dialog closes: no per-app registry of open dialogs.
    pub fn open_dialog_tagged<T: 'static>(&mut self, spec: DialogSpec, tag: T) -> DialogId {
        let id = self.open_dialog(spec);
        self.dialog_tags.push((id, Box::new(tag)));
        id
    }

    /// The tag of dialog `id` if it is a `T` (removed: call it once, on
    /// [`Event::DialogClosed`]).
    pub fn take_dialog_tag<T: 'static>(&mut self, id: DialogId) -> Option<T> {
        let i = self
            .dialog_tags
            .iter()
            .position(|(d, t)| *d == id && t.is::<T>())?;
        let (_, t) = self.dialog_tags.swap_remove(i);
        t.downcast().ok().map(|b| *b)
    }

    /// The tag of an open dialog (for [`Event::Dialog`] body events).
    pub fn dialog_tag<T: 'static>(&self, id: DialogId) -> Option<&T> {
        self.dialog_tags
            .iter()
            .find(|(d, _)| *d == id)
            .and_then(|(_, t)| t.downcast_ref())
    }

    /// Close a dialog this Ui opened (a no-op if it already ended). The
    /// app gets no [`Event::DialogClosed`] for it: it asked for the close.
    pub fn close_dialog(&mut self, id: DialogId) {
        self.dialog_tags.retain(|(d, _)| *d != id);
        self.surfaces.push(SurfaceRequest::CloseDialog(id));
    }

    /// Change the body of dialog `id` while it is open: `update` runs on the
    /// dialog's own `Ui` (keep the ids of the widgets the body builder added
    /// to find them again). Requests are handled in order, so it may follow
    /// [`Ui::open_dialog`] at once; it does nothing once the dialog ended.
    pub fn update_dialog(&mut self, id: DialogId, update: impl FnOnce(&mut Ui) + 'static) {
        self.surfaces.push(SurfaceRequest::UpdateDialog {
            id,
            update: Box::new(update),
        });
    }

    /// A Ui for a popup or dialog of this one: its own tree over the same
    /// environment (look including app styling, fonts, glyphs, images).
    pub fn new_like(&self) -> Ui {
        let mut ui = Ui::with_env(Rc::clone(&self.env));
        ui.rtl = self.rtl;
        ui
    }

    // ── shortcuts and tooltips ──────────────────────────────────────────

    /// The window's shortcut registry (see [`crate::Shortcuts`]).
    pub fn shortcuts(&self) -> &Shortcuts {
        &self.shortcuts
    }

    pub fn shortcuts_mut(&mut self) -> &mut Shortcuts {
        &mut self.shortcuts
    }

    /// Bind a chord to a command; a taken chord is refused with an error to
    /// report. Chords dispatch as [`Event::Command`].
    pub fn bind_shortcut(
        &mut self,
        command: &str,
        chord: &str,
        scope: Scope,
    ) -> Result<(), ShortcutError> {
        self.shortcuts.bind(command, chord, scope)
    }

    /// Text shown in a tooltip after the pointer rests on the widget.
    pub fn set_tooltip(&mut self, id: impl Into<WidgetId>, text: Option<String>) {
        if let Some(n) = self.node_mut(id.into()) {
            n.tooltip = text;
        }
    }

    /// The hovered widget's tooltip: widget, text, its bounds.
    pub fn tooltip_target(&self) -> Option<(WidgetId, String, Bounds)> {
        let h = self.hover?;
        let n = self.node(h)?;
        if let Some(t) = &n.tooltip {
            return Some((h, t.clone(), n.bounds));
        }
        let (t, b) = n.widget.tooltip()?;
        Some((h, t, b))
    }

    pub fn hovered(&self) -> Option<WidgetId> {
        self.hover
    }

    // ── layout ──────────────────────────────────────────────────────────

    /// Intrinsic size of the whole tree at a given width (for surfaces that
    /// size to content, like the launcher).
    pub fn preferred_size(&mut self, max_w: Option<f32>) -> (f32, f32) {
        let root = self.root;
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return (0.0, 0.0);
        };
        self.measure(root, max_w, &mut g)
    }

    /// Run layout if anything changed. Nodes whose snapped box moved are
    /// damaged at their old and new position.
    pub fn layout(&mut self) {
        self.sync_env();
        if !self.needs_layout {
            return;
        }
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            // Skipped, not lost: the next layout call retries.
            return;
        };
        self.needs_layout = false;
        let root = self.root;
        let (w, h) = self.size;
        self.measure(root, Some(w), &mut g);
        drop(g);
        let clip = self.full_px();
        self.arrange(root, Bounds::from_size(w, h), clip);
        self.place_native_surfaces();
        self.a11y_dirty = true;
    }

    /// Ask the platform layer to move the native surface of every video
    /// widget whose whole-pixel box or scale changed. A hidden widget (no
    /// box) keeps its last place: the window background covers it.
    fn place_native_surfaces(&mut self) {
        let scale = self.scale;
        for k in 0..self.native.len() {
            let id = self.native[k].0;
            let Some(place) = self.node(id).and_then(|n| VideoPlace::of(n.bounds, scale)) else {
                continue;
            };
            if self.native[k].1 != Some(place) {
                self.native[k].1 = Some(place);
                self.surfaces.push(SurfaceRequest::PlaceVideo { id, place });
            }
        }
    }

    /// The platform layer made the native surface of video widget `id`.
    pub(crate) fn native_ready(&mut self, id: WidgetId, surface: crate::video::NativeSurface) {
        if self.node(id).is_some() {
            self.events.push_back(Event::SurfaceReady(id, surface));
        }
    }

    /// The native surface of video widget `id` now needs `px` pixels at
    /// `scale`.
    pub(crate) fn native_resized(&mut self, id: WidgetId, px: (u32, u32), scale: f32) {
        if self.node(id).is_some() {
            self.events.push_back(Event::SurfaceResized(id, px, scale));
        }
    }

    fn cx_parts<'a>(
        &'a mut self,
        id: WidgetId,
        g: &'a mut Guards<'_>,
    ) -> Option<(&'a mut Box<dyn Widget>, Cx<'a>)> {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let s = self.slots.get_mut(id.index as usize)?;
        if s.generation != id.generation {
            return None;
        }
        let n = s.node.as_mut()?;
        let cx = Cx {
            theme: &g.theme,
            text: &mut g.text,
            scale: self.scale,
            bounds: n.bounds,
            id,
            focused,
            hovered,
            shortcuts: &self.shortcuts,
            look: n.look.as_ref(),
            surfaces: &mut self.surfaces,
            events: &mut self.events,
            requests: &mut self.requests,
            mods: self.mods,
            rtl: self.rtl,
            repaint: false,
            repaint_rects: Vec::new(),
            relayout: false,
            focus_me: false,
        };
        Some((&mut n.widget, cx))
    }

    fn measure(&mut self, id: WidgetId, max_w: Option<f32>, g: &mut Guards<'_>) -> (f32, f32) {
        let Some(n) = self.node(id) else {
            return (0.0, 0.0);
        };
        let l = n.layout;
        let children = self.shown_children(id);
        let metrics = g.theme.metrics;
        let m = &metrics;
        let (px_, py) = (l.pad_x.resolve(m), l.pad_y.resolve(m));
        let gap = l.gap.resolve(m);
        let fixed_w = match l.width {
            crate::layout::Size::Px(v) => Some(v),
            crate::layout::Size::Auto => None,
        };
        let avail = fixed_w
            .or(max_w)
            .map(|w| (w.min(l.max_w) - 2.0 * px_).max(0.0));
        let own = match self.cx_parts(id, g) {
            Some((w, mut cx)) => w.measure(&mut cx, avail),
            None => (0.0, 0.0),
        };
        let content = if children.is_empty() {
            (0.0, 0.0)
        } else {
            match l.arrange {
                Arrange::Overlay => {
                    let sizes: Vec<_> = children
                        .iter()
                        .map(|c| self.measure(*c, avail, g))
                        .collect();
                    let custom = self.node(id).and_then(|n| n.widget.content_size(&sizes));
                    custom.unwrap_or_else(|| {
                        sizes
                            .iter()
                            .fold((0.0, 0.0), |a, s| (f32::max(a.0, s.0), f32::max(a.1, s.1)))
                    })
                }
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
                    let sizes: Vec<_> = children
                        .iter()
                        .map(|c| self.measure(*c, child_w, g))
                        .collect();
                    let custom = self.node(id).and_then(|n| n.widget.content_size(&sizes));
                    custom.unwrap_or_else(|| flex_content(dir, &sizes, gap))
                }
                Arrange::Grid { columns } => {
                    let cols = usize::from(columns.max(1));
                    let cw = avail.map(|a| ((a - gap * (cols - 1) as f32) / cols as f32).max(0.0));
                    let sizes: Vec<_> = children.iter().map(|c| self.measure(*c, cw, g)).collect();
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
        let [il, it, ir, ib] = self.node(id).map_or([0.0; 4], |n| n.widget.inset());
        let w = own.0.max(content.0 + il + ir) + 2.0 * px_;
        let h = own.1.max(content.1 + it + ib) + 2.0 * py;
        let size = l.constrain(w, h);
        if let Some(n) = self.node_mut(id) {
            n.measured = size;
        }
        size
    }

    fn arrange(&mut self, id: WidgetId, b: Bounds, clip: PxRect) {
        let scale = self.scale;
        let rtl = self.rtl;
        let m = self.metrics();
        let sb_look = self.env.theme().scrollbar.clone();
        let Some(n) = self.node_mut(id) else { return };
        let overlay = {
            let mut l = sb_look;
            if let Some(o) = &n.look {
                o.apply(&mut l);
            }
            l.overlay
        };
        let old = n.px.intersect(&n.clip);
        n.bounds = b;
        n.px = snap(b, scale);
        n.clip = clip;
        let new = n.px.intersect(&clip);
        let l = n.layout;
        let all = n.children.clone();
        let scroll = n.scroll;
        let [il, it, ir, ib] = n.widget.inset();
        if old != new {
            self.damage.add(old);
            self.damage.add(new);
        }
        let children = self.shown_children(id);
        for c in all.iter().filter(|c| !children.contains(c)) {
            self.collapse(*c);
        }
        if children.is_empty() {
            return;
        }
        let padded = b.inset(l.pad_x.resolve(&m), l.pad_y.resolve(&m));
        let inner = Bounds::new(
            padded.x0 + il,
            padded.y0 + it,
            (padded.x1 - ir).max(padded.x0 + il),
            (padded.y1 - ib).max(padded.y0 + it),
        );
        let gap = l.gap.resolve(&m);
        let items: Vec<(FlexItem, (f32, f32))> = children
            .iter()
            .map(|c| {
                let (cl, (mw, mh)) = self.node(*c).map_or((Layout::default(), (0.0, 0.0)), |cn| {
                    (cn.layout, cn.measured)
                });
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
        let custom = self
            .node(id)
            .and_then(|n| n.widget.place(inner, children.len(), scale, rtl))
            .filter(|r| r.len() == children.len());
        let (rects, child_clip) = match l.arrange {
            _ if custom.is_some() => (custom.unwrap_or_default(), clip),
            Arrange::Overlay => {
                let anchored: Vec<((Align, Align), (f32, f32))> = children
                    .iter()
                    .zip(&items)
                    .map(|(c, i)| {
                        (
                            self.node(*c)
                                .map_or(Layout::default().anchor, |n| n.layout.anchor),
                            i.1,
                        )
                    })
                    .collect();
                (overlay_rects(&anchored, inner, rtl), clip)
            }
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
                    // The bar moves without any child's box changing.
                    if n.bar_state != (s, content_h) {
                        n.bar_state = (s, content_h);
                        let r = n.px.intersect(&n.clip);
                        self.damage.add(r);
                    }
                }
                // A classic scrollbar takes a strip of its own at the end edge.
                let bar = if content_h > inner.h() + 0.5 && !overlay {
                    m.scrollbar
                } else {
                    0.0
                };
                let (ax0, ax1) = if rtl {
                    (inner.x0 + bar, inner.x1)
                } else {
                    (inner.x0, inner.x1 - bar)
                };
                let area = Bounds::new(
                    ax0,
                    inner.y0 - s,
                    ax1.max(ax0),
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
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return;
        };
        for r in region {
            let root = self.root;
            self.paint_node(painter, root, *r, false, &env, &mut g);
        }
    }

    fn paint_node(
        &mut self,
        painter: &mut Painter<'_>,
        id: WidgetId,
        region: PxRect,
        parent_disabled: bool,
        env: &Env,
        g: &mut Guards<'_>,
    ) {
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id);
        let pressed = self.capture.is_some_and(|(c, _)| c == id);
        let window_focused = self.window_focused;
        let scale = self.scale;
        let Some(s) = self.slots.get_mut(id.index as usize) else {
            return;
        };
        let Some(n) = s.node.as_mut() else { return };
        let disabled = parent_disabled || n.disabled;
        let hovered = hovered && !disabled;
        let clip = n.clip.intersect(&region);
        if clip.is_empty() || !n.px.intersects(&clip) {
            return;
        }
        painter.set_clip(clip);
        let mut cx = PaintCx {
            painter,
            theme: &g.theme,
            text: &mut g.text,
            env,
            id,
            waiting: &mut self.waiting,
            scale,
            bounds: n.bounds,
            px: n.px,
            focused,
            hovered,
            pressed: pressed && !disabled,
            window_focused,
            rtl: self.rtl,
            disabled,
            look: n.look.as_ref(),
        };
        n.widget.paint(&mut cx);
        let children = n.children.clone();
        for c in children {
            self.paint_node(painter, c, region, disabled, env, g);
        }
        if let Some(bar) = self.scroll_bar(id) {
            let clip = bar.clip.intersect(&region).intersect(&bar.strip);
            if !clip.is_empty() {
                painter.set_clip(clip);
                let dragging = self.sb_drag.is_some_and(|(d, _)| d == id);
                scrollbar::paint(
                    painter,
                    &bar.look,
                    crate::geom::line_px(g.theme.metrics.bevel, scale),
                    bar.strip,
                    scrollbar::vertical_rects(bar.strip, bar.thumb),
                    dragging,
                );
            }
        }
    }

    // ── scroll area scrollbars ──────────────────────────────────────────

    /// Geometry of a scroll area's bar, if it overflows.
    fn scroll_bar(&self, id: WidgetId) -> Option<Bar> {
        let n = self.node(id)?;
        if n.layout.arrange != Arrange::Scroll {
            return None;
        }
        let theme = self.env.theme();
        let m = &theme.metrics;
        let mut look = theme.scrollbar.clone();
        if let Some(o) = &n.look {
            o.apply(&mut look);
        }
        let inner = n
            .bounds
            .inset(n.layout.pad_x.resolve(m), n.layout.pad_y.resolve(m));
        let ip = snap(inner, self.scale);
        let w = px(m.scrollbar, self.scale).max(1);
        let strip = if self.rtl {
            PxRect::new(ip.x0, ip.y0, ip.x0 + w, ip.y1)
        } else {
            PxRect::new(ip.x1 - w, ip.y0, ip.x1, ip.y1)
        };
        let min = px(m.control_h / 2.0, self.scale);
        let thumb = scrollbar::thumb(strip.h(), inner.h(), n.content_h, n.scroll, min)?;
        Some(Bar {
            strip,
            thumb,
            clip: n.clip,
            look,
            viewport: inner.h(),
            max_offset: (n.content_h - inner.h()).max(0.0),
        })
    }

    /// The scroll area whose bar is under a logical point.
    fn scrollbar_at(&self, x: f32, y: f32) -> Option<WidgetId> {
        let (px_x, px_y) = (
            (x * self.scale).floor() as i32,
            (y * self.scale).floor() as i32,
        );
        let mut found = None;
        for (i, s) in self.slots.iter().enumerate() {
            if s.node.is_none() {
                continue;
            }
            let id = WidgetId {
                index: i as u32,
                generation: s.generation,
            };
            if let Some(b) = self.scroll_bar(id) {
                let r = b.strip.intersect(&b.clip);
                if px_x >= r.x0 && px_x < r.x1 && px_y >= r.y0 && px_y < r.y1 {
                    found = Some(id);
                }
            }
        }
        found
    }

    fn set_scroll(&mut self, id: WidgetId, offset: f32) {
        if let Some(n) = self.node_mut(id) {
            n.scroll = offset.max(0.0);
            self.needs_layout = true;
            self.damage_node(id);
        }
    }

    /// Left press: handle it if it landed on a scroll-area bar.
    fn press_scrollbar(&mut self, x: f32, y: f32) -> bool {
        let Some(id) = self.scrollbar_at(x, y) else {
            return false;
        };
        let Some(bar) = self.scroll_bar(id) else {
            return false;
        };
        let at = (y * self.scale).floor() as i32 - bar.strip.y0;
        match scrollbar::part(bar.thumb, at) {
            Part::Thumb => {
                self.sb_drag = Some((id, at - bar.thumb.pos));
                self.damage_node(id);
            }
            p => {
                let cur = self.node(id).map_or(0.0, |n| n.scroll);
                let line = self.metrics().control_h;
                let o = scrollbar::page_to(cur, bar.viewport, line, bar.max_offset, p);
                self.set_scroll(id, o);
            }
        }
        true
    }

    fn drag_scrollbar(&mut self, id: WidgetId, y: f32, grab: i32) {
        let Some(bar) = self.scroll_bar(id) else {
            self.sb_drag = None;
            return;
        };
        let at = (y * self.scale).floor() as i32 - bar.strip.y0 - grab;
        let o = scrollbar::offset_at(bar.strip.h(), bar.thumb.len, at, bar.max_offset);
        self.set_scroll(id, o);
    }

    // ── focus ───────────────────────────────────────────────────────────

    pub fn focused(&self) -> Option<WidgetId> {
        self.focus
    }

    /// Focusable nodes in tree order. Controls scrolled out of view stay in
    /// the chain (focusing one scrolls it into view); only widgets without
    /// any area (hidden) are skipped.
    fn focus_chain(&self) -> Vec<WidgetId> {
        let mut out = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if let Some(n) = self.node(id) {
                if n.disabled {
                    continue;
                }
                if n.widget.focusable() && !n.px.is_empty() {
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
            if self.node(old).is_some() {
                self.events.push_back(Event::FocusLost(old));
            }
        }
        self.focus = id;
        if let Some(new) = id {
            self.deliver(new, &Input::FocusIn);
            self.damage_node(new);
            self.scroll_into_view(new);
        }
        self.a11y_dirty = true;
    }

    /// F6: focus moves to the next (or, backwards, previous) pane of the
    /// nearest split pane around the focus: its first focusable widget.
    /// False when the focus is in none or the other pane has nothing to
    /// focus.
    fn cycle_panes(&mut self, forward: bool) -> bool {
        let Some(f) = self.focus else { return false };
        let mut child = f;
        let mut at = self.node(f).and_then(|n| n.parent);
        while let Some(p) = at {
            let Some(pn) = self.node(p) else {
                return false;
            };
            if pn.widget.cycles_panes() {
                let panes = self.shown_children(p);
                let Some(i) = panes.iter().position(|c| *c == child) else {
                    return false;
                };
                let n = panes.len();
                let target = panes[(i + if forward { 1 } else { n - 1 }) % n];
                let first = self
                    .focus_chain()
                    .into_iter()
                    .find(|c| self.is_within(*c, target));
                if let Some(t) = first
                    && t != f
                {
                    self.set_focus(Some(t));
                    return true;
                }
                return false;
            }
            child = p;
            at = pn.parent;
        }
        false
    }

    /// `id` is `ancestor` or below it.
    fn is_within(&self, id: WidgetId, ancestor: WidgetId) -> bool {
        let mut at = Some(id);
        while let Some(i) = at {
            if i == ancestor {
                return true;
            }
            at = self.node(i).and_then(|n| n.parent);
        }
        false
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
        let m = self.metrics();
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
                if s != pn.scroll
                    && let Some(pn) = self.node_mut(pid)
                {
                    pn.scroll = s.max(0.0);
                    self.needs_layout = true;
                }
                return;
            }
            p = pn.parent;
        }
    }

    /// The surface gained or lost keyboard focus (focus rings follow).
    /// Keyboard modifiers now held, for pointer gestures (Ctrl/Shift click).
    pub fn set_modifiers(&mut self, m: crate::widget::Mods) {
        self.mods = m;
    }

    pub fn set_visible(&mut self, v: bool) {
        if self.visible != v {
            self.visible = v;
            self.events.push_back(Event::Visible(v));
        }
    }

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
        if !matches!(ev, Input::FocusOut | Input::PointerLeave) && self.is_disabled(id) {
            return false;
        }
        self.call(id, |w, cx| w.input(cx, ev))
    }

    /// Run `f` on a widget with its context, then apply what it asked for
    /// (repaint, relayout, focus).
    fn call(&mut self, id: WidgetId, f: impl FnOnce(&mut dyn Widget, &mut Cx<'_>) -> bool) -> bool {
        let before = self.surfaces.len();
        let env = Rc::clone(&self.env);
        let Some(mut g) = Guards::take(&env) else {
            return false;
        };
        let Some((w, mut cx)) = self.cx_parts(id, &mut g) else {
            return false;
        };
        let used = f(&mut **w, &mut cx);
        let (repaint, relayout, focus_me) = (cx.repaint, cx.relayout, cx.focus_me);
        let rects = std::mem::take(&mut cx.repaint_rects);
        drop(g);
        if self.surfaces[before..]
            .iter()
            .any(|s| matches!(s, SurfaceRequest::OpenPopup { owner, .. } if *owner == id))
            && !self.popup_owners.contains(&id)
        {
            self.popup_owners.push(id);
        }
        if relayout {
            self.needs_layout = true;
            self.a11y_dirty = true;
        }
        if repaint || relayout {
            self.damage_node(id);
            self.a11y_dirty = true;
        }
        if !rects.is_empty() {
            for b in rects {
                self.damage_bounds(id, b);
            }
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
        if let Some((id, grab)) = self.sb_drag {
            self.drag_scrollbar(id, y, grab);
            return;
        }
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
            if self.capture.is_some() || self.sb_drag.is_some() {
                return;
            }
            if button == BUTTON_LEFT && self.press_scrollbar(x, y) {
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
            if self.node(t).is_some_and(|n| n.widget.focusable()) && !self.is_disabled(t) {
                self.set_focus(Some(t));
            }
            if self.node(t).is_none_or(|n| n.widget.press_feedback()) {
                self.damage_node(t);
            }
            let ev = Input::Press {
                button,
                x,
                y,
                count,
            };
            // A press nobody uses (other than the left button, which only
            // selects) goes up to the ancestors: a context-menu container
            // sees right clicks on its children.
            let mut target = t;
            if !self.deliver(t, &ev) && button != BUTTON_LEFT {
                let mut up = self.node(t).and_then(|n| n.parent);
                while let Some(p) = up {
                    if self.deliver(p, &ev) {
                        target = p;
                        break;
                    }
                    up = self.node(p).and_then(|n| n.parent);
                }
            }
            self.capture = Some((target, button));
        } else if self.sb_drag.is_some() && button == BUTTON_LEFT {
            if let Some((id, _)) = self.sb_drag.take() {
                self.damage_node(id);
            }
        } else if let Some((c, b)) = self.capture
            && b == button
        {
            self.capture = None;
            let inside = self.hit(x, y) == Some(c);
            if self.node(c).is_none_or(|n| n.widget.press_feedback()) {
                self.damage_node(c);
            }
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
        let step = self.metrics().control_h * 3.0;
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
    /// Route one key press: global shortcuts, widgets that listen to every
    /// key (menu bar), the focused widget and its ancestors, focus-scoped
    /// shortcuts, then Tab and Escape.
    pub fn key(&mut self, k: KeyPress) {
        self.layout();
        if let Some(cmd) = self.shortcuts.lookup(&k, Scope::Global) {
            let cmd = cmd.to_string();
            self.events.push_back(Event::Command(cmd));
            return;
        }
        for id in self.global_keys.clone() {
            if !self.is_disabled(id) && self.call(id, |w, cx| w.global_key(cx, &k)) {
                return;
            }
        }
        // The focused widget first, then up through its ancestors (a context
        // menu container sees the Menu key pressed in a child).
        let mut at = self.focus;
        while let Some(id) = at {
            if self.deliver(id, &Input::Key(k.clone())) {
                return;
            }
            at = self.node(id).and_then(|n| n.parent);
        }
        if let Some(cmd) = self.shortcuts.lookup(&k, Scope::Focused) {
            let cmd = cmd.to_string();
            self.events.push_back(Event::Command(cmd));
            return;
        }
        match k.key {
            Key::F(6) if !k.mods.ctrl && !k.mods.alt && self.cycle_panes(!k.mods.shift) => {}
            Key::Tab if !k.mods.ctrl && !k.mods.alt && self.focus_next(!k.mods.shift) => {}
            Key::Escape if k.mods == crate::widget::Mods::default() => {
                self.events.push_back(Event::Cancel)
            }
            _ => self.events.push_back(Event::Key(k)),
        }
    }

    pub fn paste(&mut self, target: WidgetId, text: String) {
        self.deliver(target, &Input::Paste(text));
    }

    /// Clipboard data for `target`: the widget's if it takes it, the app's
    /// ([`Event::Pasted`]) otherwise.
    pub fn paste_data(&mut self, target: WidgetId, mime: String, data: Vec<u8>) {
        let ev = Input::PasteData { mime, data };
        if !self.deliver(target, &ev) {
            let Input::PasteData { mime, data } = ev else {
                unreachable!()
            };
            self.events.push_back(Event::Pasted(target, mime, data));
        }
    }

    /// A paste into `target` could not be delivered (too large); the app
    /// gets [`Event::PasteFailed`] instead of truncated data.
    pub fn paste_failed(&mut self, target: WidgetId, message: String) {
        self.events.push_back(Event::PasteFailed(target, message));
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
                let mut access = n.widget.access();
                access.disabled |= self.is_disabled(id);
                let shown = self.shown_children(id);
                out.push(AccessNode {
                    id,
                    children: shown.clone(),
                    access,
                    bounds: n.bounds,
                    focusable: n.widget.focusable(),
                });
                stack.extend(shown.iter().rev());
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
