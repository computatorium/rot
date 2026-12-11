use std::time::Instant;

use sctk::reexports::client::protocol::{wl_keyboard, wl_pointer, wl_seat, wl_surface};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keymap, Keysym, Modifiers, RawModifiers};
use sctk::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use sctk::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit as sctk;

use crate::popup::KeyAction;
use crate::surfaces::SurfaceId;
use crate::widget::{CursorShape, Key, KeyPress, Mods};

use super::State;
use super::protocols::Proto;
use super::win::Kind;

impl State {
    pub(super) fn key_target(&self) -> Option<usize> {
        self.wins
            .iter()
            .rposition(|w| matches!(&w.kind, Kind::Popup(p) if p.grab))
            .or_else(|| self.kbd_focus.and_then(|id| self.idx(id)))
            .or_else(|| self.main_idx())
    }

    pub(super) fn update_cursor(&mut self) {
        let want = self
            .ptr_focus
            .and_then(|id| self.idx(id))
            .and_then(|i| self.win(i))
            .map_or(CursorShape::Default, |w| w.ui.cursor());
        if self.cursor == Some(want) {
            return;
        }
        let Some(dev) = &self.cursor_dev else { return };
        if self.cursor.is_none() && self.cursor_serial == 0 {
            return;
        }
        dev.set_shape(
            self.cursor_serial,
            match want {
                CursorShape::Default => Shape::Default,
                CursorShape::Text => Shape::Text,
                CursorShape::Pointer => Shape::Pointer,
                CursorShape::ResizeCol => Shape::ColResize,
                CursorShape::ResizeRow => Shape::RowResize,
                CursorShape::Crosshair => Shape::Crosshair,
            },
        );
        self.cursor = Some(want);
    }

    pub(super) fn on_key(&mut self, ev: KeyEvent, repeat: bool) {
        self.input_at = Some(Instant::now());
        let m = Mods {
            ctrl: self.mods.ctrl,
            alt: self.mods.alt,
            shift: self.mods.shift,
            logo: self.mods.logo,
        };
        let key = map_key(ev.keysym);
        let kp = KeyPress {
            key,
            mods: m,
            text: ev.utf8.filter(|t| !t.is_empty()),
            repeat,
        };
        self.hide_tooltip();
        let Some(i) = self.key_target() else { return };
        let Some(id) = self.win(i).map(|w| w.id) else {
            return;
        };
        let modal = self.modal_open();
        let Some(w) = self.wins.get_mut(i) else {
            return;
        };
        match &mut w.kind {
            Kind::Surface(_) => {
                if modal {
                    return;
                }
                let sid = SurfaceId::new(id);
                let used = self
                    .with_app(|app, h| app.key(h, sid, &kp))
                    .unwrap_or(false);
                if !used && let Some(w) = self.idx(id).and_then(|i| self.win_mut(i)) {
                    w.ui.key(kp);
                }
            }
            Kind::Popup(p) => match p.content.key(&mut w.ui, &kp) {
                KeyAction::Pass => w.ui.key(kp),
                KeyAction::Used => {}
                KeyAction::Close(r) => self.finish_popup(id, r),
            },
            Kind::Dialog(_) => w.ui.key(kp),
        }
    }
}

pub(super) fn map_key(k: Keysym) -> Key {
    match k {
        Keysym::Escape => Key::Escape,
        Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => Key::Enter,
        Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::KP_Tab => Key::Tab,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Insert | Keysym::KP_Insert => Key::Insert,
        Keysym::Left | Keysym::KP_Left => Key::Left,
        Keysym::Right | Keysym::KP_Right => Key::Right,
        Keysym::Up | Keysym::KP_Up => Key::Up,
        Keysym::Down | Keysym::KP_Down => Key::Down,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::space | Keysym::KP_Space => Key::Space,
        k if (Keysym::F1.raw()..=Keysym::F24.raw()).contains(&k.raw()) => {
            Key::F((k.raw() - Keysym::F1.raw() + 1) as u8)
        }
        k => match k.key_char() {
            Some(c) if !c.is_control() => Key::Char(c.to_lowercase().next().unwrap_or(c)),
            _ => Key::Other,
        },
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.seat.is_none() {
            self.seat = Some(seat.clone());
        }
        if self.data_device.is_none()
            && let Some(m) = &self.ddm
        {
            self.data_device = Some(m.get_data_device(qh, &seat));
        }
        if self.primary_device.is_none()
            && let Some(m) = &self.psm
        {
            self.primary_device = Some(m.get_selection_device(qh, &seat));
        }
        if self.text_input.is_none()
            && let Some(m) = &self.ti_mgr
        {
            self.text_input = Some(m.get_text_input(&seat, qh, Proto));
        }
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            let cb = Box::new(|st: &mut State, _: &wl_keyboard::WlKeyboard, e: KeyEvent| {
                st.on_key(e, true);
            });
            match self
                .seat_state
                .get_keyboard_with_repeat(qh, &seat, None, self.handle.clone(), cb)
            {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => eprintln!("rot-ui: keyboard: {e}"),
            }
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    self.cursor_dev = self.cursor_mgr.as_ref().map(|m| m.get_shape_device(&p, qh));
                    self.pointer = Some(p);
                }
                Err(e) => eprintln!("rot-ui: pointer: {e}"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(d) = self.cursor_dev.take() {
                d.destroy();
            }
            p.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        serial: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.serial = serial;
        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.wins.get_mut(i)
        {
            self.kbd_focus = Some(w.id);
            w.ui.set_window_focused(true);
            #[cfg(feature = "accessibility")]
            if Some(i) == self.main_idx()
                && let Some(a) = &mut self.a11y
            {
                a.focus_changed(true);
            }
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.wins.get_mut(i)
        {
            if self.kbd_focus == Some(w.id) {
                self.kbd_focus = None;
            }
            w.ui.set_window_focused(false);
            #[cfg(feature = "accessibility")]
            if Some(i) == self.main_idx()
                && let Some(a) = &mut self.a11y
            {
                a.focus_changed(false);
            }
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        e: KeyEvent,
    ) {
        self.serial = serial;
        self.on_key(e, false);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        e: KeyEvent,
    ) {
        self.on_key(e, true);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_keymap(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        keymap: Keymap<'_>,
    ) {
        self.layouts = super::lock::layout_names(&keymap.as_string());
        self.keyboard_changed();
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        m: Modifiers,
        _: RawModifiers,
        layout: u32,
    ) {
        self.mods = m;
        self.layout_index = layout;
        self.keyboard_changed();
        let mods = Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            logo: m.logo,
        };
        for w in &mut self.wins {
            w.ui.set_modifiers(mods);
        }
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            let Some(i) = self.win_at(&e.surface) else {
                continue;
            };
            let Some((id, surface_kind)) = self
                .win(i)
                .map(|w| (w.id, matches!(w.kind, Kind::Surface(_))))
            else {
                continue;
            };

            let blocked = surface_kind && self.modal_open();
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            let Some(win) = self.wins.get_mut(i) else {
                continue;
            };
            let ui = &mut win.ui;
            match e.kind {
                PointerEventKind::Enter { serial } => {
                    self.cursor_serial = serial;
                    self.cursor = None;
                    self.ptr_focus = Some(id);
                    if !blocked {
                        ui.pointer_move(x, y);
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if self.ptr_focus == Some(id) {
                        self.ptr_focus = None;
                    }
                    ui.pointer_leave();
                }
                PointerEventKind::Motion { .. } if !blocked => {
                    ui.pointer_move(x, y);
                    self.input_at = Some(Instant::now());
                }
                PointerEventKind::Press {
                    button,
                    serial,
                    time,
                } => {
                    self.serial = serial;
                    if !blocked {
                        self.input_at = Some(Instant::now());
                        ui.pointer_move(x, y);
                        ui.pointer_button(button, true, time);
                        self.hide_tooltip();
                    }
                }
                PointerEventKind::Release {
                    button,
                    serial,
                    time,
                } => {
                    self.serial = serial;
                    if !blocked {
                        self.input_at = Some(Instant::now());
                        ui.pointer_move(x, y);
                        ui.pointer_button(button, false, time);
                    }
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } if !blocked => {
                    let v120 = |a: &sctk::seat::pointer::AxisScroll| {
                        if a.value120 != 0 {
                            a.value120
                        } else {
                            a.discrete * 120
                        }
                    };
                    ui.scroll(
                        horizontal.absolute as f32,
                        vertical.absolute as f32,
                        v120(&horizontal),
                        v120(&vertical),
                    );
                }
                _ => {}
            }
        }
    }
}
