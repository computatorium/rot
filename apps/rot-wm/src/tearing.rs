//! `wp-tearing-control-v1`: records each surface's presentation hint
//! (vsync or async). The policy is [`crate::backend::tearing_allowed`]:
//! only with `general.allow_tearing = true`, only for the fullscreen
//! window on top. Presenting with async page flips is blocked on Smithay
//! (see the `wm-tearing-async` gap in the DRM backend), so for now the
//! hint is recorded and reported but frames stay vsynced — which the
//! protocol permits (the hint is advisory).

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::reexports::wayland_protocols::wp::tearing_control::v1::server::{
    wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
    wp_tearing_control_v1::{self, WpTearingControlV1},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::wayland::compositor::with_states;

use crate::state::Rot;

/// A surface's presentation hint (true = async/tearing wanted).
#[derive(Default)]
struct TearingHint(AtomicBool);

/// Whether `surface` asked for async (tearing) presentation.
pub fn wants_tearing(surface: &WlSurface) -> bool {
    with_states(surface, |st| {
        st.data_map
            .get::<TearingHint>()
            .is_some_and(|h| h.0.load(Ordering::Relaxed))
    })
}

fn set_hint(surface: &WlSurface, on: bool) {
    with_states(surface, |st| {
        st.data_map
            .insert_if_missing_threadsafe(TearingHint::default);
        if let Some(h) = st.data_map.get::<TearingHint>() {
            h.0.store(on, Ordering::Relaxed);
        }
    });
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Rot, WpTearingControlManagerV1, ()>(1, ());
}

impl GlobalDispatch<WpTearingControlManagerV1, ()> for Rot {
    fn bind(
        _rot: &mut Rot,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WpTearingControlManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Rot>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<WpTearingControlManagerV1, ()> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        _manager: &WpTearingControlManagerV1,
        request: wp_tearing_control_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Rot>,
    ) {
        if let wp_tearing_control_manager_v1::Request::GetTearingControl { id, surface } = request {
            set_hint(&surface, false);
            init.init(id, surface);
        }
    }
}

impl Dispatch<WpTearingControlV1, WlSurface> for Rot {
    fn request(
        _rot: &mut Rot,
        _client: &Client,
        _obj: &WpTearingControlV1,
        request: wp_tearing_control_v1::Request,
        surface: &WlSurface,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Rot>,
    ) {
        if let wp_tearing_control_v1::Request::SetPresentationHint { hint } = request {
            let on = matches!(
                hint.into_result(),
                Ok(wp_tearing_control_v1::PresentationHint::Async)
            );
            set_hint(surface, on);
        }
    }

    fn destroyed(
        _rot: &mut Rot,
        _client: ClientId,
        _obj: &WpTearingControlV1,
        surface: &WlSurface,
    ) {
        if surface.is_alive() {
            set_hint(surface, false);
        }
    }
}
