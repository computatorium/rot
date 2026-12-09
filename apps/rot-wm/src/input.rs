//! Input: key bindings, pointer focus rules, interactive move/resize,
//! touchpad gestures, touch and tablets.
//!
//! Keyboard focus always follows `State::focused()` (see
//! [`crate::state::Core::focus_target`]). The pointer focuses floating
//! windows on hover and anything on click; Super+left-drag moves and
//! Super+right-drag resizes floating windows. A client holding a
//! keyboard-shortcuts inhibitor (VMs, remote desktops) gets every key —
//! except VT switching and Super+Escape, which toggles the inhibitor off
//! and on so the compositor's bindings are always reachable. With
//! `[[input.keyboard_device]]` the keymap follows the device a key came
//! from. A horizontal touchpad swipe with `tag_swipe_fingers` (and Super,
//! unless disabled) switches to the previous/next tag; other gestures go
//! to the client (pointer-gestures-v1).

use rot_layout::{Rect, WindowId};
use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Device as _, DeviceCapability, Event,
    GestureBeginEvent, GestureEndEvent, GesturePinchUpdateEvent as GesturePinchUpdateEvent_,
    GestureSwipeUpdateEvent as GestureSwipeUpdateEvent_, InputBackend, InputEvent, InputTime,
    KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    ProximityState, TabletToolButtonEvent, TabletToolEvent, TabletToolProximityEvent,
    TabletToolTipEvent, TabletToolTipState, TouchEvent,
};
use smithay::input::keyboard::XkbConfig;
use smithay::input::tablet::{self, TabletDescriptor, TabletSeatTrait};
use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;

use smithay::desktop::WindowSurfaceType;
use smithay::desktop::{PopupKind, find_popup_root_surface, layer_map_for_output};
use smithay::input::keyboard::{FilterResult, KeyboardSource, Keysym};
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
use smithay::wayland::virtual_keyboard::{
    VirtualKeyboardBackend, VirtualKeyboardDevice, VirtualKeyboardKeyEvent,
};
use tracing::warn;

use crate::action::{Action, Mods, normalize};
use crate::state::Rot;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// Smallest floating size an interactive resize produces, logical px.
const MIN_SIZE: f64 = 48.0;

/// Logical px of horizontal travel that make a tag swipe.
const SWIPE_DISTANCE: f64 = 120.0;

enum KeyAction {
    Run(Action),
    SwitchVt(i32),
    ToggleInhibit,
    /// A key while locked without a live locker: start a new one.
    Relock,
}

/// A touchpad swipe the compositor took for tag switching.
pub struct Swipe {
    dx: f64,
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
            self.activity();
        }
        match event {
            InputEvent::Keyboard { event } => self.on_key::<I>(event),
            InputEvent::PointerMotion { event } => self.on_motion::<I>(event),
            InputEvent::PointerMotionAbsolute { event } => self.on_motion_absolute::<I>(event),
            InputEvent::PointerButton { event } => self.on_button::<I>(event),
            InputEvent::PointerAxis { event } => self.on_axis::<I>(event),
            InputEvent::GestureSwipeBegin { event } => self.on_swipe_begin::<I>(event),
            InputEvent::GestureSwipeUpdate { event } => self.on_swipe_update::<I>(event),
            InputEvent::GestureSwipeEnd { event } => self.on_swipe_end::<I>(event),
            InputEvent::GesturePinchBegin { event } => {
                let p = self.c.pointer.clone();
                p.gesture_pinch_begin(
                    self,
                    &GesturePinchBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        fingers: GestureBeginEvent::fingers(&event),
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => {
                let p = self.c.pointer.clone();
                p.gesture_pinch_update(
                    self,
                    &GesturePinchUpdateEvent {
                        time: event.time(),
                        delta: GesturePinchUpdateEvent_::delta(&event),
                        scale: GesturePinchUpdateEvent_::scale(&event),
                        rotation: GesturePinchUpdateEvent_::rotation(&event),
                    },
                );
            }
            InputEvent::GesturePinchEnd { event } => {
                let p = self.c.pointer.clone();
                p.gesture_pinch_end(
                    self,
                    &GesturePinchEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        cancelled: GestureEndEvent::cancelled(&event),
                    },
                );
            }
            InputEvent::GestureHoldBegin { event } => {
                let p = self.c.pointer.clone();
                p.gesture_hold_begin(
                    self,
                    &GestureHoldBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        fingers: GestureBeginEvent::fingers(&event),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => {
                let p = self.c.pointer.clone();
                p.gesture_hold_end(
                    self,
                    &GestureHoldEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time(),
                        cancelled: GestureEndEvent::cancelled(&event),
                    },
                );
            }
            InputEvent::TouchDown { event } => self.on_touch_down::<I>(event),
            InputEvent::TouchMotion { event } => self.on_touch_motion::<I>(event),
            InputEvent::TouchUp { event } => {
                if let Some(t) = self.c.seat.get_touch() {
                    t.up(
                        self,
                        &smithay::input::touch::UpEvent {
                            slot: TouchEvent::slot(&event),
                            serial: SERIAL_COUNTER.next_serial(),
                            time: event.time(),
                        },
                    );
                }
            }
            InputEvent::TouchFrame { .. } => {
                if let Some(t) = self.c.seat.get_touch() {
                    t.frame(self);
                }
            }
            InputEvent::TouchCancel { .. } => {
                if let Some(t) = self.c.seat.get_touch() {
                    t.cancel(self);
                }
            }
            InputEvent::TabletToolAxis { event } => self.on_tablet_axis::<I>(event),
            InputEvent::TabletToolProximity { event } => self.on_tablet_proximity::<I>(event),
            InputEvent::TabletToolTip { event } => {
                let tool = self.c.seat.tablet_seat().get_tool(&event.tool());
                if let Some(tool) = tool {
                    let serial = SERIAL_COUNTER.next_serial();
                    let time = event.time();
                    match event.tip_state() {
                        TabletToolTipState::Down => {
                            tool.down(self, &tablet::tool::DownEvent { serial, time });
                            self.click_focus(self.c.pointer.current_location());
                        }
                        TabletToolTipState::Up => {
                            tool.up(self, &tablet::tool::UpEvent { serial, time });
                        }
                    }
                    tool.frame(self, time);
                }
            }
            InputEvent::TabletToolButton { event } => {
                if let Some(tool) = self.c.seat.tablet_seat().get_tool(&event.tool()) {
                    let time = event.time();
                    tool.button(
                        self,
                        &tablet::tool::ButtonEvent {
                            serial: SERIAL_COUNTER.next_serial(),
                            button: event.button(),
                            state: event.button_state(),
                            time,
                        },
                    );
                    tool.frame(self, time);
                }
            }
            InputEvent::DeviceAdded { device } => {
                if device.has_capability(DeviceCapability::TabletTool) {
                    let dh = self.c.dh.clone();
                    self.c
                        .seat
                        .tablet_seat()
                        .add_wp_tablet(&dh, &TabletDescriptor::from(&device));
                }
                if device.has_capability(DeviceCapability::Touch)
                    && self.c.seat.get_touch().is_none()
                {
                    self.c.seat.add_touch();
                }
            }
            InputEvent::DeviceRemoved { device }
                if device.has_capability(DeviceCapability::TabletTool) =>
            {
                let ts = self.c.seat.tablet_seat();
                ts.remove_tablet(&TabletDescriptor::from(&device));
                if ts.count_tablets() == 0 {
                    ts.clear_tools();
                }
            }

            _ => {}
        }
    }

    /// Switch the keymap to the one configured for `device` (only with
    /// `[[input.keyboard_device]]` entries; no-op when unchanged).
    fn keymap_for_device(&mut self, device: &str) {
        // Nothing to do while the configured keymap is active and no
        // per-device keymaps exist (`None` = the configured keymap).
        if self.c.config.raw.input.keyboard_device.is_empty() && self.c.kb_device.is_none() {
            return;
        }
        let kb = self.c.config.keymap_for(device);
        let key = format!("{}|{}|{}|{}", kb.layout, kb.variant, kb.options, kb.model);
        if self.c.kb_device.as_deref() == Some(key.as_str()) {
            return;
        }
        let Some(k) = self.c.seat.get_keyboard() else {
            return;
        };
        let xkb = XkbConfig {
            rules: &kb.rules,
            model: &kb.model,
            layout: &kb.layout,
            variant: &kb.variant,
            options: (!kb.options.is_empty()).then(|| kb.options.clone()),
        };
        match k.set_xkb_config(self, xkb) {
            Ok(()) => self.c.kb_device = Some(key),
            Err(e) => warn!(device, error = ?e, "per-device keymap"),
        }
    }

    /// Focus what is under `pos` (touch/tablet tip).
    fn click_focus(&mut self, pos: Point<f64, Logical>) {
        if self.c.lock.is_locked() {
            return;
        }
        if let Some(id) = self.window_under(pos)
            && self.c.wm.state.focused() != Some(id)
        {
            self.c.wm.state.focus(id);
            self.c.layer_focus = None;
            self.apply();
        }
    }

    fn on_swipe_begin<I: InputBackend>(&mut self, event: I::GestureSwipeBeginEvent) {
        let g = &self.c.config.raw.input.gestures;
        let fingers = GestureBeginEvent::fingers(&event);
        let logo = self
            .c
            .seat
            .get_keyboard()
            .is_some_and(|k| k.modifier_state().logo);
        if g.tag_swipe_fingers != 0
            && fingers == g.tag_swipe_fingers
            && (logo || !g.tag_swipe_super)
            && !self.c.lock.is_locked()
        {
            self.c.swipe = Some(Swipe { dx: 0.0 });
            return;
        }
        let p = self.c.pointer.clone();
        p.gesture_swipe_begin(
            self,
            &GestureSwipeBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time(),
                fingers,
            },
        );
    }

    fn on_swipe_update<I: InputBackend>(&mut self, event: I::GestureSwipeUpdateEvent) {
        let delta = GestureSwipeUpdateEvent_::delta(&event);
        if let Some(s) = &mut self.c.swipe {
            s.dx += delta.x;
            return;
        }
        let p = self.c.pointer.clone();
        p.gesture_swipe_update(
            self,
            &GestureSwipeUpdateEvent {
                time: event.time(),
                delta,
            },
        );
    }

    fn on_swipe_end<I: InputBackend>(&mut self, event: I::GestureSwipeEndEvent) {
        let cancelled = GestureEndEvent::cancelled(&event);
        if let Some(s) = self.c.swipe.take() {
            if !cancelled && s.dx.abs() >= SWIPE_DISTANCE {
                // Fingers moving left reveal the next tag (content follows
                // the fingers), as on other touchpad desktops.
                let step = if s.dx < 0.0 { 1 } else { -1 };
                if let Err(e) = self.run(Action::ViewRelative(step)) {
                    warn!("tag swipe: {e}");
                }
            }
            return;
        }
        let p = self.c.pointer.clone();
        p.gesture_swipe_end(
            self,
            &GestureSwipeEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time(),
                cancelled,
            },
        );
    }

    /// Absolute device position on the focused output (touch screens and
    /// tablets map to one output).
    fn absolute_on_output<I: InputBackend, E: AbsolutePositionEvent<I>>(
        &self,
        event: &E,
    ) -> Option<Point<f64, Logical>> {
        let o = self.c.focused_output()?;
        let g = self.c.space.output_geometry(&o)?;
        Some(event.position_transformed(g.size) + g.loc.to_f64())
    }

    fn on_touch_down<I: InputBackend>(&mut self, event: I::TouchDownEvent) {
        let Some(t) = self.c.seat.get_touch() else {
            return;
        };
        let Some(pos) = self.absolute_on_output::<I, _>(&event) else {
            return;
        };
        self.click_focus(pos);
        let under = self.surface_under(pos);
        t.down(
            self,
            under,
            &smithay::input::touch::DownEvent {
                slot: TouchEvent::slot(&event),
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time(),
            },
        );
    }

    fn on_touch_motion<I: InputBackend>(&mut self, event: I::TouchMotionEvent) {
        let Some(t) = self.c.seat.get_touch() else {
            return;
        };
        let Some(pos) = self.absolute_on_output::<I, _>(&event) else {
            return;
        };
        let under = self.surface_under(pos);
        t.motion(
            self,
            under,
            &smithay::input::touch::MotionEvent {
                slot: TouchEvent::slot(&event),
                location: pos,
                time: event.time(),
            },
        );
    }

    fn on_tablet_axis<I: InputBackend>(&mut self, event: I::TabletToolAxisEvent) {
        let Some(pos) = self.absolute_on_output::<I, _>(&event) else {
            return;
        };
        let under = self.surface_under(pos);
        let tool = self.c.seat.tablet_seat().get_tool(&event.tool());
        let time = event.time();
        let p = self.c.pointer.clone();
        p.motion(
            self,
            under.clone(),
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        if let Some(tool) = tool {
            tool.axis(self, axis_frame::<I, _>(&event));
            tool.motion(
                self,
                under,
                &tablet::tool::MotionEvent {
                    location: pos,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
            tool.frame(self, time);
        }
        p.frame(self);
        self.queue_redraw_all();
    }

    fn on_tablet_proximity<I: InputBackend>(&mut self, event: I::TabletToolProximityEvent) {
        let Some(pos) = self.absolute_on_output::<I, _>(&event) else {
            return;
        };
        let dh = self.c.dh.clone();
        let ts = self.c.seat.tablet_seat();
        let desc = event.tool();
        let tool = match ts.get_tool(&desc) {
            Some(t) => t,
            None => ts.add_wp_tool(self, &dh, &desc),
        };
        let under = self.surface_under(pos);
        let tablet = ts.get_tablet(&TabletDescriptor::from(&event.device()));
        let time = event.time();
        let p = self.c.pointer.clone();
        p.motion(
            self,
            under.clone(),
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        p.frame(self);
        let Some(tablet) = tablet else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        match event.state() {
            ProximityState::In => tool.proximity_in(
                self,
                under,
                tablet,
                &tablet::tool::ProximityInEvent {
                    location: pos,
                    axis: Some(axis_frame::<I, _>(&event)),
                    serial,
                    time,
                },
            ),
            ProximityState::Out => {
                tool.proximity_out(self, &tablet::tool::ProximityOutEvent { serial, time });
            }
        }
        tool.frame(self, time);
    }

    fn on_key<I: InputBackend>(&mut self, event: I::KeyboardKeyEvent) {
        if event.state() == KeyState::Pressed {
            let dev = event.device();
            self.keymap_for_device(&dev.name());
        }
        self.key_input::<I>(event, KeyboardSource::MAIN, false);
    }

    /// Activate a virtual keyboard's own keymap (its keycodes mean nothing
    /// under another one); the next physical key restores the configured
    /// keymap through [`Self::keymap_for_device`].
    pub fn activate_virtual_keymap(&mut self, device: &VirtualKeyboardDevice) {
        let Some(keymap) = device.keymap() else {
            return; // the client uses the seat's keymap
        };
        let key = format!("virtual:{}", device.id());
        if self.c.kb_device.as_deref() == Some(key.as_str()) {
            return;
        }
        let Some(k) = self.c.seat.get_keyboard() else {
            return;
        };
        match k.set_keymap_from_keymap_file(self, keymap) {
            Ok(()) => self.c.kb_device = Some(key),
            Err(e) => warn!(error = ?e, "virtual keyboard keymap refused"),
        }
    }

    /// A key from a virtual keyboard (wtype, remote desktop): bindings
    /// apply as for real keys, VT switching does not.
    pub fn virtual_key(&mut self, event: VirtualKeyboardKeyEvent) {
        let dev = event.device();
        self.activate_virtual_keymap(&dev);
        self.key_input::<VirtualKeyboardBackend>(event, dev.source(), true);
    }

    fn key_input<I: InputBackend>(
        &mut self,
        event: I::KeyboardKeyEvent,
        source: KeyboardSource,
        from_virtual: bool,
    ) {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return;
        };
        let code = event.key_code();
        let state = event.state();
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time();
        // Shortcut inhibition of the focused surface (looked up before
        // `input`, which holds the keyboard lock while filtering).
        let inhibitor = kb.current_focus().and_then(|f| {
            self.c
                .seat
                .keyboard_shortcuts_inhibitor_for_surface(f.surface())
        });
        let has_inhibitor = inhibitor.is_some();
        let inhibited = inhibitor.as_ref().is_some_and(|i| i.is_active());
        let result = kb.input_from_source(
            source,
            self,
            code,
            state,
            serial,
            time,
            |rot, mods, handle| {
                if state == KeyState::Released {
                    // Swallow the release of a key whose press was a binding.
                    if rot.c_suppressed_remove(code.raw()) {
                        return FilterResult::Intercept(None);
                    }
                    return FilterResult::Forward;
                }
                let sym = handle.modified_sym().raw();
                if (Keysym::XF86_Switch_VT_1.raw()..=Keysym::XF86_Switch_VT_12.raw()).contains(&sym)
                {
                    rot.c_suppressed_add(code.raw());
                    let vt = (sym - Keysym::XF86_Switch_VT_1.raw() + 1) as i32;
                    return FilterResult::Intercept(Some(KeyAction::SwitchVt(vt)));
                }
                if rot.c.lock.is_locked() {
                    if !rot.c.lock.has_live_locker() {
                        rot.c_suppressed_add(code.raw());
                        return FilterResult::Intercept(Some(KeyAction::Relock));
                    }
                    return FilterResult::Forward;
                }
                // Super+Escape always reaches the compositor.
                if has_inhibitor && mods.logo && handle.modified_sym() == Keysym::Escape {
                    rot.c_suppressed_add(code.raw());
                    return FilterResult::Intercept(Some(KeyAction::ToggleInhibit));
                }
                if inhibited {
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
            },
        );
        match result.flatten() {
            Some(KeyAction::Run(a)) => {
                if let Err(e) = self.run(a) {
                    warn!("action failed: {e}");
                }
            }
            Some(KeyAction::SwitchVt(vt)) if !from_virtual => self.backend.change_vt(vt),
            Some(KeyAction::SwitchVt(_)) => {}
            Some(KeyAction::Relock) => self.spawn_lock(),
            Some(KeyAction::ToggleInhibit) => {
                if let Some(i) = inhibitor {
                    if i.is_active() {
                        i.inactivate();
                        tracing::info!(
                            "keyboard shortcuts restored to the compositor (Super+Escape)"
                        );
                    } else {
                        i.activate();
                        tracing::info!("keyboard shortcuts given back to the client");
                    }
                }
            }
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
        clamp_to_outputs(
            p,
            self.c
                .space
                .outputs()
                .filter_map(|o| self.c.space.output_geometry(o)),
        )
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
                time: event.time(),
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
        self.pointer_moved(pos, new_under, event.time());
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
        self.pointer_moved(pos, under, event.time());
    }

    fn pointer_moved(
        &mut self,
        pos: Point<f64, Logical>,
        under: Option<(WlSurface, Point<f64, Logical>)>,
        time: InputTime,
    ) {
        let pointer = self.c.pointer.clone();
        let old = pointer.current_location();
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
        self.queue_redraw_cursor(old, pos);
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
                time: event.time(),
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
                time: InputTime::now(),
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
        let mut frame = AxisFrame::new(event.time()).source(source);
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

/// An X11 window asked to be moved/resized (_NET_WM_MOVERESIZE): floating
/// only, and only while a button is held (the implicit grab).
pub fn start_x11_grab(rot: &mut Rot, id: WindowId, serial: Serial, resize: bool) {
    let floating = rot
        .c
        .wm
        .state
        .window(id)
        .is_some_and(|w| w.floating || w.scratchpad.is_some());
    if !floating {
        return;
    }
    let Some(start) = rot.c.pointer.grab_start_data() else {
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

/// `p` if it is on an output, else the nearest point on one (no outputs:
/// `p`). Allocation-free: runs for every pointer motion.
fn clamp_to_outputs(
    p: Point<f64, Logical>,
    outputs: impl Iterator<Item = smithay::utils::Rectangle<i32, Logical>>,
) -> Point<f64, Logical> {
    let mut best: Option<(f64, Point<f64, Logical>)> = None;
    for g in outputs {
        let g = g.to_f64();
        if g.contains(p) {
            return p;
        }
        let x = p.x.clamp(g.loc.x, g.loc.x + (g.size.w - 1.0).max(0.0));
        let y = p.y.clamp(g.loc.y, g.loc.y + (g.size.h - 1.0).max(0.0));
        let d = (x - p.x).powi(2) + (y - p.y).powi(2);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, Point::from((x, y))));
        }
    }
    best.map_or(p, |(_, q)| q)
}

/// The tablet axes that changed in this event.
fn axis_frame<I: InputBackend, E: TabletToolEvent<I>>(e: &E) -> tablet::tool::AxisFrame {
    tablet::tool::AxisFrame {
        pressure: e.pressure_has_changed().then(|| e.pressure()),
        distance: e.distance_has_changed().then(|| e.distance()),
        tilt: e.tilt_has_changed().then(|| e.tilt()),
        rotation: e.rotation_has_changed().then(|| e.rotation()),
        slider: e.slider_has_changed().then(|| e.slider_position()),
        wheel: e
            .wheel_has_changed()
            .then(|| (e.wheel_delta(), e.wheel_delta_discrete())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::utils::Rectangle;

    #[test]
    fn pointer_stays_on_outputs() {
        let a = Rectangle::<i32, Logical>::new((0, 0).into(), (100, 100).into());
        let b = Rectangle::<i32, Logical>::new((100, 20).into(), (50, 50).into());
        let p = |x, y| Point::<f64, Logical>::from((x, y));
        assert_eq!(
            clamp_to_outputs(p(50.0, 50.0), [a, b].into_iter()),
            p(50.0, 50.0)
        );
        assert_eq!(
            clamp_to_outputs(p(-5.0, 50.0), [a, b].into_iter()),
            p(0.0, 50.0)
        );
        // Below b, nearer to b than to a.
        assert_eq!(
            clamp_to_outputs(p(140.0, 90.0), [a, b].into_iter()),
            p(140.0, 69.0)
        );
        // A zero-size output must not panic.
        let z = Rectangle::<i32, Logical>::new((0, 0).into(), (0, 0).into());
        assert_eq!(clamp_to_outputs(p(5.0, 5.0), [z].into_iter()), p(0.0, 0.0));
        assert_eq!(
            clamp_to_outputs(p(5.0, 5.0), std::iter::empty()),
            p(5.0, 5.0)
        );
    }
}
