//! Compositor state and the window-management data flow.
//!
//! [`Rot`] = [`Backend`] (DRM/KMS or nested winit) + [`Core`] (protocol
//! state, windows, outputs, config). Split so the backend can borrow its
//! renderer while render code reads the core.
//!
//! Data flow: a protocol event (map, unmap, commit, request) or an action
//! calls a `rot_layout::State` method through [`Core::wm`], then
//! [`Rot::apply`] turns `State::arrange()` into configures (sizes and
//! states), positions in the [`Space`] (for hit-testing and output
//! enter/leave), keyboard focus, IPC events and a redraw request.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rot_layout::{OutputId, Rect, Tags, WindowId, WindowKind, WindowProps};
use serde_json::{Value, json};
use smithay::desktop::{PopupManager, Space, Window, WindowSurfaceType, layer_map_for_output};
use smithay::input::keyboard::XkbConfig;
use smithay::input::pointer::{CursorImageStatus, PointerHandle};
use smithay::input::{Seat, SeatState};
use smithay::output::Output;
use smithay::reexports::calloop::{LoopHandle, LoopSignal, RegistrationToken};
use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{DisplayHandle, Resource};
use smithay::utils::{Clock, Logical, Monotonic, Point, SERIAL_COUNTER, Size};
use smithay::wayland::compositor::{CompositorClientState, CompositorState, with_states};
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufState};
use smithay::wayland::idle_notify::IdleNotifierState;
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::session_lock::{LockSurface, SessionLockManagerState, SessionLocker};
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shell::xdg::{SurfaceCachedState, XdgShellState, XdgToplevelSurfaceData};
use smithay::wayland::shm::ShmState;
use smithay::wayland::xdg_activation::XdgActivationState;
use tracing::{info, warn};

use crate::action::{Action, OutputTarget};
use crate::backend::Backend;
use crate::config::{Paths, Validated};
use crate::cursor::Cursors;
use crate::focus::KbTarget;
use crate::ipc::{self, EventKind};
use crate::render::{BorderIds, OutputIds};
use crate::theme::Colors;
use crate::wm::{Frame, Wm};
use smithay::wayland::seat::WaylandFocus;

/// Per-client data for wayland-server.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set for clients of a sandbox socket (wp_security_context_v1).
    pub security_context: Option<smithay::wayland::security_context::SecurityContext>,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// Redraw bookkeeping of one output.
#[derive(Default)]
pub struct Redraw {
    /// Something changed since the last frame.
    pub needed: bool,
    /// A frame is queued (waiting for vblank) or an empty frame's
    /// estimated vblank timer is running; render again only after it.
    pub in_flight: bool,
    /// An idle render callback is already scheduled.
    pub scheduled: bool,
    pub timer: Option<RegistrationToken>,
}

pub struct OutputEntry {
    pub id: OutputId,
    pub output: Output,
    pub redraw: Redraw,
    pub ids: OutputIds,
    /// Adaptive sync policy (from the effective output settings).
    pub vrr: crate::config::VrrMode,
}

/// ext-session-lock-v1 state. Once locked, only an explicit unlock from
/// the lock's own client unlocks; if the locker dies the session stays
/// locked (blank) and a new locker may take over.
#[derive(Default)]
pub struct Lock {
    phase: LockPhase,
    /// The lock object of the current locker.
    lock_obj: Option<ExtSessionLockV1>,
    surfaces: Vec<(Output, LockSurface)>,
    /// Pinged when the lock becomes confirmed (kept across unlocks).
    ping: Option<smithay::reexports::calloop::ping::Ping>,
    /// When a lock command was last started (rate limit while it connects).
    last_spawn: Option<std::time::Instant>,
}

#[derive(Default)]
enum LockPhase {
    #[default]
    Unlocked,
    /// Waiting until every output has shown a locked frame.
    Pending {
        locker: SessionLocker,
        remaining: Vec<Output>,
    },
    Locked,
}

impl Lock {
    pub fn is_locked(&self) -> bool {
        !matches!(self.phase, LockPhase::Unlocked)
    }

    /// Whether `obj` is the lock object of the current locker.
    pub fn is_current(&self, obj: &ExtSessionLockV1) -> bool {
        self.lock_obj.as_ref() == Some(obj)
    }

    /// A locker client is connected (or locking). A locked session whose
    /// locker died has none: it stays blank and a new locker must be able
    /// to take over, or the user could never unlock.
    pub fn has_live_locker(&self) -> bool {
        matches!(self.phase, LockPhase::Pending { .. })
            || self.lock_obj.as_ref().is_some_and(|o| o.is_alive())
    }

    /// Whether a lock command may be started now: no live locker, and none
    /// started in the last 2 s (it may still be connecting).
    pub fn may_spawn_locker(&mut self) -> bool {
        if self.has_live_locker() {
            return false;
        }
        let now = std::time::Instant::now();
        if self
            .last_spawn
            .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_secs(2))
        {
            return false;
        }
        self.last_spawn = Some(now);
        true
    }

    /// Every output showed a locked frame.
    pub fn is_confirmed(&self) -> bool {
        matches!(self.phase, LockPhase::Locked)
    }

    pub fn set_ping(&mut self, p: smithay::reexports::calloop::ping::Ping) {
        self.ping = Some(p);
    }

    /// Back to unlocked; the ping stays.
    fn reset(&mut self) {
        *self = Lock {
            ping: self.ping.take(),
            last_spawn: self.last_spawn,
            ..Lock::default()
        };
    }

    pub fn surface_for(&self, o: &Output) -> Option<&LockSurface> {
        self.surfaces
            .iter()
            .find(|(out, s)| out == o && s.alive())
            .map(|(_, s)| s)
    }

    /// An output showed a locked frame; confirm the lock once all have.
    pub fn rendered(&mut self, o: &Output) {
        if let LockPhase::Pending { remaining, .. } = &mut self.phase {
            remaining.retain(|r| r != o);
        }
        self.confirm_if_done();
    }

    fn confirm_if_done(&mut self) {
        if matches!(&self.phase, LockPhase::Pending { remaining, .. } if remaining.is_empty())
            && let LockPhase::Pending { locker, .. } =
                std::mem::replace(&mut self.phase, LockPhase::Locked)
        {
            locker.lock();
            info!("session locked");
            if let Some(p) = &self.ping {
                p.ping();
            }
        }
    }

    fn output_removed(&mut self, o: &Output) {
        self.surfaces.retain(|(out, _)| out != o);
        self.rendered(o);
    }
}

fn set_state(
    st: &mut smithay::wayland::shell::xdg::ToplevelState,
    s: xdg_toplevel::State,
    on: bool,
) {
    if on {
        st.states.set(s);
    } else {
        st.states.unset(s);
    }
}

pub struct Core {
    pub dh: DisplayHandle,
    pub handle: LoopHandle<'static, Rot>,
    pub signal: LoopSignal,
    pub socket_name: String,
    pub clock: Clock<Monotonic>,
    pub nested: bool,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub _xdg_decoration_state: XdgDecorationState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub dmabuf: DmabufState,
    /// Created by the backend once the renderer's formats are known.
    pub dmabuf_global: Option<DmabufGlobal>,
    pub _output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Rot>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub xdg_activation_state: XdgActivationState,
    pub session_lock_state: SessionLockManagerState,
    pub idle_notifier: IdleNotifierState<Rot>,
    pub idle_inhibitors: HashSet<WlSurface>,
    pub wlr_data_control: smithay::wayland::selection::wlr_data_control::DataControlState,
    pub ext_data_control: smithay::wayland::selection::ext_data_control::DataControlState,
    pub kb_inhibit_state:
        smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
    pub xdg_foreign: smithay::wayland::xdg_foreign::XdgForeignState,
    pub xwayland_shell: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub syncobj: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    pub toplevels: crate::toplevels::Toplevels,
    pub workspaces: crate::workspaces::Workspaces,
    pub capture: crate::capture::Capture,
    pub popups: PopupManager,
    pub seat: Seat<Rot>,
    pub pointer: PointerHandle<Rot>,
    pub space: Space<Window>,

    pub wm: Wm,
    pub windows: HashMap<WindowId, Window>,
    /// Toplevels not yet managed: (window, needs a fresh configure).
    pub pending: Vec<(Window, bool)>,
    /// Windows that have shown a buffer (to notice null-buffer unmaps).
    pub mapped: HashSet<WindowId>,
    pub frames: Vec<Frame>,
    /// Tab/stack headers of tree layouts (physical, output-local).
    pub headers: Vec<(OutputId, rot_layout::Header<rot_layout::PxRect>)>,
    pub outputs: Vec<OutputEntry>,
    pub border_ids: HashMap<WindowId, BorderIds>,
    /// Output settings changed at runtime (wlr-output-management) by
    /// output name; cleared by a reload.
    pub output_runtime: HashMap<String, crate::backend::OutputSettings>,
    pub outman: crate::outman::OutputManagement,
    /// Connected displays that are switched off (kept by the backend).
    pub heads_off: Vec<crate::backend::OffHead>,
    pub gamma: crate::gamma::Gamma,
    /// Header ids per (window, active) for tree tab/stack headers.
    pub header_ids: HashMap<WindowId, BorderIds>,
    /// Render elements, reused every frame (no per-frame reallocation).
    pub elements: Vec<crate::render::RotElement<smithay::backend::renderer::gles::GlesRenderer>>,

    // XWayland
    pub xwm: Option<smithay::xwayland::X11Wm>,
    pub x_display: Option<u32>,
    pub xwayland_running: bool,
    pub xwm_retired: Vec<smithay::xwayland::X11Wm>,
    /// Event source of the running XWayland server.
    pub x_source: Option<smithay::reexports::calloop::RegistrationToken>,
    /// Consecutive failed XWayland starts (see `xwayland.rs`).
    pub xwayland_failed: u32,
    pub xwayland_started: Option<std::time::Instant>,
    /// The X11 display sockets (bound once per session).
    pub xsockets: Option<crate::xwayland::XSockets>,
    /// Sources watching them while XWayland is not running.
    pub x_listen: Vec<smithay::reexports::calloop::RegistrationToken>,
    /// Mapped override-redirect X11 windows, bottom first.
    pub x11_or: Vec<smithay::xwayland::X11Surface>,
    /// Last state sent to each X11 window (rect, fullscreen, activated).
    pub x11_conf: HashMap<WindowId, (smithay::utils::Rectangle<i32, Logical>, bool, bool)>,

    /// Outputs powered off by DPMS (idle) — any input powers them on.
    pub dpms_off: bool,
    pub startup: crate::session::Startup,
    pub exiting: bool,
    /// Keyboard device whose keymap is active (per-device keymaps).
    pub kb_device: Option<String>,
    pub swipe: Option<crate::input::Swipe>,

    pub config: Validated,
    pub config_paths: Paths,
    pub colors: Colors,
    /// UI typography (tab/stack titles).
    pub typography: rot_theme::Typography,
    /// Header title inset, logical px.
    pub title_inset: f32,
    pub titles: crate::titles::Titles,
    pub theme_commit: smithay::backend::renderer::utils::CommitCounter,
    pub lock: Lock,
    /// A layer surface given focus by a click (on-demand interactivity).
    pub layer_focus: Option<WlSurface>,
    pub cursor_status: CursorImageStatus,
    pub cursors: Cursors,
    pub dnd_icon: Option<WlSurface>,
    /// Keycodes whose press triggered a binding (their release is swallowed).
    pub suppressed: Vec<u32>,

    pub ipc: ipc::Clients,
    pub ipc_path: Option<PathBuf>,
    pub child_env: Vec<(String, String)>,
    last_focus: Option<Option<WindowId>>,
    last_tags: Value,
}

pub struct Rot {
    pub backend: Backend,
    pub c: Core,
}

impl Core {
    pub fn pointer_location(&self) -> Point<f64, Logical> {
        self.pointer.current_location()
    }

    pub fn output_id(&self, o: &Output) -> Option<OutputId> {
        self.outputs.iter().find(|e| &e.output == o).map(|e| e.id)
    }

    pub fn output_by_id(&self, id: OutputId) -> Option<&Output> {
        self.outputs.iter().find(|e| e.id == id).map(|e| &e.output)
    }

    pub fn output_ids(&self, o: &Output) -> OutputIds {
        self.outputs
            .iter()
            .find(|e| &e.output == o)
            .map(|e| e.ids.clone())
            .unwrap_or_default()
    }

    pub fn window_id(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, w)| w.wl_surface().is_some_and(|s| s.as_ref() == surface))
            .map(|(id, _)| *id)
    }

    pub fn focused_output(&self) -> Option<Output> {
        self.wm
            .current_output()
            .and_then(|id| self.output_by_id(id).cloned())
            .or_else(|| self.outputs.first().map(|e| e.output.clone()))
    }

    /// Exact logical geometry (fractional sizes kept) of an output.
    pub fn output_rect(&self, o: &Output) -> Option<Rect> {
        let loc = self.space.output_geometry(o)?.loc;
        let mode = o.current_mode()?;
        let size = o.current_transform().transform_size(mode.size);
        let s = o.current_scale().fractional_scale();
        Some(Rect::new(
            f64::from(loc.x),
            f64::from(loc.y),
            f64::from(size.w) / s,
            f64::from(size.h) / s,
        ))
    }

    /// The surface keyboard focus should be on, in priority order: lock
    /// surface, exclusive top/overlay layer, clicked layer, focused window.
    pub fn focus_target(&self) -> Option<KbTarget> {
        let focused = self.focused_output();
        let mut outputs: Vec<Output> = focused.iter().cloned().collect();
        outputs.extend(
            self.outputs
                .iter()
                .map(|e| e.output.clone())
                .filter(|o| Some(o) != focused.as_ref()),
        );
        if self.lock.is_locked() {
            return outputs
                .iter()
                .find_map(|o| self.lock.surface_for(o))
                .map(|s| KbTarget::Surface(s.wl_surface().clone()));
        }
        for o in &outputs {
            let map = layer_map_for_output(o);
            for layer in [Layer::Overlay, Layer::Top] {
                if let Some(l) = map.layers_on(layer).find(|l| {
                    l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                }) {
                    return Some(KbTarget::Surface(l.wl_surface().clone()));
                }
            }
        }
        if let Some(s) = &self.layer_focus
            && s.is_alive()
        {
            return Some(KbTarget::Surface(s.clone()));
        }
        let id = self.wm.state.focused()?;
        let w = self.windows.get(&id)?;
        match w.x11_surface() {
            Some(x) => KbTarget::x11(x),
            None => w
                .toplevel()
                .map(|t| KbTarget::Surface(t.wl_surface().clone())),
        }
    }

    pub fn window_json(&self, id: WindowId) -> Value {
        let Some(w) = self.wm.state.window(id) else {
            return Value::Null;
        };
        json!({
            "id": id.0,
            "app_id": w.app_id,
            "title": w.title,
            "output": w.output.and_then(|o| self.wm.state.output(o)).map(|o| o.name.clone()),
            "tags": Wm::tag_list(w.tags),
            "floating": w.floating || w.scratchpad.is_some(),
            "fullscreen": w.fullscreen,
            "urgent": w.urgent,
            "sticky": w.sticky,
            "scratchpad": w.scratchpad,
            "visible": self.wm.state.is_visible(id),
            "focused": self.wm.state.focused() == Some(id),
        })
    }

    pub fn windows_json(&self) -> Value {
        Value::Array(
            self.wm
                .state
                .windows()
                .iter()
                .map(|w| self.window_json(w.id))
                .collect(),
        )
    }

    pub fn tags_json(&self) -> Value {
        let s = &self.wm.state;
        Value::Array(
            s.outputs()
                .iter()
                .map(|o| {
                    let tags: Vec<Value> = o
                        .tags()
                        .iter()
                        .enumerate()
                        .map(|(i, t)| {
                            let i = i as u8;
                            let on = |w: &rot_layout::Window| {
                                w.output == Some(o.id) && w.tags.contains(i)
                            };
                            json!({
                                "index": i + 1,
                                "name": t.name,
                                "visible": o.visible().contains(i),
                                "primary": o.primary() == i,
                                "occupied": s.windows().iter().any(on),
                                "urgent": s.windows().iter().any(|w| on(w) && w.urgent),
                                "layout": crate::action::LayoutName(t.mode).name(),
                            })
                        })
                        .collect();
                    json!({
                        "output": o.name,
                        "focused": s.focused_output() == Some(o.id),
                        "tags": tags,
                    })
                })
                .collect(),
        )
    }

    pub fn outputs_json(&self) -> Value {
        Value::Array(
            self.outputs
                .iter()
                .map(|e| {
                    let o = &e.output;
                    let g = self.space.output_geometry(o).unwrap_or_default();
                    let mode = o.current_mode();
                    json!({
                        "name": o.name(),
                        "description": o.description(),
                        "x": g.loc.x, "y": g.loc.y, "width": g.size.w, "height": g.size.h,
                        "scale": o.current_scale().fractional_scale(),
                        "transform": format!("{:?}", o.current_transform()),
                        "mode": mode.map(|m| json!({"width": m.size.w, "height": m.size.h, "refresh_mhz": m.refresh})),
                        "focused": self.wm.current_output() == Some(e.id),
                    })
                })
                .collect(),
        )
    }

    /// Send an event to every subscriber of `kind`; drop slow or dead ones.
    pub fn broadcast(&mut self, kind: EventKind, data: Value) {
        if !self.ipc.map.values().any(|c| c.subscribed(kind)) {
            return;
        }
        let msg = ipc::event(kind, data);
        let mut dead = Vec::new();
        for (id, c) in &mut self.ipc.map {
            if c.subscribed(kind)
                && let Err(e) = c.send(&msg)
            {
                warn!(client = id, error = %e, "dropping IPC subscriber");
                dead.push(*id);
            }
        }
        for id in dead {
            self.drop_ipc_client(id);
        }
    }

    pub fn drop_ipc_client(&mut self, id: u64) {
        if let Some(c) = self.ipc.map.remove(&id)
            && let Some(t) = c.token
        {
            self.handle.remove(t);
        }
    }
}

impl Core {
    /// Call `f` for every surface tree root that may be shown on `output`
    /// (windows on it, layers, X11 override-redirect windows, cursor, drag
    /// icon, lock surface).
    pub fn for_each_root(&self, output: &Output, mut f: impl FnMut(&WlSurface)) {
        if self.lock.is_locked() {
            if let Some(ls) = self.lock.surface_for(output) {
                f(ls.wl_surface());
            }
        } else {
            let oid = self.output_id(output);
            for fr in self.frames.iter().filter(|fr| Some(fr.output) == oid) {
                if let Some(s) = self.windows.get(&fr.id).and_then(|w| w.wl_surface()) {
                    f(&s);
                    for (p, _) in smithay::desktop::PopupManager::popups_for_surface(&s) {
                        f(p.wl_surface());
                    }
                }
            }
            for l in layer_map_for_output(output).layers() {
                f(l.wl_surface());
                for (p, _) in smithay::desktop::PopupManager::popups_for_surface(l.wl_surface()) {
                    f(p.wl_surface());
                }
            }
            for x in &self.x11_or {
                if let Some(s) = x.wl_surface() {
                    f(&s);
                }
            }
        }
        if let CursorImageStatus::Surface(s) = &self.cursor_status {
            f(s);
        }
        if let Some(s) = &self.dnd_icon {
            f(s);
        }
    }

    /// After a frame was rendered: which output each surface is primarily
    /// shown on (presentation feedback, frame-callback throttling,
    /// fractional scale when a window moved between outputs) and the
    /// dmabuf feedback (scan-out tranche for surfaces that could be
    /// scanned out directly).
    pub fn after_render(
        &self,
        output: &Output,
        states: &smithay::backend::renderer::element::RenderElementStates,
        feedback: Option<&crate::backend::SurfaceFeedback>,
    ) {
        use smithay::backend::renderer::element::default_primary_scanout_output_compare;
        use smithay::desktop::utils::{
            surface_primary_scanout_output, update_surface_primary_scanout_output,
            with_surfaces_surface_tree,
        };
        use smithay::wayland::fractional_scale::with_fractional_scale;
        self.for_each_root(output, |root| {
            with_surfaces_surface_tree(root, |surface, sd| {
                update_surface_primary_scanout_output(
                    surface,
                    output,
                    sd,
                    None,
                    states,
                    default_primary_scanout_output_compare,
                );
                if let Some(o) = surface_primary_scanout_output(surface, sd) {
                    with_fractional_scale(sd, |fs| {
                        fs.set_preferred_scale(o.current_scale().fractional_scale());
                    });
                }
            });
            if let Some(fb) = feedback {
                smithay::desktop::utils::send_dmabuf_feedback_surface_tree(
                    root,
                    output,
                    surface_primary_scanout_output,
                    |surface, _| {
                        smithay::backend::renderer::element::utils::select_dmabuf_feedback(
                            surface,
                            states,
                            &fb.render,
                            &fb.scanout,
                        )
                    },
                );
            }
        });
    }
}

impl Rot {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        backend: Backend,
        dh: DisplayHandle,
        handle: LoopHandle<'static, Rot>,
        signal: LoopSignal,
        socket_name: String,
        config: Validated,
        config_paths: Paths,
        nested: bool,
    ) -> Rot {
        use smithay::wayland::cursor_shape::CursorShapeManagerState;
        use smithay::wayland::fractional_scale::FractionalScaleManagerState;
        use smithay::wayland::idle_inhibit::IdleInhibitManagerState;
        use smithay::wayland::pointer_constraints::PointerConstraintsState;
        use smithay::wayland::presentation::PresentationState;
        use smithay::wayland::relative_pointer::RelativePointerManagerState;
        use smithay::wayland::viewporter::ViewporterState;

        let clock = Clock::new();
        let compositor_state = CompositorState::new::<Rot>(&dh);
        let xdg_shell_state = XdgShellState::new::<Rot>(&dh);
        let _xdg_decoration_state = XdgDecorationState::new::<Rot>(&dh);
        let layer_shell_state =
            WlrLayerShellState::new_with_filter::<Rot, _>(&dh, crate::protocols::unrestricted);
        let shm_state = ShmState::new::<Rot>(&dh, vec![]);
        let _output_manager_state = OutputManagerState::new_with_xdg_output::<Rot>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Rot>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Rot>(&dh);
        let xdg_activation_state = XdgActivationState::new::<Rot>(&dh);
        let session_lock_state =
            SessionLockManagerState::new::<Rot, _>(&dh, crate::protocols::unrestricted);
        let idle_notifier = IdleNotifierState::new(&dh, handle.clone());
        ViewporterState::new::<Rot>(&dh);
        FractionalScaleManagerState::new::<Rot>(&dh);
        PresentationState::new::<Rot>(&dh, clock.id() as u32);
        CursorShapeManagerState::new::<Rot>(&dh);
        RelativePointerManagerState::new::<Rot>(&dh);
        PointerConstraintsState::new::<Rot>(&dh);
        IdleInhibitManagerState::new::<Rot>(&dh);
        {
            use crate::protocols::unrestricted;
            use smithay::wayland::{
                alpha_modifier::AlphaModifierState, content_type::ContentTypeState,
                fifo::FifoManagerState, input_method::InputMethodManagerState,
                pointer_gestures::PointerGesturesState, security_context::SecurityContextState,
                shell::xdg::dialog::XdgDialogState, single_pixel_buffer::SinglePixelBufferState,
                tablet_manager::TabletManagerState, text_input::TextInputManagerState,
                virtual_keyboard::VirtualKeyboardManagerState,
                xdg_toplevel_icon::XdgToplevelIconManager,
                xwayland_keyboard_grab::XWaylandKeyboardGrabState,
            };
            TextInputManagerState::new::<Rot>(&dh);
            InputMethodManagerState::new::<Rot, _>(&dh, unrestricted);
            VirtualKeyboardManagerState::new::<Rot, _>(&dh, unrestricted);
            PointerGesturesState::new::<Rot>(&dh);
            TabletManagerState::new::<Rot>(&dh);
            SinglePixelBufferState::new::<Rot>(&dh);
            AlphaModifierState::new::<Rot>(&dh);
            ContentTypeState::new::<Rot>(&dh);
            FifoManagerState::new::<Rot>(&dh);
            XdgDialogState::new::<Rot>(&dh);
            XdgToplevelIconManager::new::<Rot>(&dh);
            XWaylandKeyboardGrabState::new::<Rot>(&dh);
            // Sandboxed clients may not nest security contexts.
            SecurityContextState::new::<Rot, _>(&dh, unrestricted);
        }
        let wlr_data_control =
            smithay::wayland::selection::wlr_data_control::DataControlState::new::<Rot, _>(
                &dh,
                Some(&primary_selection_state),
                crate::protocols::unrestricted,
            );
        let ext_data_control =
            smithay::wayland::selection::ext_data_control::DataControlState::new::<Rot, _>(
                &dh,
                Some(&primary_selection_state),
                crate::protocols::unrestricted,
            );
        let kb_inhibit_state =
            smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState::new::<Rot>(
                &dh,
            );
        let xdg_foreign = smithay::wayland::xdg_foreign::XdgForeignState::new::<Rot>(&dh);
        let xwayland_shell = smithay::wayland::xwayland_shell::XWaylandShellState::new::<Rot>(&dh);
        crate::tearing::create_global(&dh);
        let toplevels = crate::toplevels::Toplevels::new(&dh);
        let workspaces = crate::workspaces::Workspaces::new(&dh);
        crate::screencopy::create_global(&dh);
        let capture = crate::capture::Capture::new(&dh);
        let outman = crate::outman::OutputManagement::new(&dh);
        let gamma = crate::gamma::Gamma::new(&dh);

        let mut seat = seat_state.new_wl_seat(&dh, backend.seat_name());
        let pointer = seat.add_pointer();
        let kb = &config.raw.input.keyboard;
        let xkb = XkbConfig {
            rules: &kb.rules,
            model: &kb.model,
            layout: &kb.layout,
            variant: &kb.variant,
            options: (!kb.options.is_empty()).then(|| kb.options.clone()),
        };
        if let Err(e) = seat.add_keyboard(xkb, kb.repeat_delay, kb.repeat_rate) {
            warn!(error = ?e, "keymap from config failed; using the default keymap");
            if let Err(e) = seat.add_keyboard(XkbConfig::default(), kb.repeat_delay, kb.repeat_rate)
            {
                // No xkeyboard-config at all: run without a keyboard rather
                // than not at all (the pointer still works).
                tracing::error!(error = ?e, "no usable keymap; keyboard disabled");
            }
        }

        let look = crate::theme::load().unwrap_or_else(|e| {
            warn!(error = %format!("{e:#}"), "appearance settings unusable; using the built-in palette");
            crate::theme::Look::builtin()
        });

        let mut wm = Wm::new(&config);
        wm.state.header_height = look.header_height;
        let cursors = Cursors::load(&config.raw.input.cursor.theme, config.raw.input.cursor.size);
        Rot {
            backend,
            c: Core {
                dh,
                handle,
                signal,
                socket_name,
                clock,
                nested,
                compositor_state,
                xdg_shell_state,
                _xdg_decoration_state,
                layer_shell_state,
                shm_state,
                dmabuf: DmabufState::new(),
                dmabuf_global: None,
                _output_manager_state,
                seat_state,
                data_device_state,
                primary_selection_state,
                xdg_activation_state,
                session_lock_state,
                idle_notifier,
                idle_inhibitors: HashSet::new(),
                wlr_data_control,
                ext_data_control,
                kb_inhibit_state,
                xdg_foreign,
                xwayland_shell,
                syncobj: None,
                toplevels,
                workspaces,
                capture,
                popups: PopupManager::default(),
                seat,
                pointer,
                space: Space::default(),
                wm,
                windows: HashMap::new(),
                pending: Vec::new(),
                mapped: HashSet::new(),
                frames: Vec::new(),
                headers: Vec::new(),
                outputs: Vec::new(),
                border_ids: HashMap::new(),
                output_runtime: HashMap::new(),
                outman,
                heads_off: Vec::new(),
                gamma,
                header_ids: HashMap::new(),
                elements: Vec::new(),
                xwm: None,
                x_display: None,
                xwayland_running: false,
                xwm_retired: Vec::new(),
                x_source: None,
                xwayland_failed: 0,
                xwayland_started: None,
                xsockets: None,
                x_listen: Vec::new(),
                x11_or: Vec::new(),
                x11_conf: HashMap::new(),
                dpms_off: false,
                startup: Default::default(),
                exiting: false,
                kb_device: None,
                swipe: None,
                config,
                config_paths,
                colors: look.colors,
                typography: look.typography,
                title_inset: look.title_inset,
                titles: crate::titles::Titles::default(),
                theme_commit: Default::default(),
                lock: Lock::default(),
                layer_focus: None,
                cursor_status: CursorImageStatus::default_named(),
                cursors,
                dnd_icon: None,
                suppressed: Vec::new(),
                ipc: ipc::Clients::default(),
                ipc_path: None,
                child_env: Vec::new(),
                last_focus: None,
                last_tags: Value::Null,
            },
        }
    }

    // ---- outputs -------------------------------------------------------

    /// Place, configure and manage a new output (already has a mode).
    pub fn add_output(&mut self, output: Output) {
        let name = output.name();
        let settings = self.c.output_settings(&name);
        let scale = settings.scale;
        let transform = settings.transform;
        let pos = settings.position.unwrap_or_else(|| {
            // Right of the rightmost output.
            let x = self
                .c
                .space
                .outputs()
                .filter_map(|o| self.c.space.output_geometry(o))
                .map(|g| g.loc.x + g.size.w)
                .max()
                .unwrap_or(0);
            (x, 0)
        });
        output.change_current_state(
            None,
            Some(transform),
            Some(smithay::output::Scale::Fractional(scale)),
            Some(pos.into()),
        );
        self.c.space.map_output(&output, pos);
        let r = self.c.output_rect(&output).unwrap_or_default();
        let id = self.c.wm.add_output(&name, r, r, scale);
        info!(output = %name, x = pos.0, y = pos.1, scale, "output added");
        self.c.outputs.push(OutputEntry {
            id,
            output: output.clone(),
            redraw: Redraw::default(),
            ids: OutputIds::default(),
            vrr: settings.vrr,
        });
        self.update_work_areas();
        self.apply();
        self.outputs_changed();
    }

    /// Output set or state changed: IPC subscribers and output managers.
    pub fn outputs_changed(&mut self) {
        let v = self.c.outputs_json();
        self.c.broadcast(EventKind::Outputs, v);
        crate::outman::refresh(self);
    }

    pub fn remove_output(&mut self, output: &Output) {
        let Some(i) = self.c.outputs.iter().position(|e| &e.output == output) else {
            return;
        };
        let e = self.c.outputs.remove(i);
        if let Some(t) = e.redraw.timer {
            self.c.handle.remove(t);
        }
        // Layer surfaces belong to their output: ask them to go.
        let layers: Vec<_> = layer_map_for_output(output).layers().cloned().collect();
        for l in layers {
            l.layer_surface().send_close();
            layer_map_for_output(output).unmap_layer(&l);
        }
        self.c.lock.output_removed(output);
        self.c.capture.output_removed(output);
        self.c.gamma.output_removed(output);
        self.c.space.unmap_output(output);
        self.c.wm.state.remove_output(e.id);
        info!(output = %output.name(), "output removed");
        self.apply();
        self.outputs_changed();
    }

    /// Output geometry or scale changed (mode switch, resize, reload).
    pub fn output_changed(&mut self, output: &Output) {
        let Some(id) = self.c.output_id(output) else {
            return;
        };
        let loc = self
            .c
            .space
            .output_geometry(output)
            .map(|g| g.loc)
            .unwrap_or_default();
        self.c.space.map_output(output, loc);
        let r = self.c.output_rect(output).unwrap_or_default();
        let s = output.current_scale().fractional_scale();
        self.c.wm.state.set_output_geometry(id, r, r, s);
        self.update_work_areas();
        if let Some(e) = self.c.outputs.iter_mut().find(|e| &e.output == output) {
            e.ids = OutputIds::default();
        }
        self.apply();
        self.outputs_changed();
    }

    /// Re-arrange layer surfaces and give rot-layout each output's usable
    /// area (geometry minus exclusive zones). Returns true if any changed.
    pub fn update_work_areas(&mut self) -> bool {
        let mut changed = false;
        let entries: Vec<(OutputId, Output)> = self
            .c
            .outputs
            .iter()
            .map(|e| (e.id, e.output.clone()))
            .collect();
        for (id, o) in entries {
            let Some(geo) = self.c.output_rect(&o) else {
                continue;
            };
            let zone = {
                let mut map = layer_map_for_output(&o);
                map.arrange();
                map.non_exclusive_zone()
            };
            let area = Rect::new(
                geo.x + f64::from(zone.loc.x),
                geo.y + f64::from(zone.loc.y),
                f64::from(zone.size.w).min(geo.w),
                f64::from(zone.size.h).min(geo.h),
            );
            let s = o.current_scale().fractional_scale();
            let cur = self
                .c
                .wm
                .state
                .output(id)
                .map(|x| (x.geometry, x.area, x.scale));
            if cur != Some((geo, area, s)) {
                self.c.wm.state.set_output_geometry(id, geo, area, s);
                changed = true;
            }
        }
        changed
    }

    // ---- windows -------------------------------------------------------

    /// Start managing an xdg toplevel at its initial commit.
    pub fn manage(&mut self, w: Window, force_configure: bool) {
        let Some(toplevel) = w.toplevel().cloned() else {
            return;
        };
        let surface = toplevel.wl_surface().clone();
        let (app_id, title, parent) = with_states(&surface, |st| {
            st.data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .map(|d| {
                    (
                        d.app_id.clone().unwrap_or_default(),
                        d.title.clone().unwrap_or_default(),
                        d.parent.clone(),
                    )
                })
                .unwrap_or_default()
        });
        let (min, max) = with_states(&surface, |st| {
            let mut c = st.cached_state.get::<SurfaceCachedState>();
            let cur = c.current();
            (cur.min_size, cur.max_size)
        });
        let modal = crate::protocols::is_modal(&toplevel);
        let fixed = min.w > 0 && min.h > 0 && min == max;
        let parent = parent.and_then(|p| self.c.window_id(&p));
        let pos = self.c.pointer_location();
        let props = WindowProps {
            app_id,
            title,
            kind: if fixed || modal {
                WindowKind::Dialog
            } else {
                WindowKind::Normal
            },
            parent,
            size: fixed.then(|| {
                let b = 2.0 * self.c.wm.border_width();
                (f64::from(min.w) + b, f64::from(min.h) + b)
            }),
            pointer: Some(rot_layout::Point { x: pos.x, y: pos.y }),
        };
        let id = self.c.wm.next_window_id();
        self.c.wm.map(id, props);
        self.c.windows.insert(id, w);
        self.window_added(id);
        if force_configure || !toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }

    /// Common bookkeeping once a window (Wayland or X11) entered `State`.
    pub fn window_added(&mut self, id: WindowId) {
        self.c.border_ids.insert(id, BorderIds::default());
        self.c.toplevels.window_added(id);
        self.apply();
        let v = json!({"change": "open", "window": self.c.window_json(id)});
        self.c.broadcast(EventKind::Window, v);
    }

    /// Title or app id changed (taskbars are told on the next apply).
    pub fn window_changed(&mut self, _id: WindowId) {
        self.emit_changes();
    }

    /// Stop managing a window (destroyed or unmapped).
    pub fn unmanage(&mut self, id: WindowId) -> Option<Window> {
        let w = self.c.windows.remove(&id)?;
        let json = self.c.window_json(id);
        self.c.space.unmap_elem(&w);
        self.c.wm.state.remove_window(id);
        self.c.border_ids.remove(&id);
        self.c.header_ids.remove(&id);
        self.c.titles.retain(|w| w != id);
        self.c.x11_conf.remove(&id);
        self.c.mapped.remove(&id);
        self.c.toplevels.window_removed(id);
        self.apply();
        self.c.broadcast(
            EventKind::Window,
            json!({"change": "close", "window": json}),
        );
        Some(w)
    }

    /// Close a window politely (xdg close / WM_DELETE_WINDOW).
    pub fn close_window(&mut self, id: WindowId) {
        let Some(w) = self.c.windows.get(&id) else {
            return;
        };
        if let Some(t) = w.toplevel() {
            t.send_close();
        } else if let Some(x) = w.x11_surface()
            && let Err(e) = x.close()
        {
            warn!(error = %e, "closing X11 window");
        }
    }

    /// Apply `State::arrange()`: configure, position, focus, notify.
    pub fn apply(&mut self) {
        let c = &mut self.c;
        c.frames = c.wm.frames();
        c.headers = c.wm.state.headers();

        let dark = c.dpms_off || c.lock.is_locked();
        let visible = crate::wm::visible_windows(&c.frames, dark);
        let mut shown = HashSet::with_capacity(c.frames.len());
        for i in 0..c.frames.len() {
            let Some(&f) = c.frames.get(i) else { break };
            let Some(w) = c.windows.get(&f.id) else {
                continue;
            };
            let Some(entry) = c.outputs.iter().find(|e| e.id == f.output) else {
                continue;
            };
            let output = &entry.output;
            shown.insert(f.id);
            let s = output.current_scale().fractional_scale();
            let size = Size::<i32, Logical>::from((
                (f64::from(f.content.w) / s).round().max(1.0) as i32,
                (f64::from(f.content.h) / s).round().max(1.0) as i32,
            ));
            let og = c
                .space
                .output_geometry(output)
                .map(|g| g.loc)
                .unwrap_or_default();
            let origin = og
                + Point::<f64, Logical>::from((
                    f64::from(f.content.x) / s,
                    f64::from(f.content.y) / s,
                ))
                .to_i32_round();
            if let Some(toplevel) = w.toplevel() {
                let bounds =
                    c.wm.state
                        .output(f.output)
                        .map(|o| Size::from((o.area.w as i32, o.area.h as i32)));
                toplevel.with_pending_state(|st| {
                    use xdg_toplevel::State as S;
                    st.size = Some(size);
                    st.bounds = bounds;
                    for t in [S::TiledLeft, S::TiledRight, S::TiledTop, S::TiledBottom] {
                        if f.floating || f.fullscreen {
                            st.states.unset(t);
                        } else {
                            st.states.set(t);
                        }
                    }
                    if f.fullscreen {
                        st.states.set(S::Fullscreen);
                    } else {
                        st.states.unset(S::Fullscreen);
                    }
                    set_state(st, S::Suspended, !visible.contains(&f.id));
                    if f.focused {
                        st.states.set(S::Activated);
                    } else {
                        st.states.unset(S::Activated);
                    }
                });
                if toplevel.is_initial_configure_sent() {
                    toplevel.send_pending_configure();
                }
            } else if let Some(x) = w.x11_surface() {
                // X11: root-relative logical rectangle (scaled by XWayland's
                // client scale inside Smithay). Sent only when it changes.
                let rect = smithay::utils::Rectangle::new(origin, size);
                let want = (rect, f.fullscreen, f.focused);
                if c.x11_conf.get(&f.id) != Some(&want) {
                    let old = c.x11_conf.insert(f.id, want);
                    if old.map(|o| o.0) != Some(rect) {
                        let _ = x.configure(rect);
                    }
                    if old.map(|o| o.1) != Some(f.fullscreen) {
                        let _ = x.set_fullscreen(f.fullscreen);
                    }
                    if old.map(|o| o.2) != Some(f.focused) {
                        let _ = x.set_activated(f.focused);
                        if f.focused
                            && let Some(xwm) = c.xwm.as_mut()
                        {
                            let _ = xwm.raise_window(x);
                        }
                    }
                }
            }
            // Logical position for hit-testing and wl_surface.enter/leave;
            // rendering uses the exact physical frame.
            let loc = origin - w.geometry().loc;
            if c.space.element_location(w) != Some(loc) {
                c.space.map_element(w.clone(), loc, false);
            }
        }
        let hidden: Vec<WindowId> = c
            .windows
            .keys()
            .filter(|id| !shown.contains(*id))
            .copied()
            .collect();
        for id in hidden {
            let Some(w) = c.windows.get(&id) else {
                continue;
            };
            if c.space.element_location(w).is_some() {
                c.space.unmap_elem(w);
            }
            if let Some(t) = w.toplevel() {
                t.with_pending_state(|st| {
                    st.states.unset(xdg_toplevel::State::Activated);
                    st.states.set(xdg_toplevel::State::Suspended);
                });
                if t.is_initial_configure_sent() {
                    t.send_pending_configure();
                }
            } else if let Some(x) = w.x11_surface()
                && c.x11_conf.get(&id).is_some_and(|v| v.2)
            {
                let _ = x.set_activated(false);
                if let Some(v) = c.x11_conf.get_mut(&id) {
                    v.2 = false;
                }
            }
        }
        self.update_focus();
        self.emit_changes();
        self.queue_redraw_all();
    }

    /// Visibility changed without a layout change (session lock, outputs
    /// powered on or off): update every toplevel's `suspended` state. A
    /// configure goes out only where the state changed.
    pub fn sync_suspended(&mut self) {
        let c = &self.c;
        let visible = crate::wm::visible_windows(&c.frames, c.dpms_off || c.lock.is_locked());
        for (id, w) in &c.windows {
            if let Some(t) = w.toplevel() {
                let sus = !visible.contains(id);
                t.with_pending_state(|st| set_state(st, xdg_toplevel::State::Suspended, sus));
                if t.is_initial_configure_sent() {
                    t.send_pending_configure();
                }
            }
        }
    }

    /// Point keyboard focus at [`Core::focus_target`] (unless a popup grab
    /// owns the keyboard).
    pub fn update_focus(&mut self) {
        let Some(kb) = self.c.seat.get_keyboard() else {
            return;
        };
        if kb.is_grabbed() && !self.c.lock.is_locked() {
            return;
        }
        let target = self.c.focus_target();
        if kb.current_focus() != target {
            kb.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    fn emit_changes(&mut self) {
        let f = self.c.wm.state.focused();
        if self.c.last_focus != Some(f) {
            self.c.last_focus = Some(f);
            let v = f.map(|id| self.c.window_json(id)).unwrap_or(Value::Null);
            self.c.broadcast(EventKind::Focus, v);
        }
        let tags = self.c.tags_json();
        if tags != self.c.last_tags {
            self.c.last_tags = tags.clone();
            self.c.broadcast(EventKind::Tags, tags);
        }
        crate::toplevels::refresh(self);
        crate::workspaces::refresh(self);
        crate::capture::refresh(self);
    }

    // ---- redraw --------------------------------------------------------

    pub fn queue_redraw_all(&mut self) {
        for i in 0..self.c.outputs.len() {
            let Some(o) = self.c.outputs.get(i).map(|e| e.output.clone()) else {
                break;
            };
            self.queue_redraw(&o);
        }
    }

    /// The cursor moved from `old` to `new`: redraw only the outputs it
    /// left or entered (not every output on every motion event).
    pub fn queue_redraw_cursor(&mut self, old: Point<f64, Logical>, new: Point<f64, Logical>) {
        for i in 0..self.c.outputs.len() {
            let Some(o) = self.c.outputs.get(i).map(|e| e.output.clone()) else {
                break;
            };
            let Some(g) = self.c.space.output_geometry(&o) else {
                continue;
            };
            let g = g.to_f64();
            if g.contains(old) || g.contains(new) {
                self.queue_redraw(&o);
            }
        }
    }

    /// Ask for a frame on `output`; coalesced, and deferred while one is
    /// in flight.
    pub fn queue_redraw(&mut self, output: &Output) {
        let Some(e) = self.c.outputs.iter_mut().find(|e| &e.output == output) else {
            return;
        };
        e.redraw.needed = true;
        if e.redraw.in_flight || e.redraw.scheduled {
            return;
        }
        e.redraw.scheduled = true;
        let o = output.clone();
        self.c.handle.insert_idle(move |rot| {
            if let Some(e) = rot.c.outputs.iter_mut().find(|e| e.output == o) {
                e.redraw.scheduled = false;
            }
            rot.render(&o);
        });
    }

    /// Render `output` now if a redraw is needed and nothing is in flight.
    pub fn render(&mut self, output: &Output) {
        let Some(e) = self.c.outputs.iter_mut().find(|e| &e.output == output) else {
            return;
        };
        if e.redraw.in_flight || !e.redraw.needed {
            return;
        }
        e.redraw.needed = false;
        crate::backend::render(self, output);
    }

    /// A frame was submitted (or estimated) for `output`: frame callbacks
    /// and, if something changed meanwhile, the next frame.
    pub fn frame_done(&mut self, output: &Output) {
        let again = match self.c.outputs.iter_mut().find(|e| &e.output == output) {
            Some(e) => {
                e.redraw.in_flight = false;
                e.redraw.timer = None;
                e.redraw.needed
            }
            None => return,
        };
        if !again {
            return;
        }
        // `general.render_delay_ms`: wait until shortly before the next
        // vblank so client commits made in reply to this frame's
        // callbacks make it into the next frame (lower latency).
        let delay =
            std::time::Duration::from_millis(u64::from(self.c.config.raw.general.render_delay_ms));
        let wait = crate::backend::render_at(crate::backend::refresh_interval(output), delay);
        if wait.is_zero() || self.c.nested {
            self.render(output);
            return;
        }
        let o = output.clone();
        let token = self
            .c
            .handle
            .insert_source(
                smithay::reexports::calloop::timer::Timer::from_duration(wait),
                move |_, _, rot| {
                    if let Some(e) = rot.c.outputs.iter_mut().find(|e| e.output == o) {
                        e.redraw.in_flight = false;
                        e.redraw.timer = None;
                    }
                    rot.render(&o);
                    smithay::reexports::calloop::timer::TimeoutAction::Drop
                },
            )
            .ok();
        let ok = token.is_some();
        if let Some(e) = self.c.outputs.iter_mut().find(|e| &e.output == output) {
            // Hold further redraw requests until the timer fires.
            e.redraw.in_flight = ok;
            e.redraw.timer = token;
        }
        if !ok {
            self.render(output);
        }
    }

    /// The frame left the screen: frame callbacks and FIFO barriers for
    /// everything primarily shown on `output`.
    pub fn send_frames(&mut self, output: &Output) {
        use smithay::desktop::utils::{
            send_frames_surface_tree, surface_primary_scanout_output, with_surfaces_surface_tree,
        };
        use smithay::wayland::compositor::CompositorHandler;
        use smithay::wayland::fifo::FifoBarrierCachedState;
        let time = self.c.clock.now();
        let throttle = Some(std::time::Duration::from_secs(1));
        let mut clients: Vec<smithay::reexports::wayland_server::Client> = Vec::new();
        self.c.for_each_root(output, |root| {
            send_frames_surface_tree(root, output, time, throttle, surface_primary_scanout_output);
            with_surfaces_surface_tree(root, |surface, sd| {
                if surface_primary_scanout_output(surface, sd).is_none_or(|o| &o == output) {
                    let barrier = sd
                        .cached_state
                        .get::<FifoBarrierCachedState>()
                        .current()
                        .barrier
                        .take();
                    if let Some(b) = barrier {
                        b.signal();
                        if let Some(c) = surface.client()
                            && !clients.contains(&c)
                        {
                            clients.push(c);
                        }
                    }
                }
            });
        });
        let dh = self.c.dh.clone();
        for c in clients {
            self.client_compositor_state(&c).blocker_cleared(self, &dh);
        }
    }

    // ---- lock ----------------------------------------------------------

    pub fn lock(&mut self, locker: SessionLocker) {
        let alive = self.c.lock.lock_obj.as_ref().is_some_and(|l| l.is_alive());
        if self.c.lock.is_locked() && alive {
            warn!("refusing a second session lock while the current locker is alive");
            return; // dropping `locker` sends `finished`
        }
        self.c.lock.lock_obj = Some(locker.ext_session_lock().clone());
        if matches!(self.c.lock.phase, LockPhase::Locked) {
            // The previous locker died; the screen is already blank.
            locker.lock();
            info!("new locker took over the session lock");
            return;
        }
        // Outputs powered off by DPMS show nothing: already "locked".
        let remaining: Vec<Output> = if self.c.dpms_off {
            Vec::new()
        } else {
            self.c.outputs.iter().map(|e| e.output.clone()).collect()
        };
        self.c.lock.phase = LockPhase::Pending { locker, remaining };
        self.c.lock.surfaces.clear();
        self.c.lock.confirm_if_done();
        // Drop all grabs so no client keeps input.
        if let Some(p) = self.c.seat.get_pointer() {
            p.unset_grab(
                self,
                SERIAL_COUNTER.next_serial(),
                smithay::backend::input::InputTime::now(),
            );
        }
        if let Some(k) = self.c.seat.get_keyboard() {
            k.unset_grab(self);
        }
        self.sync_suspended();
        self.update_focus();
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    /// `unlock_and_destroy` from some lock object. Honoured only if it was
    /// the current locker's: its object is destroyed right after the
    /// request, which a deferred check observes.
    pub fn unlock_requested(&mut self) {
        let Some(obj) = self.c.lock.lock_obj.clone() else {
            return;
        };
        if !obj.is_alive() {
            return; // the current locker is already gone; stay locked
        }
        self.c.handle.insert_idle(move |rot| {
            if obj.is_alive() || rot.c.lock.lock_obj.as_ref() != Some(&obj) {
                warn!("ignoring unlock from a client that does not hold the lock");
                return;
            }
            rot.c.lock.reset();
            rot.sync_suspended();
            info!("session unlocked");
            rot.update_focus();
            rot.refresh_pointer_focus();
            rot.queue_redraw_all();
        });
    }

    pub fn new_lock_surface(&mut self, surface: LockSurface, output: Output) {
        if let Some(g) = self.c.space.output_geometry(&output) {
            surface.with_pending_state(|s| {
                s.size = Some((g.size.w as u32, g.size.h as u32).into());
            });
        }
        self.c.lock.surfaces.retain(|(o, _)| o != &output);
        self.c.lock.surfaces.push((output, surface));
        self.update_focus();
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    // ---- config --------------------------------------------------------

    /// Re-read wm.toml and appearance; keep the last good config on error.
    /// Use new appearance settings (only changes cause redraws).
    pub fn set_look(&mut self, look: crate::theme::Look) {
        let metrics = (look.header_height, look.title_inset);
        if metrics != (self.c.wm.state.header_height, self.c.title_inset) {
            self.c.wm.state.header_height = look.header_height;
            self.c.title_inset = look.title_inset;
            self.c.titles.clear();
            self.apply();
        }
        if look.typography != self.c.typography {
            self.c.typography = look.typography;
            self.c.titles.clear();
        } else if look.colors == self.c.colors {
            return;
        }
        self.c.colors = look.colors;
        self.c.theme_commit.increment();
        self.queue_redraw_all();
    }

    pub fn reload(&mut self) -> Result<(), String> {
        let mut errs = Vec::new();
        match crate::theme::load() {
            Ok(look) => self.set_look(look),
            Err(e) => errs.push(format!("appearance (kept previous colours): {e:#}")),
        }
        match self.c.config_paths.load() {
            Ok(cfg) => {
                if let Some(note) = self.c.wm.set_config(&cfg, false) {
                    warn!("{note}");
                }
                self.c.config = cfg;
                let cur = &self.c.config.raw.input.cursor;
                if !self.c.cursors.is(&cur.theme, cur.size) {
                    self.c.cursors = Cursors::load(&cur.theme, cur.size);
                    self.update_child_env();
                }
                self.c.kb_device = None;
                self.c.output_runtime.clear();

                self.apply_input_config();
                self.reset_idle_timer();
                crate::xwayland::reconfigure(self);
                let outs: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
                for o in outs {
                    crate::backend::apply_output_config(self, &o);
                }
                crate::backend::sync_enabled(self);
                info!("configuration reloaded");
            }
            Err(e) => {
                for m in &e {
                    warn!("config: {m}");
                }
                errs.push(format!(
                    "wm.toml invalid, kept the last good configuration: {}",
                    e.join("; ")
                ));
            }
        }
        self.apply();
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("\n"))
        }
    }

    pub fn apply_input_config(&mut self) {
        let kb = self.c.config.raw.input.keyboard.clone();
        if let Some(k) = self.c.seat.get_keyboard() {
            let xkb = XkbConfig {
                rules: &kb.rules,
                model: &kb.model,
                layout: &kb.layout,
                variant: &kb.variant,
                options: (!kb.options.is_empty()).then(|| kb.options.clone()),
            };
            if let Err(e) = k.set_xkb_config(self, xkb) {
                warn!(error = ?e, "could not apply keymap");
            }
            k.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
        }
        crate::backend::apply_pointer_config(self);
    }

    // ---- actions -------------------------------------------------------

    fn target_output(&self, t: &OutputTarget) -> Option<OutputId> {
        let ids: Vec<OutputId> = self.c.outputs.iter().map(|e| e.id).collect();
        let cur = self.c.wm.current_output();
        let i = cur
            .and_then(|c| ids.iter().position(|&x| x == c))
            .unwrap_or(0);
        match t {
            OutputTarget::Next => ids.get((i + 1) % ids.len().max(1)).copied(),
            OutputTarget::Prev => ids
                .get((i + ids.len().max(1) - 1) % ids.len().max(1))
                .copied(),
            OutputTarget::Named(n) => self
                .c
                .outputs
                .iter()
                .find(|e| &e.output.name() == n)
                .map(|e| e.id),
        }
    }

    /// Run an action (from a binding or IPC).
    pub fn run(&mut self, action: Action) -> Result<(), String> {
        if self.c.lock.is_locked() {
            return Err("session is locked".into());
        }
        let o = self.c.wm.current_output();
        let f = self.c.wm.state.focused();
        let st = &mut self.c.wm.state;
        match action {
            Action::Spawn(argv) => {
                crate::spawn::spawn(&argv, &self.c.child_env);
                return Ok(());
            }
            Action::Close => {
                if let Some(id) = f {
                    self.close_window(id);
                }
                return Ok(());
            }
            Action::Exit => {
                info!("exit requested");
                self.c.exiting = true;
                self.c.signal.stop();
                return Ok(());
            }
            Action::Reload => return self.reload(),
            Action::None => return Ok(()),
            Action::View(t) => o.map(|o| st.view(o, Tags::single(t))),
            Action::ToggleView(t) => o.map(|o| st.toggle_view(o, Tags::single(t))),
            Action::ViewPrevious => o.map(|o| st.view_previous(o)),
            Action::ViewRelative(n) => o.map(|o| {
                let count = i32::from(st.tag_count());
                let cur = st.output(o).map_or(0, |x| i32::from(x.primary()));
                let next = (cur + i32::from(n)).rem_euclid(count.max(1));
                st.view(o, Tags::single(next as u8))
            }),
            Action::Dpms(on) => {
                let on = on.unwrap_or(self.c.dpms_off);
                self.set_dpms(on);
                return Ok(());
            }

            Action::MoveToTag(t) => f.map(|id| st.tag_window(id, Tags::single(t))),
            Action::ToggleTag(t) => f.map(|id| st.toggle_tag(id, Tags::single(t))),
            Action::FocusNext => Some(st.focus_next(true)),
            Action::FocusPrev => Some(st.focus_next(false)),
            Action::FocusDir(d) => Some(st.focus_dir(d)),
            Action::MoveDir(d) => Some(st.move_dir(d)),
            Action::SwapMaster => Some(st.swap_master()),
            Action::Split(orient) => Some(st.tree_split(orient)),
            Action::Container(kind) => Some(st.tree_set_kind(kind)),
            Action::MasterRatio(d) => o.map(|o| {
                let r = st
                    .output(o)
                    .and_then(|out| out.tags().get(usize::from(out.primary())))
                    .map_or(0.55, |t| t.params.ratio());
                st.set_ratio(o, r + d)
            }),
            Action::IncMaster(d) => o.map(|o| st.inc_master(o, d)),
            Action::CycleLayout => o.map(|o| {
                let cycle = &self.c.config.raw.general.cycle_layouts;
                let (tag, cur) = st
                    .output(o)
                    .and_then(|out| {
                        let t = out.tags().get(usize::from(out.primary()))?;
                        Some((out.primary(), t.mode))
                    })
                    .unwrap_or((0, Default::default()));
                let i = cycle.iter().position(|l| l.0 == cur).map_or(0, |i| i + 1);
                cycle
                    .get(i % cycle.len().max(1))
                    .is_some_and(|next| st.set_layout(o, tag, next.0))
            }),
            Action::SetLayout(l) => o.map(|o| {
                let tag = st.output(o).map(|x| x.primary()).unwrap_or(0);
                st.set_layout(o, tag, l.0)
            }),
            Action::ToggleFloating => f.map(|id| st.toggle_floating(id)),
            Action::ToggleFullscreen => f.map(|id| st.toggle_fullscreen(id)),
            Action::ToggleSticky => f.map(|id| {
                let on = st.window(id).is_some_and(|w| w.sticky);
                st.set_sticky(id, !on)
            }),
            Action::ScratchpadToggle(name) => Some(st.scratchpad_toggle(&name)),
            Action::ScratchpadMove(name) => f.map(|id| st.set_scratchpad(id, Some(name))),
            Action::Mark(name) => f.map(|id| st.mark(id, &name)),
            Action::FocusMark(name) => Some(st.focus_mark(&name)),
            Action::FocusOutput(t) => {
                let to = self.target_output(&t).ok_or("no such output")?;
                let st = &mut self.c.wm.state;
                st.focus_output(to);
                // Warp the pointer to the output's centre.
                if let Some(r) = st.output(to).map(|o| o.geometry) {
                    let p = Point::from((r.x + r.w / 2.0, r.y + r.h / 2.0));
                    self.c.pointer.set_location(p);
                }
                Some(true)
            }
            Action::MoveToOutput(t) => {
                let to = self.target_output(&t).ok_or("no such output")?;
                f.map(|id| self.c.wm.state.move_to_output(id, to))
            }
        };
        self.apply();
        Ok(())
    }

    /// Refresh periodic state after each event-loop dispatch.
    pub fn refresh(&mut self) {
        self.c.space.refresh();
        self.c.popups.cleanup();
        for e in &self.c.outputs {
            layer_map_for_output(&e.output).cleanup();
        }
        self.c.idle_inhibitors.retain(|s| s.is_alive());
        let inhibited = !self.c.idle_inhibitors.is_empty();
        self.c.idle_notifier.set_is_inhibited(inhibited);
        if let Some(s) = &self.c.layer_focus
            && !s.is_alive()
        {
            self.c.layer_focus = None;
            self.update_focus();
        }
        if let Err(e) = self.c.dh.flush_clients() {
            warn!(error = %e, "flushing clients");
        }
    }

    /// The toplevel or layer surface (and its global position) under a
    /// point, respecting the lock and stacking.
    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let c = &self.c;
        let output = c.space.output_under(pos).next()?.clone();
        let og = c.space.output_geometry(&output)?.loc.to_f64();
        if c.lock.is_locked() {
            let ls = c.lock.surface_for(&output)?;
            return Some((ls.wl_surface().clone(), og));
        }
        let map = layer_map_for_output(&output);
        let layer_hit = |layer: Layer| {
            map.layer_under(layer, pos - og).and_then(|l| {
                let lg = map.layer_geometry(l)?.loc.to_f64();
                l.surface_under(pos - og - lg, WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, p.to_f64() + og + lg))
            })
        };
        let fullscreen = c
            .frames
            .iter()
            .rev()
            .find(|f| Some(f.output) == c.output_id(&output))
            .is_some_and(|f| f.fullscreen);
        // X11 override-redirect windows (menus, tooltips) are on top.
        for x in c.x11_or.iter().rev() {
            let g = x.geometry();
            if g.to_f64().contains(pos)
                && let Some(s) = x.wl_surface()
            {
                return Some((s, g.loc.to_f64()));
            }
        }
        if let Some(hit) = layer_hit(Layer::Overlay) {
            return Some(hit);
        }

        if !fullscreen && let Some(hit) = layer_hit(Layer::Top) {
            return Some(hit);
        }
        if let Some((w, loc)) = c.space.element_under(pos)
            && let Some((s, p)) = w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
        {
            return Some((s, (p + loc).to_f64()));
        }
        layer_hit(Layer::Bottom).or_else(|| layer_hit(Layer::Background))
    }

    pub fn window_under(&self, pos: Point<f64, Logical>) -> Option<WindowId> {
        if self.c.lock.is_locked() {
            return None;
        }
        let (w, _) = self.c.space.element_under(pos)?;
        self.c
            .windows
            .iter()
            .find(|(_, x)| *x == w)
            .map(|(id, _)| *id)
    }
}
