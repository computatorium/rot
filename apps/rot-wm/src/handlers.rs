//! Wayland protocol handlers. Each handler only translates the protocol
//! event into a `rot-layout` call (through [`Rot`]) or a small piece of
//! surface bookkeeping; geometry decisions are never made here.

use std::os::fd::OwnedFd;

use smithay::backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state};
use smithay::desktop::{
    LayerSurface, PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Window,
    WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
};
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData, Focus, PointerHandle};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::{Logical, Point, Rectangle, Serial};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, get_parent,
    is_sync_subsurface, with_states,
};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::fractional_scale::{FractionalScaleHandler, with_fractional_scale};
use smithay::wayland::idle_inhibit::IdleInhibitHandler;
use smithay::wayland::idle_notify::{IdleNotifierHandler, IdleNotifierState};
use smithay::wayland::output::OutputHandler;
use smithay::wayland::pointer_constraints::{PointerConstraintsHandler, with_pointer_constraint};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
    set_data_device_focus,
};
use smithay::wayland::selection::primary_selection::{
    PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
};
use smithay::wayland::session_lock::{
    LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
};
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler,
    WlrLayerShellState,
};
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};
use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_dmabuf,
    delegate_fractional_scale, delegate_idle_inhibit, delegate_idle_notify, delegate_layer_shell,
    delegate_output, delegate_pointer_constraints, delegate_presentation,
    delegate_primary_selection, delegate_relative_pointer, delegate_seat, delegate_session_lock,
    delegate_shm, delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration,
    delegate_xdg_shell,
};
use tracing::{debug, warn};

use crate::ipc::EventKind;
use crate::state::{ClientState, Rot};

fn has_buffer(s: &WlSurface) -> bool {
    with_renderer_surface_state(s, |st| st.buffer().is_some()).unwrap_or(false)
}

fn root_of(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(p) = get_parent(&root) {
        root = p;
    }
    root
}

// ---- compositor ---------------------------------------------------------

impl CompositorHandler for Rot {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.c.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        match client.get_data::<ClientState>() {
            Some(s) => &s.compositor_state,
            // Every client is inserted with ClientState; this is unreachable
            // in practice, but must not panic on a foreign client.
            None => {
                static FALLBACK: std::sync::OnceLock<CompositorClientState> =
                    std::sync::OnceLock::new();
                FALLBACK.get_or_init(CompositorClientState::default)
            }
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let root = root_of(surface);
            if let Some(i) = self
                .c
                .pending
                .iter()
                .position(|(w, _)| w.toplevel().is_some_and(|t| t.wl_surface() == &root))
            {
                if &root == surface {
                    let (w, reinit) = self.c.pending.remove(i);
                    let initial = w.toplevel().is_some_and(|t| !t.is_initial_configure_sent());
                    if initial || reinit || has_buffer(surface) {
                        self.manage(w, reinit);
                    } else {
                        self.c.pending.push((w, reinit));
                    }
                }
            } else if let Some(id) = self.c.window_id(&root) {
                if let Some(w) = self.c.windows.get(&id) {
                    w.on_commit();
                }
                if &root == surface {
                    if has_buffer(surface) {
                        self.c.mapped.insert(id);
                    } else if self.c.mapped.contains(&id) {
                        // Null buffer: the client unmapped; it must
                        // re-initialize before it is shown again.
                        debug!(window = id.0, "unmapped by client");
                        if let Some(w) = self.unmanage(id) {
                            self.c.pending.push((w, true));
                        }
                    }
                }
            }
        }

        self.c.popups.commit(surface);
        if let Some(PopupKind::Xdg(p)) = self.c.popups.find_popup(surface)
            && !p.is_initial_configure_sent()
            && let Err(e) = p.send_configure()
        {
            warn!(error = ?e, "initial popup configure");
        }

        // Layer surfaces: initial configure, then re-arrange work areas.
        let layer_output = self.c.outputs.iter().find_map(|e| {
            layer_map_for_output(&e.output)
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
                .then(|| e.output.clone())
        });
        if let Some(o) = layer_output {
            let initial_sent = with_states(surface, |st| {
                st.data_map
                    .get::<LayerSurfaceData>()
                    .and_then(|d| d.lock().ok().map(|d| d.initial_configure_sent))
                    .unwrap_or(true)
            });
            {
                let mut map = layer_map_for_output(&o);
                map.arrange();
                if !initial_sent
                    && let Some(l) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                {
                    l.layer_surface().send_configure();
                }
            }
            if self.update_work_areas() {
                self.apply();
            } else {
                self.update_focus();
            }
        }

        // Cursor surface hotspot follows buffer offsets.
        if matches!(&self.c.cursor_status, CursorImageStatus::Surface(s) if s == surface) {
            with_states(surface, |st| {
                let delta = st
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .buffer_delta
                    .take();
                if let (Some(d), Some(attrs)) = (delta, st.data_map.get::<CursorImageSurfaceData>())
                    && let Ok(mut a) = attrs.lock()
                {
                    a.hotspot -= d;
                }
            });
        }

        // Damage tracking decides what actually gets redrawn.
        self.queue_redraw_all();
    }
}
delegate_compositor!(Rot);

impl BufferHandler for Rot {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Rot {
    fn shm_state(&self) -> &ShmState {
        &self.c.shm_state
    }
}
delegate_shm!(Rot);

impl DmabufHandler for Rot {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        // The global is only created together with the state.
        &mut self
            .c
            .dmabuf
            .as_mut()
            .expect("dmabuf global without state")
            .0
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: ImportNotifier,
    ) {
        if self.backend.import_dmabuf(&dmabuf) {
            let _ = notifier.successful::<Rot>();
        } else {
            notifier.failed();
        }
    }
}
delegate_dmabuf!(Rot);

// ---- xdg-shell ----------------------------------------------------------

impl Rot {
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let popup_offset = get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        // Target: the whole output, relative to the root's geometry origin.
        let target = if let Some(id) = self.c.window_id(&root) {
            let Some(w) = self.c.windows.get(&id) else {
                return;
            };
            let Some(wg) = self.c.space.element_geometry(w) else {
                return;
            };
            let Some(o) = self.c.space.outputs_for_element(w).into_iter().next() else {
                return;
            };
            let Some(og) = self.c.space.output_geometry(&o) else {
                return;
            };
            Rectangle::new(og.loc - wg.loc - popup_offset, og.size)
        } else {
            let Some((og, lg)) = self.c.outputs.iter().find_map(|e| {
                let map = layer_map_for_output(&e.output);
                let l = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
                let lg = map.layer_geometry(l)?;
                Some((self.c.space.output_geometry(&e.output)?, lg))
            }) else {
                return;
            };
            Rectangle::new(Point::from((0, 0)) - lg.loc - popup_offset, og.size)
        };
        popup.with_pending_state(|st| {
            st.geometry = st.positioner.get_unconstrained_geometry(target);
        });
    }

    fn toplevel_id(&self, t: &ToplevelSurface) -> Option<rot_layout::WindowId> {
        self.c.window_id(t.wl_surface())
    }
}

impl XdgShellHandler for Rot {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.c.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Chromeless: Rot draws only borders.
        surface.with_pending_state(|st| st.decoration_mode = Some(DecorationMode::ServerSide));
        self.c
            .pending
            .push((Window::new_wayland_window(surface), false));
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(e) = self.c.popups.track_popup(PopupKind::from(surface)) {
            warn!(error = ?e, "tracking popup");
        }
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|st| {
            st.geometry = positioner.get_geometry();
            st.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Rot>::from_resource(&seat) else {
            return;
        };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let Ok(mut grab) = self.c.popups.grab_popup(root, kind, &seat, serial) else {
            return;
        };
        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        if let Some(id) = self.toplevel_id(&surface) {
            crate::input::start_client_move(self, id, serial);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        serial: Serial,
        _edges: smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
    ) {
        if let Some(id) = self.toplevel_id(&surface) {
            crate::input::start_client_resize(self, id, serial);
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        match self.toplevel_id(&surface) {
            Some(id) => {
                if let Some(o) = output.as_ref().and_then(Output::from_resource)
                    && let Some(oid) = self.c.output_id(&o)
                {
                    self.c.wm.state.move_to_output(id, oid);
                }
                self.c.wm.state.set_fullscreen(id, true);
                self.apply();
            }
            // Before management starts: answered by the initial configure.
            None => {
                if surface.is_initial_configure_sent() {
                    surface.send_configure();
                }
            }
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.toplevel_id(&surface) {
            self.c.wm.state.set_fullscreen(id, false);
            self.apply();
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        // Tiling decides sizes; the protocol still requires a configure.
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.c
            .pending
            .retain(|(w, _)| w.toplevel().is_some_and(|t| t != &surface));
        if let Some(id) = self.toplevel_id(&surface) {
            self.unmanage(id);
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.toplevel_id(&surface) else {
            return;
        };
        let title = with_states(surface.wl_surface(), |st| {
            st.data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok().and_then(|d| d.title.clone()))
                .unwrap_or_default()
        });
        self.c.wm.state.set_title(id, &title);
        let v = serde_json::json!({"change": "title", "window": self.c.window_json(id)});
        self.c.broadcast(EventKind::Window, v);
    }
}
delegate_xdg_shell!(Rot);

impl XdgDecorationHandler for Rot {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|st| st.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        // Always server side: Rot is chromeless and draws the border.
        toplevel.with_pending_state(|st| st.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.request_mode(toplevel, DecorationMode::ServerSide);
    }
}
delegate_xdg_decoration!(Rot);

// ---- layer shell --------------------------------------------------------

impl WlrLayerShellHandler for Rot {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.c.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let output = output
            .as_ref()
            .and_then(Output::from_resource)
            .filter(|o| self.c.output_id(o).is_some())
            .or_else(|| self.c.focused_output());
        let Some(output) = output else {
            // No output to put it on.
            surface.send_close();
            return;
        };
        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            warn!(error = ?e, "mapping layer surface");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
        if let Err(e) = self.c.popups.track_popup(PopupKind::from(popup)) {
            warn!(error = ?e, "tracking layer popup");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let outs: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
        for o in outs {
            let mut map = layer_map_for_output(&o);
            let found = map
                .layers()
                .find(|l| l.layer_surface() == &surface)
                .cloned();
            if let Some(l) = found {
                map.unmap_layer(&l);
            }
        }
        if self.c.layer_focus.as_ref() == Some(surface.wl_surface()) {
            self.c.layer_focus = None;
        }
        if self.update_work_areas() {
            self.apply();
        } else {
            self.update_focus();
            self.queue_redraw_all();
        }
    }
}
delegate_layer_shell!(Rot);

// ---- seat, selection ----------------------------------------------------

impl SeatHandler for Rot {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Rot> {
        &mut self.c.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.c.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.c.dh, seat, client.clone());
        set_primary_focus(&self.c.dh, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.c.cursor_status = image;
        self.queue_redraw_all();
    }
}
delegate_seat!(Rot);

impl SelectionHandler for Rot {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Rot {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.c.data_device_state
    }
}

impl ClientDndGrabHandler for Rot {
    fn started(
        &mut self,
        _source: Option<WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        self.c.dnd_icon = icon;
    }

    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.c.dnd_icon = None;
        self.queue_redraw_all();
    }
}

impl ServerDndGrabHandler for Rot {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}
delegate_data_device!(Rot);

impl PrimarySelectionHandler for Rot {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.c.primary_selection_state
    }
}
delegate_primary_selection!(Rot);

// ---- outputs and scaling ------------------------------------------------

impl OutputHandler for Rot {}
delegate_output!(Rot);

delegate_viewporter!(Rot);
delegate_presentation!(Rot);

impl FractionalScaleHandler for Rot {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let root = root_of(&surface);
        let output = self
            .c
            .window_id(&root)
            .and_then(|id| self.c.windows.get(&id))
            .and_then(|w| self.c.space.outputs_for_element(w).into_iter().next())
            .or_else(|| self.c.focused_output());
        if let Some(o) = output {
            with_states(&surface, |st| {
                with_fractional_scale(st, |fs| {
                    fs.set_preferred_scale(o.current_scale().fractional_scale());
                });
            });
        }
    }
}
delegate_fractional_scale!(Rot);

// ---- activation ---------------------------------------------------------

impl XdgActivationHandler for Rot {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.c.xdg_activation_state
    }

    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        // Only a client that has keyboard focus (recent serial) may hand out
        // activation tokens.
        let Some((serial, seat)) = data.serial else {
            return false;
        };
        let Some(kb) = self.c.seat.get_keyboard() else {
            return false;
        };
        Seat::<Rot>::from_resource(&seat).as_ref() == Some(&self.c.seat)
            && kb.last_enter().is_some_and(|e| serial.is_no_older_than(&e))
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        if data.timestamp.elapsed().as_secs() < 10
            && let Some(id) = self.c.window_id(&surface)
        {
            self.c.wm.state.focus(id);
            self.apply();
        } else if let Some(id) = self.c.window_id(&surface) {
            // Stale token: mark urgent instead of stealing focus.
            self.c.wm.state.set_urgent(id, true);
            self.apply();
        }
        self.c.xdg_activation_state.remove_token(&token);
    }
}
delegate_xdg_activation!(Rot);

// ---- session lock -------------------------------------------------------

impl SessionLockHandler for Rot {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.c.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        Rot::lock(self, confirmation);
    }

    fn unlock(&mut self) {
        self.unlock_requested();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        if let Some(o) = Output::from_resource(&output) {
            self.new_lock_surface(surface, o);
        }
    }
}
delegate_session_lock!(Rot);

// ---- idle ---------------------------------------------------------------

impl IdleInhibitHandler for Rot {
    fn inhibit(&mut self, surface: WlSurface) {
        self.c.idle_inhibitors.insert(surface);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.c.idle_inhibitors.remove(&surface);
    }
}
delegate_idle_inhibit!(Rot);

impl IdleNotifierHandler for Rot {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.c.idle_notifier
    }
}
delegate_idle_notify!(Rot);

// ---- pointer ------------------------------------------------------------

impl smithay::wayland::tablet_manager::TabletSeatHandler for Rot {}
delegate_cursor_shape!(Rot);
delegate_relative_pointer!(Rot);

impl PointerConstraintsHandler for Rot {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |c| {
                if let Some(c) = c {
                    c.activate();
                }
            });
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let active =
            with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active()));
        if !active {
            return;
        }
        let origin = self
            .c
            .window_id(surface)
            .and_then(|id| self.c.windows.get(&id))
            .and_then(|w| self.c.space.element_geometry(w))
            .map(|g| g.loc.to_f64());
        if let Some(o) = origin {
            pointer.set_location(o + location);
        }
    }
}
delegate_pointer_constraints!(Rot);

/// Keep `WaylandFocus` in use for trait method resolution on WlSurface.
#[allow(dead_code)]
fn _focus_is_surface(s: &WlSurface) -> bool {
    s.wl_surface().is_some()
}
