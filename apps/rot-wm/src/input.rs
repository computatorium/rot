use rot_layout::{Rect, Snap, WindowId, snap_floating};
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
use smithay::input::keyboard::{FilterResult, KeyboardSource, Keycode, Keysym};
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
use crate::config::FocusPolicy;
use crate::state::{Rot, SuperTap};

pub const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

enum KeyAction {
    Run(Action),
    SwitchVt(i32),
    ToggleInhibit,
    SwitcherCancel,

    Relock,

    Shortcut(crate::grabs::Hit, bool),
}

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
        if !matches!(
            event,
            InputEvent::Keyboard { .. }
                | InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::DeviceAdded { .. }
                | InputEvent::DeviceRemoved { .. }
        ) {
            self.c.super_tap = SuperTap::Idle;
        }
        match event {
            InputEvent::Keyboard { event } => self.on_key::<I>(event),
            InputEvent::SwitchToggle { event } => self.on_lid::<I>(event),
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

    fn keymap_for_device(&mut self, device: &str) {
        if self.c.config.raw.input.keyboard_device.is_empty() && self.c.kb_device.is_none() {
            return;
        }
        let kb = self.c.config.keymap_for(device);
        let (layout, variant) = (kb.layout(), kb.variant());
        let key = format!("{layout}|{variant}|{}|{}", kb.options, kb.model);
        if self.c.kb_device.as_deref() == Some(key.as_str()) {
            return;
        }
        let Some(k) = self.c.seat.get_keyboard() else {
            return;
        };
        let xkb = XkbConfig {
            rules: &kb.rules,
            model: &kb.model,
            layout: &layout,
            variant: &variant,
            options: (!kb.options.is_empty()).then(|| kb.options.clone()),
        };
        match k.set_xkb_config(self, xkb) {
            Ok(()) => self.c.kb_device = Some(key),
            Err(e) => warn!(device, error = ?e, "per-device keymap"),
        }
    }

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
        if g.tag_swipe_fingers.count() == Some(fingers)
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
            if !cancelled && s.dx.abs() >= self.c.config.raw.input.gestures.tag_swipe_distance {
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
        let old = self.c.pointer_location();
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
        self.queue_redraw_cursor(old, pos);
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

    pub fn activate_virtual_keymap(&mut self, device: &VirtualKeyboardDevice) {
        let Some(keymap) = device.keymap() else {
            return;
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

    pub fn virtual_key(&mut self, event: VirtualKeyboardKeyEvent) {
        let focus_protected = self
            .c
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| crate::protocols::protected_surface(f.surface()));
        if focus_protected {
            return;
        }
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
        let (code, state, time) = (event.key_code(), event.state(), event.time());
        if from_virtual {
            self.key_core(code, state, time, source, true);
        } else {
            self.access_key(code, state, time.millis());
        }
    }

    pub(crate) fn key_core(
        &mut self,
        code: Keycode,
        state: KeyState,
        time: InputTime,
        source: KeyboardSource,
        from_virtual: bool,
    ) {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();

        let inhibitor = kb.current_focus().and_then(|f| {
            self.c
                .seat
                .keyboard_shortcuts_inhibitor_for_surface(f.surface())
        });
        let has_inhibitor = inhibitor.is_some();
        let inhibited = inhibitor.as_ref().is_some_and(|i| i.is_active());
        let shielded = kb
            .current_focus()
            .is_some_and(|f| crate::protocols::protected_surface(f.surface()));
        let tap_ok = !self.c.config.raw.accessibility.sticky_keys
            && !self.c.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        let result = kb.input_from_source(
            source,
            self,
            code,
            state,
            serial,
            time,
            |rot, mods, handle| {
                let logo_key = matches!(handle.modified_sym(), Keysym::Super_L | Keysym::Super_R);
                rot.c.super_tap = match (state, logo_key, rot.c.super_tap) {
                    (KeyState::Pressed, true, _)
                        if tap_ok && !(mods.ctrl || mods.alt || mods.shift) =>
                    {
                        SuperTap::Armed
                    }
                    (KeyState::Released, true, SuperTap::Armed) => SuperTap::Fire,
                    _ => SuperTap::Idle,
                };
                if state == KeyState::Released {
                    rot.c.shell.note_modifiers(mods);
                    if let Some(hit) = rot.c.grabs.release(code.raw()) {
                        rot.c_suppressed_remove(code.raw());
                        return FilterResult::Intercept(Some(KeyAction::Shortcut(hit, false)));
                    }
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

                if has_inhibitor && mods.logo && handle.modified_sym() == Keysym::Escape {
                    rot.c_suppressed_add(code.raw());
                    return FilterResult::Intercept(Some(KeyAction::ToggleInhibit));
                }
                if inhibited {
                    return FilterResult::Forward;
                }
                if rot.c.shell.switching() && handle.modified_sym() == Keysym::Escape {
                    rot.c_suppressed_add(code.raw());
                    return FilterResult::Intercept(Some(KeyAction::SwitcherCancel));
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
                    if !shielded && let Some(hit) = rot.c.grabs.press(code.raw(), m, s) {
                        rot.c_suppressed_add(code.raw());
                        return FilterResult::Intercept(Some(KeyAction::Shortcut(hit, true)));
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
            Some(KeyAction::Shortcut(hit, pressed)) => self.c.shortcut(hit, pressed),
            Some(KeyAction::SwitcherCancel) => self.switcher_cancel(),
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
        if self.c.super_tap == SuperTap::Fire {
            self.c.super_tap = SuperTap::Idle;
            let open = !self.c.lock.is_locked() && !inhibited;
            if let Some(a) = self.c.config.super_tap.clone().filter(|_| open)
                && let Err(e) = self.run(a)
            {
                warn!("super tap action failed: {e}");
            }
        }
        if self.c.shell.take_release() {
            self.switcher_commit();
        }
        self.emit_keyboard();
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

        if !pointer.is_grabbed()
            && let Some(id) = self.window_under(pos)
            && self
                .c
                .wm
                .state
                .window(id)
                .is_some_and(|w| match self.c.config.raw.input.focus {
                    FocusPolicy::Click => false,
                    FocusPolicy::Floating => w.floating || w.scratchpad.is_some(),
                    FocusPolicy::Sloppy => true,
                })
            && self.c.wm.state.focused() != Some(id)
            && self.hit_is_window(pos)
        {
            self.c.wm.state.focus(id);
            self.c.layer_focus = None;
            self.apply();
        }
        self.queue_redraw_cursor(old, pos);
    }

    fn hit_is_window(&self, pos: Point<f64, Logical>) -> bool {
        self.surface_under(pos)
            .map(|(s, _)| self.root_surface(&s))
            .is_some_and(|r| self.c.window_id(&r).is_some())
    }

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
            if self.popup_open() && !hit.as_ref().is_some_and(|r| self.is_menu_surface(r)) {
                self.close_menu();
            }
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
                    return;
                }
            } else if let Some(root) = hit {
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
            } else if button == BTN_RIGHT
                && let Some(id) = self.frame_at(pos)
            {
                self.c.layer_focus = None;
                self.c.wm.state.focus(id);
                self.apply();
                self.window_menu(id, Some(pos));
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

    fn snap_move(&self, id: WindowId, r: Rect, reach: f64) -> Rect {
        let st = &self.c.wm.state;
        let area = st
            .window(id)
            .and_then(|w| w.output)
            .and_then(|o| st.output(o))
            .map(|o| o.area);
        let mut targets: Vec<Rect> = st
            .arrange()
            .into_iter()
            .filter(|p| p.visible && p.floating && p.id != id)
            .map(|p| p.rect)
            .collect();
        targets.extend(area);
        snap_floating(r, &targets, reach)
    }

    fn output_id_at(&self, pos: Point<f64, Logical>) -> Option<rot_layout::OutputId> {
        let o = self.c.space.output_under(pos).next()?;
        self.c.output_id(o)
    }

    fn on_axis<I: InputBackend>(&mut self, event: I::PointerAxisEvent) {
        let source = event.source();
        let input = &self.c.config.raw.input;
        let speed = match source {
            AxisSource::Wheel | AxisSource::WheelTilt => input.mouse.scroll_speed,
            _ => input.touchpad.scroll_speed,
        };
        let amount = |axis| {
            speed
                * event
                    .amount(axis)
                    .unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0)
        };
        let detents = |axis| {
            event
                .amount_v120(axis)
                .map(|d| rot_base::round_step(d * speed, 1.0) as i32)
        };
        let (h, v) = (amount(Axis::Horizontal), amount(Axis::Vertical));
        let mut frame = AxisFrame::new(event.time()).source(source);
        if h != 0.0 {
            frame = frame.value(Axis::Horizontal, h);
            if let Some(d) = detents(Axis::Horizontal) {
                frame = frame.v120(Axis::Horizontal, d);
            }
        }
        if v != 0.0 {
            frame = frame.value(Axis::Vertical, v);
            if let Some(d) = detents(Axis::Vertical) {
                frame = frame.v120(Axis::Vertical, d);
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

    pub fn start_float_grab(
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

pub fn start_client_move(rot: &mut Rot, id: WindowId, serial: Serial) {
    start_client_grab(rot, id, serial, false);
}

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

pub struct FloatGrab {
    start: GrabStartData<Rot>,
    id: WindowId,
    initial: Rect,

    resize: Option<(bool, bool)>,
}

impl FloatGrab {
    fn rect_for(&self, p: Point<f64, Logical>, min: f64) -> Rect {
        let (dx, dy) = (p.x - self.start.location.x, p.y - self.start.location.y);
        let r = self.initial;
        match self.resize {
            None => Rect::new(r.x + dx, r.y + dy, r.w, r.h),
            Some((left, top)) => {
                let w = if left { r.w - dx } else { r.w + dx }.max(min);
                let h = if top { r.h - dy } else { r.h + dy }.max(min);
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
        let mut r = self.rect_for(event.location, data.c.config.raw.general.min_window_size);
        if data.c.wm.state.window(self.id).is_none() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        let reach = data.c.config.raw.general.snap_distance;
        if self.resize.is_none() && reach > 0.0 {
            r = data.snap_move(self.id, r, reach);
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

    fn unset(&mut self, data: &mut Rot) {
        data.remember_places();
        let g = &data.c.config.raw.general;
        if self.resize.is_some() || !g.edge_tile || g.snap_distance <= 0.0 {
            return;
        }
        let reach = g.snap_distance;
        let p = data.c.pointer.current_location();
        let st = &data.c.wm.state;
        let Some(area) = st
            .window(self.id)
            .and_then(|w| w.output)
            .and_then(|o| st.output(o))
            .map(|o| o.area)
        else {
            return;
        };
        let at = rot_layout::Point { x: p.x, y: p.y };
        if let Some(region) = Snap::at_edge(at, area, reach) {
            data.c.wm.state.snap(self.id, region);
            data.apply();
        }
    }
}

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
