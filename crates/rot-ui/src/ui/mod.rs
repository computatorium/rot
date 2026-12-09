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
use crate::layout::{Arrange, Layout};
use crate::paint::Painter;
use crate::popup::PopupResult;
use crate::scrollbar::{self, Part, Thumb};
use crate::shortcut::{Scope, ShortcutError, Shortcuts};
use crate::theme::{Look, LookOverride, Metrics, Theme};
use crate::video::VideoPlace;
use crate::widget::{
    Access, BUTTON_LEFT, Change, Chrome, Container, CursorShape, Cx, Event, Id, ImeState, Input,
    Key, KeyPress, PaintCx, Request, SurfaceRequest, Widget, WidgetId,
};

mod access;
pub(crate) mod frame;
mod input;
mod layout;
mod paint;
mod tree;

use frame::{Timers, Tip};
use tree::{Dirty, Node, Slot};

pub use access::AccessDelta;
pub use frame::{FrameTime, TimerId};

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
    /// Some node carries a [`Dirty`] bit: the next [`Ui::layout`] has work.
    pending: bool,
    quit: bool,
    /// Paint order with effective disabled state and clips; rebuilt by
    /// [`Ui::layout`] when `order_stale` or anything was placed.
    order: Vec<paint::PaintEntry>,
    order_stale: bool,
    /// Reused by [`Cx::repaint_rect`] so input handling does not allocate.
    scratch_rects: Vec<Bounds>,
    access: access::AccessQueue,
    /// Deadlines of widgets and of the tooltip delay.
    timers: Timers,
    /// Widgets that asked for the next frame ([`Cx::request_frame`]).
    animating: Vec<WidgetId>,
    /// The time of the last frame of the current run of frames.
    last_frame: Option<std::time::Instant>,
    /// Widgets whose [`Widget::changed`] is due.
    touched: Vec<WidgetId>,
    /// The tooltip being waited for or shown.
    tip: Option<Tip>,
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
            pending: true,
            quit: false,
            order: Vec::new(),
            order_stale: true,
            scratch_rects: Vec::new(),
            access: access::AccessQueue::default(),
            timers: Timers::default(),
            animating: Vec::new(),
            last_frame: None,
            touched: Vec::new(),
            tip: None,
        };
        ui.root = ui.insert_node(
            None,
            None,
            Box::new(Container::with_background()),
            Layout::column(),
        );
        ui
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
            self.touch_all();
        }
    }

    /// Mirror rows for right-to-left locales.
    pub fn set_rtl(&mut self, rtl: bool) {
        if self.rtl != rtl {
            self.rtl = rtl;
            self.invalidate_all();
        }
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
        let rescaled = scale != self.scale;
        self.size = (w, h);
        self.scale = scale;
        if rescaled {
            // Text shapes at physical size: everything is measured again.
            self.invalidate_all();
        } else {
            let root = self.root;
            self.mark(root, Dirty::STYLE);
        }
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
    }

    fn damage_node(&mut self, id: WidgetId) {
        if let Some(n) = self.node(id) {
            let r = n.px.intersect(&n.clip);
            self.damage.add(r);
        }
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty() || self.pending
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
}
