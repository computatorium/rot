//! The Wayland side: one calloop loop, one layer-shell panel per output for
//! the bar plus one overlay panel for the notification stack.
//!
//! ROT-GAP(shell-own-wayland): rot-ui's `run` drives exactly one surface,
//! so rot-shell carries its own small SCTK layer (shm buffers, fractional
//! scale, pointer) and paints with rot-ui's `Painter`/`Theme`. A multi-
//! surface `run` in rot-ui would replace this file.
//!
//! Nothing here wakes up by itself: the loop blocks in epoll on the
//! compositor socket, the worker channel, the theme watcher and at most
//! two timers (next minute, next notification expiry). A panel is redrawn
//! only after something marked it dirty, and at most once per frame
//! callback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rot_ui::PixelOrder;
use rot_ui::watch::{Reload, ThemeWatch, Watcher, appearance_dirs};
use sctk::compositor::{CompositorHandler, CompositorState, FrameCallbackData};
use sctk::dispatch2::Dispatch2;
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::calloop::channel;
use sctk::reexports::calloop::generic::Generic;
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::calloop::{
    EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::registry_queue_init;
use sctk::reexports::client::protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::pointer::cursor_shape::CursorShapeManager;
use sctk::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use crate::config::{Config, Module};
use crate::modules::{format_has_seconds, format_local, next_wake, scroll_target};
use crate::notify::{Pushed, REASON_CLOSED, REASON_DISMISSED, REASON_EXPIRED};
use crate::proto::{Protos, TopMgrData, WsMgrData};
use crate::shell::{Act, Card, Hit, Model};
use crate::sys::{self, VolumeAction};
use crate::{Msg, ipc, notifyd};

pub type Output = wl_output::WlOutput;
type PanelId = u32;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// Scroll notches per step (wheels give 1 per click; touchpads smooth).
const MAX_BUFFERS: usize = 3;

struct Proto;
struct ScaleData(PanelId);

enum Kind {
    Bar(Output),
    Notes,
}

struct Panel {
    id: PanelId,
    kind: Kind,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    int_scale: i32,
    frac_scale: Option<f32>,
    logical: (u32, u32),
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    buffers: Vec<(Buffer, (u32, u32))>,
    hits: Vec<Hit>,
    cards: Vec<Card>,
}

impl Panel {
    fn scale(&self) -> f32 {
        self.frac_scale.unwrap_or(self.int_scale as f32)
    }

    fn apply_scale(&self) {
        let wl = self.layer.wl_surface();
        match (&self.viewport, self.frac_scale) {
            (Some(vp), Some(_)) if self.logical.0 > 0 => {
                vp.set_destination(self.logical.0 as i32, self.logical.1 as i32);
            }
            (_, None) => wl.set_buffer_scale(self.int_scale),
            _ => {}
        }
    }
}

pub struct State {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    layer_shell: LayerShell,
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    qh: QueueHandle<State>,
    handle: LoopHandle<'static, State>,
    pub(crate) protos: Protos,
    model: Model,
    panels: Vec<Panel>,
    next_panel: PanelId,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_mgr: Option<CursorShapeManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    /// Panel and logical position under the pointer.
    ptr: Option<(PanelId, f32, f32)>,
    scroll_acc: f64,
    hover: Option<u32>,
    notes_dirty: bool,
    expiry: Option<(RegistrationToken, u64)>,
    started: Instant,
    dbus: Option<zbus::blocking::Connection>,
    dnd: Arc<AtomicBool>,
    volume_kick: Option<std::sync::mpsc::Sender<()>>,
    watch: Option<(Watcher, ThemeWatch)>,
    exit: bool,
}

fn unix_now() -> (u64, u32) {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs(), d.subsec_nanos())
}

pub fn run(cfg: Config) -> Result<()> {
    let conn = Connection::connect_to_env()
        .context("cannot connect to a Wayland compositor (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).context("reading the Wayland registry")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State> =
        EventLoop::try_new().context("creating the event loop")?;
    let handle = event_loop.handle();
    let (tx, rx) = channel::channel::<Msg>();

    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor missing")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm missing")?;
    let pool = SlotPool::new(64 * 1024, &shm).context("creating the shm pool")?;
    let layer_shell =
        LayerShell::bind(&globals, &qh).context("the compositor does not offer wlr-layer-shell")?;

    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let watch = match Watcher::new(appearance_dirs()) {
        Ok(w) => Some((w, ThemeWatch::new(&tokens))),
        Err(e) => {
            eprintln!("rot-shell: not watching rot.toml for changes: {e}");
            None
        }
    };

    let protos = Protos {
        ws_mgr: globals.bind(&qh, 1..=1, WsMgrData).ok(),
        top_mgr: globals.bind(&qh, 1..=3, TopMgrData).ok(),
        ..Protos::default()
    };
    let want =
        |m| cfg.bar.left.contains(&m) || cfg.bar.center.contains(&m) || cfg.bar.right.contains(&m);
    if want(Module::Tags) && protos.ws_mgr.is_none() {
        eprintln!("rot-shell: tags module hidden: the compositor has no ext-workspace-v1");
    }
    if want(Module::Title) && protos.top_mgr.is_none() {
        eprintln!(
            "rot-shell: title module hidden: the compositor has no wlr-foreign-toplevel-management"
        );
    }

    let dnd = Arc::new(AtomicBool::new(false));
    let mut model = Model::new(cfg.clone(), &tokens);
    let has_seconds = format_has_seconds(&cfg.clock.format);
    let (secs, _) = unix_now();
    if model.uses(Module::Clock) {
        model.clock_text = format_local(&cfg.clock.format, secs as i64);
    }

    let mut state = State {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        pool,
        layer_shell,
        frac_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        viewporter: globals.bind(&qh, 1..=1, Proto).ok(),
        qh: qh.clone(),
        handle: handle.clone(),
        protos,
        model,
        panels: Vec::new(),
        next_panel: 1,
        pointer: None,
        cursor_mgr: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_dev: None,
        ptr: None,
        scroll_acc: 0.0,
        hover: None,
        notes_dirty: false,
        expiry: None,
        started: Instant::now(),
        dbus: None,
        dnd: dnd.clone(),
        volume_kick: None,
        watch,
        exit: false,
    };

    // Worker events.
    handle
        .insert_source(rx, |ev, _, st: &mut State| {
            if let channel::Event::Msg(m) = ev {
                st.on_msg(m);
            }
        })
        .map_err(|e| anyhow::anyhow!("worker channel: {e}"))?;

    // Backends: each hides its module and logs one line when absent.
    if state.model.uses(Module::Battery) {
        sys::spawn_battery(tx.clone());
    }
    if state.model.uses(Module::Network) {
        sys::spawn_network(tx.clone());
    }
    if state.model.uses(Module::Volume) {
        state.volume_kick = sys::spawn_volume(tx.clone());
    }
    match notifyd::start(tx.clone()) {
        Ok(Some(c)) => state.dbus = Some(c),
        Ok(None) => eprintln!(
            "rot-shell: notifications disabled: another daemon owns org.freedesktop.Notifications"
        ),
        Err(e) => eprintln!("rot-shell: notifications disabled: session bus unavailable ({e})"),
    }
    let socket = match ipc::serve(dnd, tx) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("rot-shell: control socket disabled: {e:#}");
            None
        }
    };

    // Live appearance.
    if let Some((w, _)) = &state.watch {
        match w.fd().try_clone_to_owned() {
            Ok(fd) => {
                handle
                    .insert_source(
                        Generic::new(fd, Interest::READ, Mode::Level),
                        |_, _, st: &mut State| {
                            st.theme_changed();
                            Ok(PostAction::Continue)
                        },
                    )
                    .map_err(|e| anyhow::anyhow!("watching rot.toml: {e}"))?;
            }
            Err(e) => eprintln!("rot-shell: not watching rot.toml for changes: {e}"),
        }
    }

    // The clock: one timer aligned to the next boundary.
    if state.model.uses(Module::Clock) {
        let (s, n) = unix_now();
        handle
            .insert_source(
                Timer::from_duration(next_wake(s, n, has_seconds)),
                move |_, _, st: &mut State| {
                    st.tick_clock();
                    let (s, n) = unix_now();
                    TimeoutAction::ToDuration(next_wake(s, n, has_seconds))
                },
            )
            .map_err(|e| anyhow::anyhow!("clock timer: {e}"))?;
    }

    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|e| anyhow::anyhow!("adding the Wayland source: {e}"))?;
    while !state.exit {
        event_loop
            .dispatch(None, &mut state)
            .context("event loop")?;
        state.after_dispatch();
        conn.flush().context("flushing to the compositor")?;
    }
    if let Some(p) = socket {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

impl State {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn mark_bars(&mut self) {
        for p in &mut self.panels {
            if matches!(p.kind, Kind::Bar(_)) {
                p.dirty = true;
            }
        }
    }

    // ── events ──────────────────────────────────────────────────────────

    fn on_msg(&mut self, m: Msg) {
        let now = self.now_ms();
        match m {
            Msg::Battery(b) => {
                self.model.battery = b;
                self.mark_bars();
            }
            Msg::Network(n) => {
                self.model.net = n;
                self.mark_bars();
            }
            Msg::Volume(v) => {
                self.model.volume = v;
                self.mark_bars();
            }
            Msg::Notify(inc) => {
                if self.model.queue.push(*inc, now) != Pushed::Suppressed || self.notes_visible() {
                    self.notes_dirty = true;
                }
                self.arm_expiry();
            }
            Msg::CloseNotification(id) => self.dismiss(id, REASON_CLOSED),
            Msg::Dnd => self.model.queue.set_dnd(self.dnd.load(Ordering::SeqCst)),
        }
    }

    fn notes_visible(&self) -> bool {
        self.panels.iter().any(|p| matches!(p.kind, Kind::Notes))
    }

    fn tick_clock(&mut self) {
        let (s, _) = unix_now();
        let t = format_local(&self.model.cfg.clock.format, s as i64);
        if t != self.model.clock_text {
            self.model.clock_text = t;
            self.mark_bars();
        }
    }

    fn theme_changed(&mut self) {
        let Some((w, tw)) = &mut self.watch else {
            return;
        };
        if !w.drain() {
            return;
        }
        match tw.apply(rot_ui::theme::load_tokens()) {
            Reload::Changed(t) => {
                self.model.set_tokens(&t);
                let h = self.model.bar_height();
                for p in &mut self.panels {
                    if matches!(p.kind, Kind::Bar(_)) {
                        p.logical.1 = h;
                        p.layer.set_size(0, h);
                        p.layer.set_exclusive_zone(h as i32);
                    }
                    p.dirty = true;
                }
                self.notes_dirty = true;
            }
            Reload::Invalid(line) => eprintln!("{}", line.replace("rot-ui:", "rot-shell:")),
            Reload::Unchanged => {}
        }
    }

    /// Remove a notification and tell the client why.
    fn dismiss(&mut self, id: u32, reason: u32) {
        let now = self.now_ms();
        if self.model.queue.close(id, now) {
            if let Some(c) = &self.dbus {
                notifyd::closed(c, id, reason);
            }
            if self.hover == Some(id) {
                self.hover = None;
            }
            self.notes_dirty = true;
            self.arm_expiry();
        }
    }

    fn on_expiry(&mut self) {
        let now = self.now_ms();
        for id in self.model.queue.expire(now) {
            if let Some(c) = &self.dbus {
                notifyd::closed(c, id, REASON_EXPIRED);
            }
        }
        self.notes_dirty = true;
        self.arm_expiry();
    }

    /// One timer for the earliest expiry; replaced only when it changes.
    fn arm_expiry(&mut self) {
        let want = self.model.queue.next_deadline();
        if self.expiry.as_ref().map(|e| e.1) == want {
            return;
        }
        if let Some((tok, _)) = self.expiry.take() {
            self.handle.remove(tok);
        }
        let Some(deadline) = want else { return };
        let delay = Duration::from_millis(deadline.saturating_sub(self.now_ms()));
        let r = self
            .handle
            .insert_source(Timer::from_duration(delay), |_, _, st: &mut State| {
                st.expiry = None;
                st.on_expiry();
                TimeoutAction::Drop
            });
        match r {
            Ok(tok) => self.expiry = Some((tok, deadline)),
            Err(e) => eprintln!("rot-shell: expiry timer: {e}"),
        }
    }

    // ── panels ──────────────────────────────────────────────────────────

    fn create_panel(&mut self, kind: Kind, output: Option<&Output>, size: (u32, u32)) {
        let wl = self.compositor.create_surface(&self.qh);
        let id = self.next_panel;
        self.next_panel += 1;
        let (fractional, viewport) = match (&self.frac_mgr, &self.viewporter) {
            (Some(f), Some(v)) => (
                Some(f.get_fractional_scale(&wl, &self.qh, ScaleData(id))),
                Some(v.get_viewport(&wl, &self.qh, Proto)),
            ),
            _ => (None, None),
        };
        let m = self.model.theme.metrics;
        let layer = match kind {
            Kind::Bar(_) => {
                let l = self.layer_shell.create_layer_surface(
                    &self.qh,
                    wl,
                    Layer::Top,
                    Some("rot-shell-bar".to_string()),
                    output,
                );
                l.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
                l.set_exclusive_zone(size.1 as i32);
                l
            }
            Kind::Notes => {
                let l = self.layer_shell.create_layer_surface(
                    &self.qh,
                    wl,
                    Layer::Overlay,
                    Some("rot-shell-notifications".to_string()),
                    output,
                );
                l.set_anchor(Anchor::TOP | Anchor::RIGHT);
                let edge = m.sm as i32;
                l.set_margin(edge, edge, 0, 0);
                l.set_exclusive_zone(0);
                l
            }
        };
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(size.0, size.1);
        layer.commit();
        self.panels.push(Panel {
            id,
            kind,
            layer,
            viewport,
            fractional,
            int_scale: 1,
            frac_scale: None,
            logical: size,
            configured: false,
            frame_pending: false,
            dirty: true,
            buffers: Vec::new(),
            hits: Vec::new(),
            cards: Vec::new(),
        });
    }

    fn panel_at(&self, s: &wl_surface::WlSurface) -> Option<usize> {
        self.panels.iter().position(|p| p.layer.wl_surface() == s)
    }

    /// Create, resize or drop the notification stack to match the queue.
    fn sync_notes(&mut self) {
        if !self.notes_dirty {
            return;
        }
        self.notes_dirty = false;
        let idx = self
            .panels
            .iter()
            .position(|p| matches!(p.kind, Kind::Notes));
        if self.model.queue.visible().is_empty() {
            if let Some(i) = idx {
                self.panels.remove(i);
                self.hover = None;
                if self
                    .ptr
                    .is_some_and(|(id, ..)| !self.panels.iter().any(|p| p.id == id))
                {
                    self.ptr = None;
                }
            }
            return;
        }
        let scale = idx.map_or(1.0, |i| self.panels[i].scale());
        let (_, h) = self.model.layout_notes(scale);
        let size = (self.model.cfg.notifications.width, (h.ceil() as u32).max(1));
        match idx {
            None => {
                let output = self.notes_output();
                self.create_panel(Kind::Notes, output.as_ref(), size);
            }
            Some(i) => {
                let p = &mut self.panels[i];
                if p.logical != size {
                    p.logical = size;
                    p.layer.set_size(size.0, size.1);
                    p.apply_scale();
                }
                p.dirty = true;
            }
        }
    }

    /// The configured output for notifications (`None` = the compositor's
    /// focused output).
    fn notes_output(&self) -> Option<Output> {
        let want = &self.model.cfg.notifications.output;
        if want == "focused" {
            return None;
        }
        let found = self.output_state.outputs().find(|o| {
            self.output_state
                .info(o)
                .and_then(|i| i.name)
                .is_some_and(|n| &n == want)
        });
        if found.is_none() {
            eprintln!(
                "rot-shell: notifications.output {want:?} not found, using the focused output"
            );
        }
        found
    }

    fn after_dispatch(&mut self) {
        if std::mem::take(&mut self.protos.dirty) {
            self.mark_bars();
        }
        self.sync_notes();
        self.update_hover();
        let ids: Vec<PanelId> = self.panels.iter().map(|p| p.id).collect();
        for id in ids {
            self.draw(id);
        }
    }

    fn draw(&mut self, id: PanelId) {
        let State {
            pool,
            panels,
            model,
            protos,
            ..
        } = self;
        let Some(p) = panels.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if !p.configured || p.frame_pending || !p.dirty || p.logical.0 == 0 || p.logical.1 == 0 {
            return;
        }
        let scale = p.scale();
        let (lw, lh) = p.logical;
        let size = (
            (lw as f32 * scale).round() as u32,
            (lh as f32 * scale).round() as u32,
        );
        p.buffers.retain(|b| b.1 == size);
        let free = (0..p.buffers.len()).find(|&i| p.buffers[i].0.canvas(pool).is_some());
        let idx = match free {
            Some(i) => i,
            None if p.buffers.len() < MAX_BUFFERS => {
                let Ok((buffer, _)) = pool.create_buffer(
                    size.0 as i32,
                    size.1 as i32,
                    size.0 as i32 * 4,
                    wl_shm::Format::Argb8888,
                ) else {
                    eprintln!(
                        "rot-shell: cannot allocate a {}x{} shm buffer",
                        size.0, size.1
                    );
                    return;
                };
                p.buffers.push((buffer, size));
                p.buffers.len() - 1
            }
            // All buffers held by the compositor: the next frame callback retries.
            None => return,
        };
        let Some(canvas) = p.buffers[idx].0.canvas(pool) else {
            return;
        };
        canvas.fill(0);
        let mut painter = rot_ui::Painter::new(canvas, size.0, size.1, PixelOrder::Bgra);
        match &p.kind {
            Kind::Bar(out) => {
                p.hits = model.paint_bar(&mut painter, (lw, lh), scale, protos, Some(out));
            }
            Kind::Notes => {
                let (hits, cards) = model.paint_notes(&mut painter, scale);
                p.hits = hits;
                p.cards = cards;
            }
        }
        let wl = p.layer.wl_surface().clone();
        p.apply_scale();
        wl.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        wl.frame(&self.qh, FrameCallbackData(wl.clone()));
        if let Err(e) = p.buffers[idx].0.attach_to(&wl) {
            eprintln!("rot-shell: attaching buffer: {e}");
            return;
        }
        p.frame_pending = true;
        p.dirty = false;
        wl.commit();
    }

    // ── pointer ─────────────────────────────────────────────────────────

    fn hit_at(&self, id: PanelId, x: f32, y: f32) -> Option<Hit> {
        self.panels
            .iter()
            .find(|p| p.id == id)?
            .hits
            .iter()
            .find(|h| h.b.contains(x, y))
            .cloned()
    }

    /// Pause the countdown of the notification under the pointer.
    fn update_hover(&mut self) {
        let under = self.ptr.and_then(|(id, x, y)| {
            self.panels
                .iter()
                .find(|p| p.id == id)?
                .cards
                .iter()
                .find(|c| c.id != 0 && c.b.contains(x, y))
                .map(|c| c.id)
        });
        if under == self.hover {
            return;
        }
        let now = self.now_ms();
        if let Some(old) = self.hover {
            self.model.queue.set_paused(old, false, now);
        }
        if let Some(new) = under {
            self.model.queue.set_paused(new, true, now);
        }
        self.hover = under;
        self.arm_expiry();
    }

    fn press(&mut self, id: PanelId, x: f32, y: f32, button: u32) {
        let Some(hit) = self.hit_at(id, x, y) else {
            return;
        };
        let left = button == BTN_LEFT;
        match hit.act {
            Act::Tag(i) if left => {
                if let Some(h) = self.tag_handles(id).get(i) {
                    self.protos.activate_workspace(h);
                }
            }
            Act::Volume if left || button == BTN_MIDDLE => self.volume(VolumeAction::ToggleMute),
            // ROT-GAP(shell-calendar): clicking the clock should open a
            // month calendar popup; rot-shell has no popup surfaces of its
            // own (rot-ui popups need its single-surface loop).
            Act::Clock => {}
            Act::Body(nid) => {
                let has_default = self
                    .model
                    .queue
                    .get(nid)
                    .is_some_and(|n| n.default_action());
                if left
                    && has_default
                    && let Some(c) = &self.dbus
                {
                    notifyd::action(c, nid, "default");
                }
                if left || button == BTN_RIGHT || button == BTN_MIDDLE {
                    self.dismiss(nid, REASON_DISMISSED);
                }
            }
            Act::Button(nid, key) if left => {
                if let Some(c) = &self.dbus {
                    notifyd::action(c, nid, &key);
                }
                self.dismiss(nid, REASON_DISMISSED);
            }
            _ => {}
        }
    }

    fn tag_handles(&self, id: PanelId) -> Vec<sctk::reexports::protocols::ext::workspace::v1::client::ext_workspace_handle_v1::ExtWorkspaceHandleV1>{
        match self.panels.iter().find(|p| p.id == id).map(|p| &p.kind) {
            Some(Kind::Bar(o)) => self.protos.output_workspaces(o).0,
            _ => vec![],
        }
    }

    fn scroll(&mut self, id: PanelId, x: f32, y: f32, notches: f64) {
        self.scroll_acc += notches;
        let steps = self.scroll_acc.trunc();
        if steps == 0.0 {
            return;
        }
        self.scroll_acc -= steps;
        let dir = if steps > 0.0 { 1 } else { -1 };
        let Some(hit) = self.hit_at(id, x, y) else {
            return;
        };
        for _ in 0..steps.abs() as usize {
            match hit.act {
                Act::Tag(_) => {
                    let (handles, ws) =
                        match self.panels.iter().find(|p| p.id == id).map(|p| &p.kind) {
                            Some(Kind::Bar(o)) => self.protos.output_workspaces(o),
                            _ => return,
                        };
                    if let Some(t) = scroll_target(&ws, dir)
                        && let Some(h) = handles.get(t)
                    {
                        self.protos.activate_workspace(h);
                    }
                }
                Act::Volume => self.volume(if dir > 0 {
                    VolumeAction::Down
                } else {
                    VolumeAction::Up
                }),
                _ => return,
            }
        }
    }

    fn volume(&mut self, a: VolumeAction) {
        let v = &self.model.cfg.volume;
        sys::run_wpctl(sys::volume_args(a, v.step, v.max), self.volume_kick.clone());
    }
}

// ── handlers ────────────────────────────────────────────────────────────

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(i) = self.panel_at(surface) else {
            return;
        };
        let p = &mut self.panels[i];
        if p.fractional.is_some() || p.int_scale == factor {
            return;
        }
        p.int_scale = factor.max(1);
        p.apply_scale();
        p.dirty = true;
        self.notes_dirty = true;
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(i) = self.panel_at(surface) {
            self.panels[i].frame_pending = false;
            let id = self.panels[i].id;
            self.draw(id);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let h = self.model.bar_height();
        self.create_panel(Kind::Bar(output.clone()), Some(&output), (0, h));
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.panels
            .retain(|p| !matches!(&p.kind, Kind::Bar(o) if o == &output));
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor took the surface away (its output went).
        self.panels
            .retain(|p| p.layer.wl_surface() != layer.wl_surface());
        self.notes_dirty = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.panel_at(layer.wl_surface()) else {
            return;
        };
        let p = &mut self.panels[i];
        let (nw, nh) = c.new_size;
        if nw > 0 {
            p.logical.0 = nw;
        }
        if nh > 0 {
            p.logical.1 = nh;
        }
        p.configured = true;
        p.dirty = true;
        p.apply_scale();
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    self.cursor_dev = self.cursor_mgr.as_ref().map(|m| m.get_shape_device(&p, qh));
                    self.pointer = Some(p);
                }
                Err(e) => eprintln!("rot-shell: pointer: {e}"),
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
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(d) = self.cursor_dev.take() {
                d.destroy();
            }
            p.release();
            self.ptr = None;
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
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
            let Some(i) = self.panel_at(&e.surface) else {
                continue;
            };
            let id = self.panels[i].id;
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            match e.kind {
                PointerEventKind::Enter { serial } => {
                    self.ptr = Some((id, x, y));
                    if let Some(d) = &self.cursor_dev {
                        d.set_shape(serial, Shape::Default);
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if self.ptr.is_some_and(|(p, ..)| p == id) {
                        self.ptr = None;
                    }
                }
                PointerEventKind::Motion { .. } => self.ptr = Some((id, x, y)),
                PointerEventKind::Press { button, .. } => {
                    self.ptr = Some((id, x, y));
                    self.press(id, x, y, button);
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let notches = if vertical.value120 != 0 {
                        f64::from(vertical.value120) / 120.0
                    } else if vertical.discrete != 0 {
                        f64::from(vertical.discrete)
                    } else {
                        vertical.absolute / 15.0
                    };
                    self.scroll(id, x, y, notches);
                }
                _ => {}
            }
        }
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState];
}

sctk::delegate_registry!(State);
sctk::delegate_dispatch2!(State);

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
        _: &QueueHandle<State>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = e else {
            return;
        };
        let Some(p) = st.panels.iter_mut().find(|p| p.id == self.0) else {
            return;
        };
        let s = scale as f32 / 120.0;
        if p.frac_scale != Some(s) {
            if p.int_scale != 1 {
                p.layer.wl_surface().set_buffer_scale(1);
                p.int_scale = 1;
            }
            p.frac_scale = Some(s);
            p.apply_scale();
            p.dirty = true;
            st.notes_dirty = true;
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
