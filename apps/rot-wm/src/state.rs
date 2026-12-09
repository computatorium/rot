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
use crate::ipc::{self, EventKind};
use crate::render::{BorderIds, OutputIds};
use crate::theme::Colors;
use crate::wm::{Frame, Wm};

/// Per-client data for wayland-server.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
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
        }
    }

    fn output_removed(&mut self, o: &Output) {
        self.surfaces.retain(|(out, _)| out != o);
        self.rendered(o);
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
    pub dmabuf: Option<(DmabufState, DmabufGlobal)>,
    pub _output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Rot>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub xdg_activation_state: XdgActivationState,
    pub session_lock_state: SessionLockManagerState,
    pub idle_notifier: IdleNotifierState<Rot>,
    pub idle_inhibitors: HashSet<WlSurface>,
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
    pub outputs: Vec<OutputEntry>,
    pub border_ids: HashMap<WindowId, BorderIds>,

    pub config: Validated,
    pub config_paths: Paths,
    pub colors: Colors,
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
            .find(|(_, w)| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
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
    pub fn focus_target(&self) -> Option<WlSurface> {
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
                .map(|s| s.wl_surface().clone());
        }
        for o in &outputs {
            let map = layer_map_for_output(o);
            for layer in [Layer::Overlay, Layer::Top] {
                if let Some(l) = map.layers_on(layer).find(|l| {
                    l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                }) {
                    return Some(l.wl_surface().clone());
                }
            }
        }
        if let Some(s) = &self.layer_focus
            && s.is_alive()
        {
            return Some(s.clone());
        }
        let id = self.wm.state.focused()?;
        self.windows
            .get(&id)
            .and_then(|w| w.toplevel())
            .map(|t| t.wl_surface().clone())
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
        let layer_shell_state = WlrLayerShellState::new::<Rot>(&dh);
        let shm_state = ShmState::new::<Rot>(&dh, vec![]);
        let _output_manager_state = OutputManagerState::new_with_xdg_output::<Rot>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Rot>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Rot>(&dh);
        let xdg_activation_state = XdgActivationState::new::<Rot>(&dh);
        let session_lock_state = SessionLockManagerState::new::<Rot, _>(&dh, |_| true);
        let idle_notifier = IdleNotifierState::new(&dh, handle.clone());
        ViewporterState::new::<Rot>(&dh);
        FractionalScaleManagerState::new::<Rot>(&dh);
        PresentationState::new::<Rot>(&dh, clock.id() as u32);
        CursorShapeManagerState::new::<Rot>(&dh);
        RelativePointerManagerState::new::<Rot>(&dh);
        PointerConstraintsState::new::<Rot>(&dh);
        IdleInhibitManagerState::new::<Rot>(&dh);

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

        let colors = crate::theme::load().unwrap_or_else(|e| {
            warn!(error = %format!("{e:#}"), "appearance settings unusable; using the built-in palette");
            Colors::builtin()
        });

        let wm = Wm::new(&config);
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
                dmabuf: None,
                _output_manager_state,
                seat_state,
                data_device_state,
                primary_selection_state,
                xdg_activation_state,
                session_lock_state,
                idle_notifier,
                idle_inhibitors: HashSet::new(),
                popups: PopupManager::default(),
                seat,
                pointer,
                space: Space::default(),
                wm,
                windows: HashMap::new(),
                pending: Vec::new(),
                mapped: HashSet::new(),
                frames: Vec::new(),
                outputs: Vec::new(),
                border_ids: HashMap::new(),
                config,
                config_paths,
                colors,
                theme_commit: Default::default(),
                lock: Lock::default(),
                layer_focus: None,
                cursor_status: CursorImageStatus::default_named(),
                cursors: Cursors::load(),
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
        let cfg = self.c.config.output(&name).map(|(o, _)| o.clone());
        let scale = cfg.as_ref().and_then(|o| o.scale).unwrap_or(1.0);
        let transform = cfg
            .as_ref()
            .and_then(|o| o.transform)
            .map(crate::backend::transform)
            .unwrap_or(smithay::utils::Transform::Normal);
        let pos = cfg.as_ref().and_then(|o| o.position).unwrap_or_else(|| {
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
        });
        self.update_work_areas();
        self.apply();
        let v = self.c.outputs_json();
        self.c.broadcast(EventKind::Outputs, v);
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
        self.c.space.unmap_output(output);
        self.c.wm.state.remove_output(e.id);
        info!(output = %output.name(), "output removed");
        self.apply();
        let v = self.c.outputs_json();
        self.c.broadcast(EventKind::Outputs, v);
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
        let v = self.c.outputs_json();
        self.c.broadcast(EventKind::Outputs, v);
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

    /// Start managing a toplevel at its initial commit.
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
        let fixed = min.w > 0 && min.h > 0 && min == max;
        let parent = parent.and_then(|p| self.c.window_id(&p));
        let pos = self.c.pointer_location();
        let props = WindowProps {
            app_id,
            title,
            kind: if fixed {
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
        self.c.border_ids.insert(id, BorderIds::default());
        self.apply();
        if force_configure || !toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
        let v = json!({"change": "open", "window": self.c.window_json(id)});
        self.c.broadcast(EventKind::Window, v);
    }

    /// Stop managing a window (destroyed or unmapped).
    pub fn unmanage(&mut self, id: WindowId) -> Option<Window> {
        let w = self.c.windows.remove(&id)?;
        let json = self.c.window_json(id);
        self.c.space.unmap_elem(&w);
        self.c.wm.state.remove_window(id);
        self.c.border_ids.remove(&id);
        self.c.mapped.remove(&id);
        self.apply();
        self.c.broadcast(
            EventKind::Window,
            json!({"change": "close", "window": json}),
        );
        Some(w)
    }

    /// Apply `State::arrange()`: configure, position, focus, notify.
    pub fn apply(&mut self) {
        let c = &mut self.c;
        c.frames = c.wm.frames();
        let mut shown = HashSet::new();
        for f in c.frames.clone() {
            let Some(w) = c.windows.get(&f.id).cloned() else {
                continue;
            };
            let Some(entry) = c.outputs.iter().find(|e| e.id == f.output) else {
                continue;
            };
            let output = entry.output.clone();
            let Some(toplevel) = w.toplevel() else {
                continue;
            };
            shown.insert(f.id);
            let s = output.current_scale().fractional_scale();
            let size = Size::<i32, Logical>::from((
                (f64::from(f.content.w) / s).round().max(1.0) as i32,
                (f64::from(f.content.h) / s).round().max(1.0) as i32,
            ));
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
                if f.focused {
                    st.states.set(S::Activated);
                } else {
                    st.states.unset(S::Activated);
                }
            });
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
            // Logical position for hit-testing and wl_surface.enter/leave;
            // rendering uses the exact physical frame.
            let og = c
                .space
                .output_geometry(&output)
                .map(|g| g.loc)
                .unwrap_or_default();
            let loc = og
                + Point::<f64, Logical>::from((
                    f64::from(f.content.x) / s,
                    f64::from(f.content.y) / s,
                ))
                .to_i32_round()
                - w.geometry().loc;
            c.space.map_element(w, loc, false);
        }
        let hidden: Vec<Window> = c
            .windows
            .iter()
            .filter(|(id, _)| !shown.contains(*id))
            .map(|(_, w)| w.clone())
            .collect();
        for w in hidden {
            c.space.unmap_elem(&w);
            if let Some(t) = w.toplevel() {
                t.with_pending_state(|st| st.states.unset(xdg_toplevel::State::Activated));
                if t.is_initial_configure_sent() {
                    t.send_pending_configure();
                }
            }
        }
        self.update_focus();
        self.emit_changes();
        self.queue_redraw_all();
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
    }

    // ---- redraw --------------------------------------------------------

    pub fn queue_redraw_all(&mut self) {
        let outs: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
        for o in outs {
            self.queue_redraw(&o);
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
        if again {
            self.render(output);
        }
    }

    /// Frame callbacks for everything visible on `output`.
    pub fn send_frames(&mut self, output: &Output) {
        let time = self.c.clock.now();
        let throttle = Some(std::time::Duration::from_secs(1));
        let pick =
            |_: &WlSurface, _: &smithay::wayland::compositor::SurfaceData| Some(output.clone());
        if self.c.lock.is_locked() {
            if let Some(ls) = self.c.lock.surface_for(output) {
                smithay::desktop::utils::send_frames_surface_tree(
                    ls.wl_surface(),
                    output,
                    time,
                    throttle,
                    pick,
                );
            }
        } else {
            let oid = self.c.output_id(output);
            for f in self.c.frames.iter().filter(|f| Some(f.output) == oid) {
                if let Some(w) = self.c.windows.get(&f.id) {
                    w.send_frame(output, time, throttle, pick);
                }
            }
            for l in layer_map_for_output(output).layers() {
                l.send_frame(output, time, throttle, pick);
            }
        }
        if let CursorImageStatus::Surface(s) = &self.c.cursor_status {
            smithay::desktop::utils::send_frames_surface_tree(s, output, time, throttle, pick);
        }
        if let Some(s) = &self.c.dnd_icon {
            smithay::desktop::utils::send_frames_surface_tree(s, output, time, throttle, pick);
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
        let remaining: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
        self.c.lock.phase = LockPhase::Pending { locker, remaining };
        self.c.lock.surfaces.clear();
        self.c.lock.confirm_if_done();
        // Drop all grabs so no client keeps input.
        if let Some(p) = self.c.seat.get_pointer() {
            p.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
        }
        if let Some(k) = self.c.seat.get_keyboard() {
            k.unset_grab(self);
        }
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
            rot.c.lock = Lock::default();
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
    pub fn reload(&mut self) -> Result<(), String> {
        let mut errs = Vec::new();
        match crate::theme::load() {
            Ok(c) if c != self.c.colors => {
                self.c.colors = c;
                self.c.theme_commit.increment();
            }
            Ok(_) => {}
            Err(e) => errs.push(format!("appearance (kept previous colours): {e:#}")),
        }
        match self.c.config_paths.load() {
            Ok(cfg) => {
                if let Some(note) = self.c.wm.set_config(&cfg, false) {
                    warn!("{note}");
                }
                self.c.config = cfg;
                self.apply_input_config();
                let outs: Vec<Output> = self.c.outputs.iter().map(|e| e.output.clone()).collect();
                for o in outs {
                    crate::backend::apply_output_config(self, &o);
                }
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
                if let Some(t) = f
                    .and_then(|id| self.c.windows.get(&id))
                    .and_then(|w| w.toplevel())
                {
                    t.send_close();
                }
                return Ok(());
            }
            Action::Exit => {
                info!("exit requested");
                self.c.signal.stop();
                return Ok(());
            }
            Action::Reload => return self.reload(),
            Action::None => return Ok(()),
            Action::View(t) => o.map(|o| st.view(o, Tags::single(t))),
            Action::ToggleView(t) => o.map(|o| st.toggle_view(o, Tags::single(t))),
            Action::ViewPrevious => o.map(|o| st.view_previous(o)),
            Action::MoveToTag(t) => f.map(|id| st.tag_window(id, Tags::single(t))),
            Action::ToggleTag(t) => f.map(|id| st.toggle_tag(id, Tags::single(t))),
            Action::FocusNext => Some(st.focus_next(true)),
            Action::FocusPrev => Some(st.focus_next(false)),
            Action::FocusDir(d) => Some(st.focus_dir(d)),
            Action::MoveDir(d) => Some(st.move_dir(d)),
            Action::SwapMaster => Some(st.swap_master()),
            Action::MasterRatio(d) => o.map(|o| {
                let r = st
                    .output(o)
                    .map(|out| out.tags()[usize::from(out.primary())].params.ratio())
                    .unwrap_or(0.55);
                st.set_ratio(o, r + d)
            }),
            Action::IncMaster(d) => o.map(|o| st.inc_master(o, d)),
            Action::CycleLayout => o.map(|o| {
                let cycle = &self.c.config.raw.general.cycle_layouts;
                let (tag, cur) = st
                    .output(o)
                    .map(|out| (out.primary(), out.tags()[usize::from(out.primary())].mode))
                    .unwrap_or((0, Default::default()));
                let i = cycle.iter().position(|l| l.0 == cur).map_or(0, |i| i + 1);
                let next = cycle[i % cycle.len()].0;
                st.set_layout(o, tag, next)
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
