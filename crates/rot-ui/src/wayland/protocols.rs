use sctk::dispatch2::Dispatch2;
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use sctk::reexports::protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::reexports::protocols::xdg::foreign::zv2::client::{
    zxdg_imported_v2::ZxdgImportedV2, zxdg_importer_v2::ZxdgImporterV2,
};
use sctk::reexports::protocols::xdg::toplevel_tag::v1::client::xdg_toplevel_tag_manager_v1::XdgToplevelTagManagerV1;
use smithay_client_toolkit as sctk;

use super::State;
use super::win::WinId;

pub(crate) struct Proto;

pub(crate) struct ScaleData(pub(super) WinId);

impl Dispatch2<WpFractionalScaleManagerV1, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, State> for ScaleData {
    fn event(
        &self,
        st: &mut State,
        _: &WpFractionalScaleV1,
        e: wp_fractional_scale_v1::Event,
        _: &Connection,
        qh: &QueueHandle<State>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = e else {
            return;
        };
        let Some(i) = st.idx(self.0) else { return };
        let s = scale as f32 / 120.0;
        let Some(w) = st.win_mut(i) else { return };
        if w.frac_scale != Some(s) {
            if w.int_scale != 1 {
                w.surf.wl().set_buffer_scale(1);
                w.int_scale = 1;
            }
            w.frac_scale = Some(s);
            w.apply_size();
            st.sync_render_config(i);
            st.draw_win(i, qh);
            st.scale_notify(i);
        }
    }
}

impl Dispatch2<WpViewporter, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpViewport, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpIdleInhibitManagerV1, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpIdleInhibitManagerV1,
        _: <ZwpIdleInhibitManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<XdgToplevelTagManagerV1, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &XdgToplevelTagManagerV1,
        _: <XdgToplevelTagManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpIdleInhibitorV1, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpIdleInhibitorV1,
        _: <ZwpIdleInhibitorV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZxdgImporterV2, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZxdgImporterV2,
        _: <ZxdgImporterV2 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZxdgImportedV2, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZxdgImportedV2,
        _: <ZxdgImportedV2 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}
