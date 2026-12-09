//! Input: key bindings, pointer focus rules and interactive move/resize.
//!
//! Keyboard focus always follows `State::focused()` (see
//! [`crate::state::Core::focus_target`]). The pointer focuses floating
//! windows on hover and anything on click; Super+left-drag moves and
//! Super+right-drag resizes floating windows.

use rot_layout::{Rect, WindowId};
use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
    KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::desktop::WindowSurfaceType;
use smithay::desktop::{PopupKind, find_popup_root_surface, layer_map_for_output};
use smithay::input::keyboard::{FilterResult, Keysym};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
    GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
    GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData, MotionEvent, PointerGrab,
    PointerInnerHandle, RelativeMotionEvent,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, SERIAL_COUNTER, Serial};
use smithay::wayland::compositor::get_parent;
use smithay::wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint};
use smithay::wayland::shell::wlr_layer::KeyboardInteractivity;
use tracing::warn;

use crate::action::{Action, Mods, normalize};
use crate::state::Rot;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// Smallest floating size an interactive resize produces, logical px.
const MIN_SIZE: f64 = 48.0;

enum KeyAction {
    Run(Action),
    SwitchVt(i32),
}

impl Rot {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        let activity = !matches!(
            event,
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
        );
        if activity {
            let seat = self.c.seat.clone();
            self.c.idle_notifier.notify_activity(&seat);
        }
        match event {
            InputEvent::Keyboard { event } => self.on_key::<I>(event),
            InputEvent::PointerMotion { event } => self.on_motion::<I>(event),
            InputEvent::PointerMotionAbsolute { event } => self.on_motion_absolute::<I>(event),
            InputEvent::PointerButton { event } => self.on_button::<I>(event),
            InputEvent::PointerAxis { event } => self.on_axis::<I>(event),
            _ => {}
        }
    }

    fn on_key<I: InputBackend>(&mut self, event: I::KeyboardKeyEvent) {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return;
        };
        let code = event.key_code();
        let state = event.state();
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time_msec(&event);
        let result = kb.input(self, code, state, serial, time, |rot, mods, handle| {
            if state == KeyState::Released {
                // Swallow the release of a key whose press was a binding.
                if rot.c_suppressed_remove(code.raw()) {
                    return FilterResult::Intercept(None);
                }
                return FilterResult::Forward;
            }
            let sym = handle.modified_sym().raw();
            if (Keysym::XF86_Switch_VT_1.raw()..=Keysym::XF86_Switch_VT_12.raw()).contains(&sym) {
                rot.c_suppressed_add(code.raw());
                let vt = (sym - Keysym::XF86_Switch_VT_1.raw() + 1) as i32;
                return FilterResult::Intercept(Some(KeyAction::SwitchVt(vt)));
            }
            if rot.c.lock.is_locked() {
                return FilterResult::Forward;
            }
            let m = Mods {
                logo: mods.logo,
                ctrl: mods.ctrl,
                alt: mods.alt,
                shift: mods.shift,
            };
            let mut syms: Vec<Keysym> = handle.raw_syms();
            if let Some(s) = handle.raw_latin_sym_or_raw_current_sym() {
                syms.push(s);
            }
            for s in syms {
                let s = normalize(s);
                if let Some(b) = rot
                    .c
                    .config
                    .bindings
                    .iter()
                    .find(|b| b.combo.mods == m && b.combo.sym == s)
                {
                    let a = b.action.clone();
                    rot.c_suppressed_add(code.raw());
                    return FilterResult::Intercept(Some(KeyAction::Run(a)));
                }
            }
            FilterResult::Forward
        });
        match result.flatten() {
            Some(KeyAction::Run(a)) => {
                if let Err(e) = self.run(a) {
                    warn!("action failed: {e}");
                }
            }
            Some(KeyAction::SwitchVt(vt)) => self.backend.change_vt(vt),
            None => {}
        }
    }

    fn c_suppressed_add(&mut self, code: u32) {
        if !self.c.suppressed.contains(&code) {
            self.c.suppressed.push(code);
        }
    }

    fn c_suppressed_remove(&mut self, code: u32) -> bool {
        let before = self.c.suppressed.len();
        self.c.suppressed.retain(|&c| c != code);
        before != self.c.suppressed.len()
    }

    /// Clamp a point into the union of outputs.
    fn clamp(&self, p: Point<f64, Logical>) -> Point<f64, Logical> {
        let geos: Vec<_> = self
            .c
            .space
            .outputs()
            .filter_map(|o| self.c.space.output_geometry(o))
            .collect();
        if geos.is_empty() || geos.iter().any(|g| g.to_f64().contains(p)) {
            return p;
        }
        // Nearest point on any output.
        geos.iter()
            .map(|g| {
                let g = g.to_f64();
                let x = p.x.clamp(g.loc.x, g.loc.x + g.size.w - 1.0);
                let y = p.y.clamp(g.loc.y, g.loc.y + g.size.h - 1.0);
                Point::from((x, y))
            })
            .min_by(|a, b| {
                let da = (a.x - p.x).powi(2) + (a.y - p.y).powi(2);
                let db = (b.x - p.x).powi(2) + (b.y - p.y).powi(2);
                da.total_cmp(&db)
            })
            .unwrap_or(p)
    }

    fn on_motion<I: InputBackend>(&mut self, event: I::PointerMotionEvent) {
        let pointer = self.c.pointer.clone();
        let mut pos = pointer.current_location();
        let under = self.surface_under(pos);

        let mut locked = false;
        let mut confined = false;
        let mut region = None;
        if let Some((surface, loc)) = &under {
            with_pointer_constraint(surface, &pointer, |c| match c {
                Some(c) if c.is_active() => {
                    if !c
                        .region()
                        .is_none_or(|r| r.contains((pos - *loc).to_i32_round()))
                    {
                        return;
                    }
                    match &*c {
                        PointerConstraint::Locked(_) => locked = true,
                        PointerConstraint::Confined(cf) => {
                            confined = true;
                            region = cf.region().cloned();
                        }
                    }
                }
                _ => {}
            });
        }
        pointer.relative_motion(
            self,
            under.clone(),
            &RelativeMotionEvent {
                delta: event.delta(),
                delta_unaccel: event.delta_unaccel(),
                utime: event.time(),
            },
        );
        if locked {
            pointer.frame(self);
            return;
        }
        pos += event.delta();
        pos = self.clamp(pos);
        let new_under = self.surface_under(pos);
        if confined && let Some((surface, loc)) = &under {
            if new_under.as_ref().map(|(s, _)| s) != Some(surface) {
                pointer.frame(self);
                return;
            }
            if let Some(r) = region
                && !r.contains((pos - *loc).to_i32_round())
            {
                pointer.frame(self);
                return;
            }
        }
        self.pointer_moved(pos, new_under, event.time_msec());
        // Activate a constraint the pointer just entered.
        if let Some((surface, loc)) = self.surface_under(pos) {
            with_pointer_constraint(&surface, &pointer, |c| {
                if let Some(c) = c
                    && !c.is_active()
                    && c.region()
                        .is_none_or(|r| r.contains((pos - loc).to_i32_round()))
                {
                    c.activate();
                }
            });
        }
    }

    fn on_motion_absolute<I: InputBackend>(&mut self, event: I::PointerMotionAbsoluteEvent) {
        // Absolute devices (tablets, VM pointers, the nested window) map
        // onto the bounding box of all outputs.
        let bbox = self
            .c
            .space
            .outputs()
            .filter_map(|o| self.c.space.output_geometry(o))
            .reduce(|a, b| a.merge(b));
        let Some(bbox) = bbox else { return };
        let pos = event.position_transformed(bbox.size) + bbox.loc.to_f64();
        let under = self.surface_under(pos);
        self.pointer_moved(pos, under, event.time_msec());
    }

    fn pointer_moved(
        &mut self,
        pos: Point<f64, Logical>,
        under: Option<(WlSurface, Point<f64, Logical>)>,
        time: u32,
    ) {
        let pointer = self.c.pointer.clone();
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
        // Focus follows the mouse for floating windows only.
        if !pointer.is_grabbed()
            && let Some(id) = self.window_under(pos)
            && self
                .c
                .wm
                .state
                .window(id)
                .is_some_and(|w| w.floating || w.scratchpad.is_some())
            && self.c.wm.state.focused() != Some(id)
            && self.hit_is_window(pos)
        {
            self.c.wm.state.focus(id);
            self.c.layer_focus = None;
            self.apply();
        }
        self.queue_redraw_all();
    }

    /// True if the topmost surface at `pos` belongs to a window (not a
    /// layer surface drawn above it).
    fn hit_is_window(&self, pos: Point<f64, Logical>) -> bool {
        self.surface_under(pos)
            .map(|(s, _)| self.root_surface(&s))
            .is_some_and(|r| self.c.window_id(&r).is_some())
    }

    /// Toplevel/layer surface owning `s` (through subsurfaces and popups).
    fn root_surface(&self, s: &WlSurface) -> WlSurface {
        let mut root = s.clone();
        loop {
            while let Some(p) = get_parent(&root) {
                root = p;
            }
            match self.c.popups.find_popup(&root) {
                Some(p @ PopupKind::Xdg(_)) => match find_popup_root_surface(&p) {
                    Ok(r) if r != root => root = r,
                    _ => return root,
                },
                _ => return root,
            }
        }
    }

    fn on_button<I: InputBackend>(&mut self, event: I::PointerButtonEvent) {
        let pointer = self.c.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        let button = event.button_code();
        let state = event.state();
        if state == ButtonState::Pressed && !pointer.is_grabbed() && !self.c.lock.is_locked() {
            let pos = pointer.current_location();
            let logo = self
                .c
                .seat
                .get_keyboard()
                .is_some_and(|k| k.modifier_state().logo);
            let hit = self.surface_under(pos).map(|(s, _)| self.root_surface(&s));
            let win = hit.as_ref().and_then(|r| self.c.window_id(r));
            if let Some(id) = win {
                let floating = self
                    .c
                    .wm
                    .state
                    .window(id)
                    .is_some_and(|w| w.floating || w.scratchpad.is_some());
                self.c.wm.state.focus(id);
                self.c.layer_focus = None;
                self.apply();
                if logo && floating && (button == BTN_LEFT || button == BTN_RIGHT) {
                    let start = GrabStartData {
                        focus: None,
                        button,
                        location: pos,
                    };
                    self.start_float_grab(id, start, serial, button == BTN_RIGHT);
                    return; // the click belongs to the compositor
                }
            } else if let Some(root) = hit {
                // A layer surface that wants the keyboard on demand.
                let wants = self.c.outputs.iter().any(|e| {
                    layer_map_for_output(&e.output)
                        .layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)
                        .is_some_and(|l| {
                            l.cached_state().keyboard_interactivity != KeyboardInteractivity::None
                        })
                });
                if wants {
                    self.c.layer_focus = Some(root);
                    self.update_focus();
                }
            } else if let Some(oid) = self.output_id_at(pos) {
                self.c.layer_focus = None;
                self.c.wm.state.focus_output(oid);
                self.apply();
            }
        }
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state,
                serial,
                time: event.time_msec(),
            },
        );
        pointer.frame(self);
    }

    /// Re-evaluate pointer focus without movement (lock/unlock changed
    /// what is under the pointer).
    pub fn refresh_pointer_focus(&mut self) {
        let pointer = self.c.pointer.clone();
        if pointer.is_grabbed() {
            return;
        }
        let pos = pointer.current_location();
        let under = self.surface_under(pos);
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: 0,
            },
        );
        pointer.frame(self);
    }

    fn output_id_at(&self, pos: Point<f64, Logical>) -> Option<rot_layout::OutputId> {
        let o = self.c.space.output_under(pos).next()?;
        self.c.output_id(o)
    }

    fn on_axis<I: InputBackend>(&mut self, event: I::PointerAxisEvent) {
        let source = event.source();
        let amount = |axis| {
            event
                .amount(axis)
                .unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0)
        };
        let (h, v) = (amount(Axis::Horizontal), amount(Axis::Vertical));
        let mut frame = AxisFrame::new(event.time_msec()).source(source);
        if h != 0.0 {
            frame = frame.value(Axis::Horizontal, h);
            if let Some(d) = event.amount_v120(Axis::Horizontal) {
                frame = frame.v120(Axis::Horizontal, d as i32);
            }
        }
        if v != 0.0 {
            frame = frame.value(Axis::Vertical, v);
            if let Some(d) = event.amount_v120(Axis::Vertical) {
                frame = frame.v120(Axis::Vertical, d as i32);
            }
        }
        if source == AxisSource::Finger {
            if event.amount(Axis::Horizontal) == Some(0.0) {
                frame = frame.stop(Axis::Horizontal);
            }
            if event.amount(Axis::Vertical) == Some(0.0) {
                frame = frame.stop(Axis::Vertical);
            }
        }
        let pointer = self.c.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn start_float_grab(
        &mut self,
        id: WindowId,
        start: GrabStartData<Rot>,
        serial: Serial,
        resize: bool,
    ) {
        let Some(rect) = self
            .c
            .wm
            .state
            .arrange()
            .into_iter()
            .find(|p| p.id == id && p.visible)
            .map(|p| p.rect)
        else {
            return;
        };
        let c = rect.center();
        let edges = (start.location.x < c.x, start.location.y < c.y);
        let grab = FloatGrab {
            start,
            id,
            initial: rect,
            resize: resize.then_some(edges),
        };
        self.c
            .pointer
            .clone()
            .set_grab(self, grab, serial, Focus::Clear);
    }
}

/// A client asked to be moved (CSD title bar drag): floating only.
pub fn start_client_move(rot: &mut Rot, id: WindowId, serial: Serial) {
    start_client_grab(rot, id, serial, false);
}

/// A client asked to be resized (CSD edge drag): floating only.
pub fn start_client_resize(rot: &mut Rot, id: WindowId, serial: Serial) {
    start_client_grab(rot, id, serial, true);
}

fn start_client_grab(rot: &mut Rot, id: WindowId, serial: Serial, resize: bool) {
    let pointer = rot.c.pointer.clone();
    if !pointer.has_grab(serial) {
        return;
    }
    let floating = rot
        .c
        .wm
        .state
        .window(id)
        .is_some_and(|w| w.floating || w.scratchpad.is_some());
    if !floating {
        return;
    }
    let Some(start) = pointer.grab_start_data() else {
        return;
    };
    rot.start_float_grab(id, start, serial, resize);
}

/// Interactive move (or corner resize) of a floating window. Geometry goes
/// through `State::move_floating`, so clamping and stacking stay in
/// rot-layout.
pub struct FloatGrab {
    start: GrabStartData<Rot>,
    id: WindowId,
    initial: Rect,
    /// Resizing from (left, top) edges; `None` = move.
    resize: Option<(bool, bool)>,
}

impl FloatGrab {
    fn rect_for(&self, p: Point<f64, Logical>) -> Rect {
        let (dx, dy) = (p.x - self.start.location.x, p.y - self.start.location.y);
        let r = self.initial;
        match self.resize {
            None => Rect::new(r.x + dx, r.y + dy, r.w, r.h),
            Some((left, top)) => {
                let w = if left { r.w - dx } else { r.w + dx }.max(MIN_SIZE);
                let h = if top { r.h - dy } else { r.h + dy }.max(MIN_SIZE);
                let x = if left { r.right() - w } else { r.x };
                let y = if top { r.bottom() - h } else { r.y };
                Rect::new(x, y, w, h)
            }
        }
    }
}

impl PointerGrab<Rot> for FloatGrab {
    fn motion(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        handle.motion(data, None, event);
        let r = self.rect_for(event.location);
        if data.c.wm.state.window(self.id).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        data.c.wm.state.move_floating(self.id, r);
        data.apply();
    }

    fn relative_motion(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&self.start.button) {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        details: AxisFrame,
    ) {
        handle.axis(data, details);
    }

    fn frame(&mut self, data: &mut Rot, handle: &mut PointerInnerHandle<'_, Rot>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event);
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event);
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event);
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event);
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event);
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event);
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event);
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Rot,
        handle: &mut PointerInnerHandle<'_, Rot>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event);
    }

    fn start_data(&self) -> &GrabStartData<Rot> {
        &self.start
    }

    fn unset(&mut self, _data: &mut Rot) {}
}
