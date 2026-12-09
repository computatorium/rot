//! Keyboard focus target: a Wayland surface, or an X11 window (which must
//! also be told through X11 — `SetInputFocus`/`WM_TAKE_FOCUS` — that it
//! has focus, so it cannot be represented by its wl_surface alone).
//! Pointer and touch focus stay plain `WlSurface`s: Smithay's X11 pointer
//! target only forwards to the window's wl_surface.

use std::borrow::Cow;

use smithay::backend::input::{InputTime, KeyState};
use smithay::desktop::PopupKind;
use smithay::input::Seat;
use smithay::input::keyboard::{KeyboardTarget, KeysymHandle, ModifiersState};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{IsAlive, Serial};
use smithay::wayland::seat::WaylandFocus;
use smithay::xwayland::X11Surface;

use crate::state::Rot;

#[derive(Clone, Debug, PartialEq)]
pub enum KbTarget {
    Surface(WlSurface),
    /// An X11 window and its (already associated) wl_surface.
    X11(Box<X11Surface>, WlSurface),
}

impl KbTarget {
    /// The Wayland surface that receives wl_keyboard events.
    pub fn surface(&self) -> &WlSurface {
        match self {
            KbTarget::Surface(s) | KbTarget::X11(_, s) => s,
        }
    }

    /// Focus target for an X11 window (None until XWayland associated its
    /// wl_surface).
    pub fn x11(x: &X11Surface) -> Option<KbTarget> {
        x.wl_surface()
            .map(|s| KbTarget::X11(Box::new(x.clone()), s))
    }
}

impl IsAlive for KbTarget {
    fn alive(&self) -> bool {
        match self {
            KbTarget::Surface(s) => s.alive(),
            KbTarget::X11(x, s) => x.alive() && s.alive(),
        }
    }
}

impl WaylandFocus for KbTarget {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        Some(Cow::Borrowed(self.surface()))
    }
}

impl From<WlSurface> for KbTarget {
    fn from(s: WlSurface) -> Self {
        KbTarget::Surface(s)
    }
}

impl From<PopupKind> for KbTarget {
    fn from(p: PopupKind) -> Self {
        KbTarget::Surface(p.wl_surface().clone())
    }
}

impl From<KbTarget> for WlSurface {
    fn from(t: KbTarget) -> Self {
        match t {
            KbTarget::Surface(s) | KbTarget::X11(_, s) => s,
        }
    }
}

macro_rules! each {
    ($self:ident, $t:ident => $e:expr) => {
        match $self {
            KbTarget::Surface($t) => $e,
            KbTarget::X11($t, _) => {
                let $t: &X11Surface = $t;
                $e
            }
        }
    };
}

impl KeyboardTarget<Rot> for KbTarget {
    fn enter(&self, seat: &Seat<Rot>, data: &mut Rot, keys: Vec<KeysymHandle<'_>>, serial: Serial) {
        each!(self, t => KeyboardTarget::enter(t, seat, data, keys, serial))
    }

    fn leave(&self, seat: &Seat<Rot>, data: &mut Rot, serial: Serial) {
        each!(self, t => KeyboardTarget::leave(t, seat, data, serial))
    }

    fn key(
        &self,
        seat: &Seat<Rot>,
        data: &mut Rot,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: InputTime,
    ) {
        each!(self, t => KeyboardTarget::key(t, seat, data, key, state, serial, time))
    }

    fn key_repeat(
        &self,
        seat: &Seat<Rot>,
        data: &mut Rot,
        key: KeysymHandle<'_>,
        serial: Serial,
        time: InputTime,
    ) {
        each!(self, t => KeyboardTarget::key_repeat(t, seat, data, key, serial, time))
    }

    fn modifiers(
        &self,
        seat: &Seat<Rot>,
        data: &mut Rot,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        each!(self, t => KeyboardTarget::modifiers(t, seat, data, modifiers, serial))
    }
}
