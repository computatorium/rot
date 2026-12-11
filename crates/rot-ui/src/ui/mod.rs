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
use crate::theme::{Look, LookOverride, Metrics, Theme, WidthClass};
use crate::video::VideoPlace;
use crate::widget::{
    Access, BUTTON_LEFT, Change, Chrome, Container, CursorShape, Cx, Event, Id, ImeState, Input,
    Key, KeyPress, PaintCx, Point, Request, SurfaceRequest, Widget, WidgetId,
};
use crate::widget::{DragAction, DragActions, DragIcon, DropInfo};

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

struct Bar {
    strip: PxRect,
    thumb: Thumb,
    clip: PxRect,
    look: Look,
    viewport: f32,
    max_offset: f32,
}

#[derive(Clone, Debug)]
pub struct DropTarget {
    pub id: WidgetId,
    pub mime: String,
    pub actions: DragActions,
    pub preferred: DragAction,
}

#[derive(Clone, Debug)]
pub struct AccessNode {
    pub id: WidgetId,
    pub children: Vec<WidgetId>,
    pub access: Access,
    pub bounds: Bounds,
    pub focusable: bool,
}

const MULTI_CLICK_MS: u32 = 400;
const MULTI_CLICK_PX: f32 = 4.0;

type ThemedLook = Box<dyn Fn(&Theme) -> LookOverride>;

pub struct Ui {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: WidgetId,
    transparent: bool,

    env: Rc<Env>,

    seen_epoch: u64,

    themed_looks: Vec<(WidgetId, ThemedLook)>,

    seen_images: u64,

    waiting: Vec<(WidgetId, IconKey)>,
    scale: f32,
    size: (f32, f32),
    rtl: bool,
    width_class: WidthClass,
    focus: Option<WidgetId>,
    hover: Option<WidgetId>,
    capture: Option<(WidgetId, u32)>,
    pointer: Option<(f32, f32)>,
    last_click: Option<(WidgetId, u32, f32, f32, u8)>,
    last_click_time: Option<u32>,
    pending_reveal: Option<WidgetId>,
    window_focused: bool,
    visible: bool,

    window_state: (bool, bool),
    mods: crate::widget::Mods,
    events: VecDeque<Event>,
    requests: Vec<Request>,
    surfaces: Vec<SurfaceRequest>,

    popup_owners: Vec<WidgetId>,
    shortcuts: Shortcuts,

    global_keys: Vec<WidgetId>,

    native: Vec<(WidgetId, Option<VideoPlace>)>,
    next_dialog: u32,

    dialog_tags: Vec<(DialogId, Box<dyn Any>)>,

    app_menu: Option<crate::widgets::Menu>,

    sb_drag: Option<(WidgetId, i32)>,
    drop_hover: Option<WidgetId>,
    damage: Damage,

    pending: bool,
    quit: bool,

    order: Vec<paint::PaintEntry>,
    order_stale: bool,
    relaid: bool,

    scratch_rects: Vec<Bounds>,
    access: access::AccessQueue,

    timers: Timers,

    animating: Vec<WidgetId>,

    last_frame: Option<std::time::Instant>,

    touched: Vec<WidgetId>,
    run: Vec<WidgetId>,

    tip: Option<Tip>,
}

impl Ui {
    pub fn new(tokens: &Tokens) -> Ui {
        Ui::with_env(Env::for_tokens(tokens))
    }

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
            transparent: false,
            env,
            seen_epoch,
            themed_looks: Vec::new(),
            seen_images,
            waiting: Vec::new(),
            scale: 1.0,
            size: (0.0, 0.0),
            rtl: false,
            width_class: WidthClass::Regular,
            focus: None,
            hover: None,
            capture: None,
            pointer: None,
            last_click: None,
            last_click_time: None,
            pending_reveal: None,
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
            drop_hover: None,
            damage: Damage::default(),
            pending: true,
            quit: false,
            order: Vec::new(),
            order_stale: true,
            relaid: false,
            scratch_rects: Vec::new(),
            access: access::AccessQueue::default(),
            timers: Timers::default(),
            animating: Vec::new(),
            last_frame: None,
            touched: Vec::new(),
            run: Vec::new(),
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

    pub fn set_transparent(&mut self, on: bool) -> bool {
        if self.transparent == on {
            return false;
        }
        self.transparent = on;
        let root = self.root;
        if let Some(n) = self.node_mut(root) {
            n.widget = if on {
                Box::new(Container::new())
            } else {
                Box::new(Container::with_background())
            };
        }
        self.damage_all();
        true
    }

    pub fn opaque(&self) -> bool {
        !self.transparent
            && self.native.is_empty()
            && self.env.theme().window.bg.is_some_and(|c| c.a == u8::MAX)
    }

    pub fn env(&self) -> &Rc<Env> {
        &self.env
    }

    pub fn theme(&self) -> Ref<'_, Theme> {
        self.env.theme()
    }

    fn metrics(&self) -> Metrics {
        self.env.theme().metrics
    }

    pub fn set_tokens(&mut self, t: &Tokens) {
        if self.env.set_tokens(t) {
            self.sync_epoch();
        }
    }

    pub fn set_themed_look(
        &mut self,
        id: impl Into<WidgetId>,
        f: impl Fn(&Theme) -> LookOverride + 'static,
    ) {
        let id = id.into();
        let look = f(&self.env.theme());
        self.themed_looks.retain(|(w, _)| *w != id);
        self.themed_looks.push((id, Box::new(f)));
        self.set_look(id, look);
    }

    fn restyle_looks(&mut self) {
        let mut looks = std::mem::take(&mut self.themed_looks);
        looks.retain(|(id, _)| self.node(*id).is_some());
        for (id, f) in &looks {
            let look = f(&self.env.theme());
            self.set_look(*id, look);
        }
        self.themed_looks = looks;
    }

    pub fn refresh_env(&mut self) {
        self.sync_env();
    }

    pub fn set_app_style(&mut self, f: impl Fn(&mut Theme) + 'static) {
        self.env.set_app_style(f);
        self.sync_epoch();
    }

    pub fn set_render_config(&self, c: rot_text::RenderConfig) {
        match self.env.text.try_borrow_mut() {
            Ok(mut t) => t.set_render_config(c),
            Err(_) => stats::count(Stat::EnvReentry),
        }
    }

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

    fn reclass(&mut self) -> bool {
        let class = self.metrics().width_class(self.size.0);
        if class == self.width_class {
            return false;
        }
        self.width_class = class;
        self.events.push_back(Event::WidthClass(class));
        true
    }

    fn sync_epoch(&mut self) {
        let epoch = self.env.epoch();
        if epoch != self.seen_epoch {
            self.seen_epoch = epoch;
            self.restyle_looks();
            self.reclass();
            self.waiting.clear();
            self.invalidate_all();
            self.touch_all();
        }
    }

    pub fn set_rtl(&mut self, rtl: bool) {
        if self.rtl != rtl {
            self.rtl = rtl;
            self.invalidate_all();
        }
    }

    pub fn width_class(&self) -> WidthClass {
        self.width_class
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn buffer_size(&self) -> (u32, u32) {
        let p = snap(Bounds::from_size(self.size.0, self.size.1), self.scale);
        (p.w().max(1) as u32, p.h().max(1) as u32)
    }

    pub fn resize(&mut self, w: f32, h: f32, scale: f32) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        if (w, h) == self.size && scale == self.scale {
            return;
        }
        let rescaled = scale != self.scale;
        self.size = (w, h);
        self.scale = scale;
        if rescaled || self.reclass() {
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

    pub fn damage_bounds(&mut self, id: impl Into<WidgetId>, b: Bounds) {
        let scale = self.scale;
        if let Some(n) = self.node(id.into()) {
            let r = snap(b, scale).intersect(&n.px).intersect(&n.clip);
            self.damage.add(r);
        }
    }

    pub fn damage_region(&mut self, b: Bounds) {
        let r = snap(b, self.scale).intersect(&self.full_px());
        self.damage.add(r);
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

    pub fn take_damage(&mut self) -> Damage {
        self.layout();
        let full = self.full_px();
        self.damage.clip_to(full);
        std::mem::take(&mut self.damage)
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }

    pub fn set_title(&mut self, t: impl Into<String>) {
        self.surfaces.push(SurfaceRequest::SetTitle(t.into()));
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.surfaces.push(SurfaceRequest::SetFullscreen(on));
    }

    pub fn minimize(&mut self) {
        self.surfaces.push(SurfaceRequest::Minimize);
    }

    pub fn inhibit_idle(&mut self, on: bool) {
        self.surfaces.push(SurfaceRequest::InhibitIdle(on));
    }

    pub fn window_state(&self) -> (bool, bool) {
        self.window_state
    }

    pub fn set_window_state(&mut self, fullscreen: bool, maximized: bool) {
        if self.window_state != (fullscreen, maximized) {
            self.window_state = (fullscreen, maximized);
            self.events.push_back(Event::WindowState {
                fullscreen,
                maximized,
            });
        }
    }

    pub fn accept_drops(&mut self, id: impl Into<WidgetId>, mimes: &[&str]) {
        if let Some(n) = self.node_mut(id.into()) {
            n.drops = mimes.iter().map(|m| (*m).to_string()).collect();
        }
    }

    pub fn accept_drop_actions(
        &mut self,
        id: impl Into<WidgetId>,
        actions: DragActions,
        preferred: DragAction,
    ) {
        if let Some(n) = self.node_mut(id.into()) {
            n.drop_actions = (actions, preferred);
        }
    }

    pub fn drop_target(&mut self, x: f32, y: f32, offered: &[String]) -> Option<DropTarget> {
        self.layout();
        let mut at = self.hit(x, y);
        while let Some(id) = at {
            let n = self.node(id)?;
            if !self.is_disabled(id)
                && let Some(m) = n.drops.iter().find(|m| offered.contains(m))
            {
                return Some(DropTarget {
                    id,
                    mime: m.clone(),
                    actions: n.drop_actions.0,
                    preferred: n.drop_actions.1,
                });
            }
            at = n.parent;
        }
        None
    }

    pub fn drag_hover(&mut self, over: Option<(WidgetId, Point, DragAction)>) {
        let now = over.map(|o| o.0);
        if self.drop_hover != now {
            if let Some(old) = self.drop_hover {
                self.events.push_back(Event::DragLeave(old));
                self.damage_node(old);
            }
            self.drop_hover = now;
            if let Some(id) = now {
                self.damage_node(id);
            }
        }
        if let Some((id, at, action)) = over {
            self.events.push_back(Event::DragOver(id, at, action));
        }
    }

    pub fn dropped(&mut self, target: WidgetId, data: crate::ClipData, info: DropInfo) {
        self.drag_hover(None);
        if self.node(target).is_some() {
            self.events.push_back(Event::Dropped(target, data, info));
        }
    }

    pub fn start_drag(
        &mut self,
        source: impl Into<WidgetId>,
        data: crate::ClipData,
        actions: DragActions,
        icon: DragIcon,
    ) {
        self.capture = None;
        self.requests.push(Request::StartDrag {
            source: source.into(),
            data,
            actions,
            icon,
        });
    }

    pub fn drag_ended(&mut self, source: WidgetId, action: Option<DragAction>) {
        if self.node(source).is_some() {
            self.events.push_back(Event::DragEnded(source, action));
        }
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn next_event(&mut self) -> Option<Event> {
        let e = self.events.pop_front()?;
        if let Event::SelectionChanged(id, _)
        | Event::Activated(id, _)
        | Event::RowSelected(id, Some(_))
        | Event::RowActivated(id, _) = e
        {
            self.notify_picked(id);
        }
        Some(e)
    }

    fn notify_picked(&mut self, id: WidgetId) {
        let mut at = self.node(id).and_then(|n| n.parent);
        while let Some(p) = at {
            self.call(p, |w, cx| {
                w.child_picked(cx);
                false
            });
            at = self.node(p).and_then(|n| n.parent);
        }
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn take_surface_requests(&mut self) -> Vec<SurfaceRequest> {
        std::mem::take(&mut self.surfaces)
    }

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

    pub fn set_clipboard(&mut self, data: impl Into<crate::ClipData>) {
        self.requests.push(Request::SetClipboard(data.into()));
    }

    pub fn clear_clipboard_if(&mut self, data: impl Into<crate::ClipData>) {
        self.requests.push(Request::ClearClipboardIf(data.into()));
    }

    pub fn set_primary(&mut self, data: impl Into<crate::ClipData>) {
        self.requests.push(Request::SetPrimary(data.into()));
    }

    pub fn paste_as(&mut self, target: impl Into<WidgetId>, mimes: &[&str]) {
        self.requests.push(Request::PasteAs {
            target: target.into(),
            primary: false,
            mimes: mimes.iter().map(|m| m.to_string()).collect(),
        });
    }

    pub fn open_dialog(&mut self, spec: DialogSpec) -> DialogId {
        let id = DialogId(self.next_dialog);
        self.next_dialog += 1;
        self.surfaces.push(SurfaceRequest::OpenDialog {
            id,
            spec: Box::new(spec),
        });
        id
    }

    pub fn open_dialog_tagged<T: 'static>(&mut self, spec: DialogSpec, tag: T) -> DialogId {
        let id = self.open_dialog(spec);
        self.dialog_tags.push((id, Box::new(tag)));
        id
    }

    pub fn take_dialog_tag<T: 'static>(&mut self, id: DialogId) -> Option<T> {
        let i = self
            .dialog_tags
            .iter()
            .position(|(d, t)| *d == id && t.is::<T>())?;
        let (_, t) = self.dialog_tags.swap_remove(i);
        t.downcast().ok().map(|b| *b)
    }

    pub fn dialog_tag<T: 'static>(&self, id: DialogId) -> Option<&T> {
        self.dialog_tags
            .iter()
            .find(|(d, _)| *d == id)
            .and_then(|(_, t)| t.downcast_ref())
    }

    pub fn close_dialog(&mut self, id: DialogId) {
        self.dialog_tags.retain(|(d, _)| *d != id);
        self.surfaces.push(SurfaceRequest::CloseDialog(id));
    }

    pub fn update_dialog(&mut self, id: DialogId, update: impl FnOnce(&mut Ui) + 'static) {
        self.surfaces.push(SurfaceRequest::UpdateDialog {
            id,
            update: Box::new(update),
        });
    }

    pub fn new_like(&self) -> Ui {
        let mut ui = Ui::with_env(Rc::clone(&self.env));
        ui.rtl = self.rtl;
        ui
    }

    pub fn shortcuts(&self) -> &Shortcuts {
        &self.shortcuts
    }

    pub fn shortcuts_mut(&mut self) -> &mut Shortcuts {
        &mut self.shortcuts
    }

    pub fn bind_shortcut(
        &mut self,
        command: &str,
        chord: &str,
        scope: Scope,
    ) -> Result<(), ShortcutError> {
        self.shortcuts.bind(command, chord, scope)
    }

    pub fn set_tooltip(&mut self, id: impl Into<WidgetId>, text: Option<String>) {
        if let Some(n) = self.node_mut(id.into()) {
            n.tooltip = text;
        }
    }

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
