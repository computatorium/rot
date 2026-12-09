//! Platform layer: one Wayland surface driven by one calloop loop.
//!
//! - xdg-toplevel (server-side decorations requested; Rot's compositor is
//!   chromeless) or wlr layer-shell surface, chosen by [`WindowSpec`];
//! - wl_shm buffers from an SCTK `SlotPool`: a buffer is reused once the
//!   compositor released it; each buffer remembers the damage it has not
//!   seen yet, so only damaged regions are repainted into it (no full
//!   copies), and `wl_surface.damage_buffer` carries only the new damage;
//! - a frame callback gates every commit; nothing is drawn without damage;
//! - wp_fractional_scale_v1 + wp_viewporter: buffers at physical size for
//!   exact fractional scaling; integer `wl_surface` scale otherwise;
//! - keyboard through xkbcommon with compositor-driven repeat (SCTK),
//!   pointer with high-resolution wheel (value120), cursor-shape-v1;
//! - clipboard (wl_data_device) and primary selection, text only;
//! - text-input-v3 for input methods; AccessKit over AT-SPI.
//!
//! The loop blocks in `epoll` between events: no timers run unless a key
//! repeats.

use std::io::{Read, Write};

use anyhow::{Context, Result, bail};
use sctk::compositor::{CompositorHandler, CompositorState, FrameCallbackData};
use sctk::data_device_manager::data_device::{DataDevice, DataDeviceHandler};
use sctk::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use sctk::data_device_manager::data_source::{CopyPasteSource, DataSourceHandler};
use sctk::data_device_manager::{DataDeviceManagerState, WritePipe};
use sctk::output::{OutputHandler, OutputState};
use sctk::primary_selection::PrimarySelectionManagerState;
use sctk::primary_selection::device::{PrimarySelectionDevice, PrimarySelectionDeviceHandler};
use sctk::primary_selection::selection::{PrimarySelectionSource, PrimarySelectionSourceHandler};
use sctk::reexports::calloop::{self, EventLoop, LoopHandle, PostAction};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::{GlobalList, registry_queue_init};
use sctk::reexports::client::protocol::{
    wl_data_device, wl_data_device_manager, wl_data_source, wl_keyboard, wl_output, wl_pointer,
    wl_seat, wl_shm, wl_surface,
};
use sctk::reexports::client::{Connection, Proxy, QueueHandle};
use sctk::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use sctk::reexports::protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
    zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
};
use sctk::reexports::protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{self, ZwpTextInputV3},
};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use sctk::seat::pointer::cursor_shape::CursorShapeManager;
use sctk::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::{
    self, KeyboardInteractivity, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use sctk::shell::xdg::XdgShell;
use sctk::shell::xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler};
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use crate::geom::{Damage, PxRect};
use crate::paint::Painter;
use crate::ui::Ui;
use crate::widget::{CursorShape, Event, Input, Key, KeyPress, Mods, Request};

/// The application side of the loop.
pub trait App {
    /// Every key press first comes here (bindings, list navigation from a
    /// search field…). Return true to consume it.
    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> bool {
        false
    }
    /// Widget and window events.
    fn event(&mut self, ui: &mut Ui, e: Event);
}

/// Which edges a layer surface is anchored to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

/// Keyboard interactivity of a layer surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardMode {
    None,
    /// Takes the keyboard while mapped (launchers, lock-like overlays).
    #[default]
    Exclusive,
    OnDemand,
}

/// A size relative to the output, resolved when the output is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    Px(u32),
    /// `fraction` of the output's logical size, clamped.
    Output {
        fraction: f32,
        min: u32,
        max: u32,
    },
    /// The UI's preferred size at the resolved width (height only).
    Content {
        max: u32,
    },
}

impl Extent {
    fn resolve(self, output: i32) -> u32 {
        match self {
            Extent::Px(v) => v,
            Extent::Output { fraction, min, max } => {
                ((output.max(0) as f32 * fraction).round() as u32).clamp(min, max.max(min))
            }
            Extent::Content { max } => max,
        }
    }
}

/// Layer-shell placement.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerSpec {
    pub namespace: String,
    pub layer: wlr_layer::Layer,
    pub anchor: Anchor,
    pub width: Extent,
    pub height: Extent,
    /// Distance from the top output edge (with `anchor.top`).
    pub margin_top: Extent,
    pub keyboard: KeyboardMode,
    pub exclusive_zone: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceKind {
    Toplevel { width: u32, height: u32 },
    Layer(LayerSpec),
}

/// What to open.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpec {
    pub title: String,
    pub app_id: String,
    pub kind: SurfaceKind,
}

impl WindowSpec {
    pub fn toplevel(title: &str, app_id: &str, width: u32, height: u32) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: app_id.into(),
            kind: SurfaceKind::Toplevel { width, height },
        }
    }

    pub fn layer(title: &str, spec: LayerSpec) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: spec.namespace.clone(),
            kind: SurfaceKind::Layer(spec),
        }
    }
}

enum Surf {
    Window(Window),
    Layer(LayerSurface),
}

impl Surf {
    fn wl(&self) -> &wl_surface::WlSurface {
        match self {
            Surf::Window(w) => w.wl_surface(),
            Surf::Layer(l) => l.wl_surface(),
        }
    }
}

struct Buf {
    buffer: Buffer,
    size: (u32, u32),
    /// Damage this buffer has not been repainted for yet.
    stale: Damage,
}

/// Maximum buffers in flight (two normally; a third only if the
/// compositor holds both).
const MAX_BUFFERS: usize = 3;

const TEXT_MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

#[derive(Default)]
struct ImePending {
    preedit: Option<(String, i32, i32)>,
    commit: Option<String>,
    delete: Option<(u32, u32)>,
}

/// User data for protocol objects this module dispatches itself.
pub(crate) struct Proto;

struct State {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    buffers: Vec<Buf>,
    pending: Damage,
    surface: Option<Surf>,
    spec: WindowSpec,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    int_scale: i32,
    frac_scale: Option<f32>,
    logical: (u32, u32),
    configured: bool,
    frame_pending: bool,
    ui: Ui,
    app: Box<dyn App>,
    handle: LoopHandle<'static, State>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_mgr: Option<CursorShapeManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    cursor_serial: u32,
    cursor: Option<CursorShape>,
    mods: Modifiers,
    serial: u32,
    ddm: Option<DataDeviceManagerState>,
    data_device: Option<DataDevice>,
    copy_source: Option<CopyPasteSource>,
    clipboard: String,
    psm: Option<PrimarySelectionManagerState>,
    primary_device: Option<PrimarySelectionDevice>,
    primary_source: Option<PrimarySelectionSource>,
    primary: String,
    ti_mgr: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    ti_enabled: bool,
    /// text-input `enter` received for our surface (enable only then).
    ti_entered: bool,
    ti_state: Option<(String, usize, usize, [i32; 4])>,
    ime: ImePending,
    #[cfg(feature = "accessibility")]
    a11y: Option<crate::a11y::A11y>,
    exit: bool,
}

/// Open the surface and run until [`Ui::quit`] or the compositor closes it.
pub fn run(spec: WindowSpec, ui: Ui, app: impl App + 'static) -> Result<()> {
    let conn = Connection::connect_to_env()
        .context("cannot connect to a Wayland compositor (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).context("reading the Wayland registry")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, State> =
        EventLoop::try_new().context("creating the event loop")?;
    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor missing")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm missing")?;
    let pool = SlotPool::new(256 * 256 * 4, &shm).context("creating the shm pool")?;
    let mut state = State {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        pool,
        buffers: Vec::new(),
        pending: Damage::default(),
        surface: None,
        spec: spec.clone(),
        viewport: None,
        fractional: None,
        int_scale: 1,
        frac_scale: None,
        logical: (0, 0),
        configured: false,
        frame_pending: false,
        ui,
        app: Box::new(app),
        handle: event_loop.handle(),
        keyboard: None,
        pointer: None,
        cursor_mgr: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_dev: None,
        cursor_serial: 0,
        cursor: None,
        mods: Modifiers::default(),
        serial: 0,
        ddm: DataDeviceManagerState::bind(&globals, &qh).ok(),
        data_device: None,
        copy_source: None,
        clipboard: String::new(),
        psm: PrimarySelectionManagerState::bind(&globals, &qh).ok(),
        primary_device: None,
        primary_source: None,
        primary: String::new(),
        ti_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        text_input: None,
        ti_enabled: false,
        ti_entered: false,
        ti_state: None,
        ime: ImePending::default(),
        #[cfg(feature = "accessibility")]
        a11y: None,
        exit: false,
    };
    // Output sizes are needed to place a layer surface.
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    state.create_surface(&globals, &qh)?;

    #[cfg(feature = "accessibility")]
    {
        let (tx, rx) = calloop::channel::channel::<crate::a11y::Msg>();
        state.a11y = Some(crate::a11y::A11y::new(tx, &spec.title));
        event_loop
            .handle()
            .insert_source(rx, |ev, _, st: &mut State| {
                let calloop::channel::Event::Msg(m) = ev else {
                    return;
                };
                match m {
                    crate::a11y::Msg::Activate => {
                        st.ui.take_access_dirty();
                        if let Some(a) = &mut st.a11y {
                            a.update(&mut st.ui);
                        }
                    }
                    crate::a11y::Msg::Action(r) => {
                        crate::a11y::A11y::action(&mut st.ui, &r);
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("accessibility channel: {e}"))?;
    }

    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("adding the Wayland source: {e}"))?;
    while !state.exit {
        event_loop
            .dispatch(None, &mut state)
            .context("event loop")?;
        state.after_dispatch(&qh);
        // Flush requests made outside Wayland callbacks.
        conn.flush().context("flushing to the compositor")?;
    }
    Ok(())
}

impl State {
    fn create_surface(&mut self, globals: &GlobalList, qh: &QueueHandle<State>) -> Result<()> {
        let wl = self.compositor.create_surface(qh);
        if let Ok(fm) = globals.bind::<WpFractionalScaleManagerV1, _, _>(qh, 1..=1, Proto)
            && let Ok(vp) = globals.bind::<WpViewporter, _, _>(qh, 1..=1, Proto)
        {
            self.fractional = Some(fm.get_fractional_scale(&wl, qh, Proto));
            self.viewport = Some(vp.get_viewport(&wl, qh, Proto));
        }
        // ROT-GAP(ui-popups): one surface per loop. Menus, popovers and
        // tooltips need xdg_popup child surfaces with their own Ui, buffers
        // and scale, positioned relative to a widget.
        match self.spec.kind.clone() {
            SurfaceKind::Toplevel { width, height } => {
                let xdg = XdgShell::bind(globals, qh).context("xdg_wm_base missing")?;
                let w = xdg.create_window(wl, WindowDecorations::RequestServer, qh);
                w.set_title(self.spec.title.clone());
                w.set_app_id(self.spec.app_id.clone());
                w.set_min_size(Some((160, 80)));
                self.logical = (width, height);
                w.commit();
                self.surface = Some(Surf::Window(w));
            }
            SurfaceKind::Layer(ls) => {
                let shell = LayerShell::bind(globals, qh)
                    .context("the compositor does not offer wlr-layer-shell")?;
                let l =
                    shell.create_layer_surface(qh, wl, ls.layer, Some(ls.namespace.clone()), None);
                let mut a = wlr_layer::Anchor::empty();
                if ls.anchor.top {
                    a |= wlr_layer::Anchor::TOP;
                }
                if ls.anchor.bottom {
                    a |= wlr_layer::Anchor::BOTTOM;
                }
                if ls.anchor.left {
                    a |= wlr_layer::Anchor::LEFT;
                }
                if ls.anchor.right {
                    a |= wlr_layer::Anchor::RIGHT;
                }
                l.set_anchor(a);
                l.set_keyboard_interactivity(match ls.keyboard {
                    KeyboardMode::None => KeyboardInteractivity::None,
                    KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
                    KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
                });
                l.set_exclusive_zone(ls.exclusive_zone);
                self.surface = Some(Surf::Layer(l));
                let out = self.output_size(None);
                self.place_layer(out);
            }
        }
        Ok(())
    }

    /// Logical size of an output (the given one, else the first known).
    fn output_size(&self, o: Option<&wl_output::WlOutput>) -> (i32, i32) {
        let info = match o {
            Some(o) => self.output_state.info(o),
            None => self
                .output_state
                .outputs()
                .next()
                .and_then(|o| self.output_state.info(&o)),
        };
        info.and_then(|i| i.logical_size).unwrap_or((1280, 800))
    }

    /// Size and place the layer surface for an output, then commit.
    fn place_layer(&mut self, out: (i32, i32)) {
        let SurfaceKind::Layer(ls) = &self.spec.kind else {
            return;
        };
        let Some(Surf::Layer(l)) = &self.surface else {
            return;
        };
        let w = ls.width.resolve(out.0);
        let h = match ls.height {
            Extent::Content { max } => {
                let (_, ph) = self.ui.preferred_size(Some(w as f32));
                (ph.ceil() as u32).min(max).max(1)
            }
            e => e.resolve(out.1),
        };
        let top = ls.margin_top.resolve(out.1) as i32;
        l.set_size(w, h);
        l.set_margin(top, 0, 0, 0);
        self.logical = (w, h);
        l.commit();
    }

    fn scale(&self) -> f32 {
        self.frac_scale.unwrap_or(self.int_scale as f32)
    }

    // ROT-GAP(text-subpixel-config): glyphs are always grayscale; rot-text
    // supports RGB/BGR subpixel per output, but there is no per-output
    // setting (rot.toml / wl_output subpixel + transform + scale policy) to
    // turn it on here.
    fn apply_size(&mut self) {
        let (w, h) = self.logical;
        let s = self.scale();
        self.ui.resize(w as f32, h as f32, s);
        if let (Some(vp), true) = (&self.viewport, self.frac_scale.is_some()) {
            vp.set_destination(w as i32, h as i32);
        }
    }

    /// Everything that happens after a batch of events: app events,
    /// platform requests, cursor, IME, accessibility, drawing.
    fn after_dispatch(&mut self, qh: &QueueHandle<State>) {
        while let Some(e) = self.ui.next_event() {
            self.app.event(&mut self.ui, e);
        }
        for r in self.ui.take_requests() {
            self.request(qh, r);
        }
        if self.ui.should_quit() {
            self.exit = true;
            return;
        }
        self.update_cursor();
        self.update_ime();
        self.draw(qh);
        #[cfg(feature = "accessibility")]
        if self.ui.take_access_dirty()
            && let Some(a) = &mut self.a11y
        {
            a.update(&mut self.ui);
        }
    }

    fn draw(&mut self, qh: &QueueHandle<State>) {
        if !self.configured || self.frame_pending {
            return;
        }
        let Some(surf) = &self.surface else { return };
        let wl = surf.wl().clone();
        let new = self.ui.take_damage();
        self.pending.extend(&new);
        if self.pending.is_empty() {
            return;
        }
        let (w, h) = self.ui.buffer_size();
        self.buffers.retain(|b| b.size == (w, h));
        let free = (0..self.buffers.len())
            .find(|&i| self.buffers[i].buffer.canvas(&mut self.pool).is_some());
        let idx = match free {
            Some(i) => i,
            None if self.buffers.len() < MAX_BUFFERS => {
                let Ok((buffer, _)) = self.pool.create_buffer(
                    w as i32,
                    h as i32,
                    w as i32 * 4,
                    wl_shm::Format::Argb8888,
                ) else {
                    eprintln!("rot-ui: cannot allocate a {w}x{h} shm buffer");
                    return;
                };
                let mut stale = Damage::default();
                stale.add(PxRect::new(0, 0, w as i32, h as i32));
                self.buffers.push(Buf {
                    buffer,
                    size: (w, h),
                    stale,
                });
                self.buffers.len() - 1
            }
            // All buffers held: retry on the next frame callback.
            None => return,
        };
        let frame = self.pending.take();
        for b in &mut self.buffers {
            b.stale.extend(&frame);
        }
        let region = self.buffers[idx].stale.take();
        let Some(canvas) = self.buffers[idx].buffer.canvas(&mut self.pool) else {
            return;
        };
        let mut painter = Painter::new(canvas, w, h, rot_text::PixelOrder::Bgra);
        self.ui.paint(&mut painter, &region);
        for r in &frame {
            wl.damage_buffer(r.x0, r.y0, r.w(), r.h());
        }
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = self.buffers[idx].buffer.attach_to(&wl) {
            eprintln!("rot-ui: attaching buffer: {e}");
            return;
        }
        self.frame_pending = true;
        wl.commit();
    }

    fn request(&mut self, qh: &QueueHandle<State>, r: Request) {
        match r {
            Request::SetClipboard(t) => {
                let (Some(ddm), Some(dev)) = (&self.ddm, &self.data_device) else {
                    return;
                };
                let src = ddm.create_copy_paste_source(qh, TEXT_MIMES);
                src.set_selection(dev, self.serial);
                self.copy_source = Some(src);
                self.clipboard = t;
            }
            Request::SetPrimary(t) => {
                let (Some(psm), Some(dev)) = (&self.psm, &self.primary_device) else {
                    return;
                };
                let src = psm.create_selection_source(qh, TEXT_MIMES);
                src.set_selection(dev, self.serial);
                self.primary_source = Some(src);
                self.primary = t;
            }
            Request::Paste { target, primary } => {
                // Our own selection: no pipe round trip (and no deadlock).
                if primary && self.primary_source.is_some() {
                    let t = self.primary.clone();
                    self.ui.paste(target, t);
                    return;
                }
                if !primary && self.copy_source.is_some() {
                    let t = self.clipboard.clone();
                    self.ui.paste(target, t);
                    return;
                }
                let pipe = if primary {
                    self.primary_device
                        .as_ref()
                        .and_then(|d| d.data().selection_offer())
                        .and_then(|o| {
                            let m = o.with_mime_types(pick_mime)?;
                            o.receive(m).ok()
                        })
                } else {
                    self.data_device
                        .as_ref()
                        .and_then(|d| d.data().selection_offer())
                        .and_then(|o| {
                            let m = o.with_mime_types(pick_mime)?;
                            o.receive(m).ok()
                        })
                };
                let Some(pipe) = pipe else { return };
                let mut buf = Vec::new();
                let res = self
                    .handle
                    .insert_source(pipe, move |_, file, st: &mut State| {
                        let mut chunk = [0u8; 16384];
                        let f: &std::fs::File = file;
                        match (&*f).read(&mut chunk) {
                            Ok(0) | Err(_) => {
                                let text = String::from_utf8_lossy(&buf).into_owned();
                                st.ui.paste(target, text);
                                PostAction::Remove
                            }
                            Ok(n) => {
                                // Bounded: 4 MiB is plenty for a text field.
                                if buf.len() + n <= 4 << 20 {
                                    buf.extend_from_slice(&chunk[..n]);
                                }
                                PostAction::Continue
                            }
                        }
                    });
                if let Err(e) = res {
                    eprintln!("rot-ui: reading the clipboard: {e}");
                }
            }
        }
    }

    fn update_cursor(&mut self) {
        let want = self.ui.cursor();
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
            },
        );
        self.cursor = Some(want);
    }

    /// Keep text-input-v3 in step with the focused widget.
    fn update_ime(&mut self) {
        let Some(ti) = &self.text_input else { return };
        if !self.ti_entered {
            return;
        }
        let st = self.ui.ime();
        match st {
            Some(s) => {
                let r = s.caret_rect;
                let rect = [r.x as i32, r.y as i32, r.w.max(1.0) as i32, r.h as i32];
                let new = (s.text, s.caret, s.anchor, rect);
                if !self.ti_enabled {
                    ti.enable();
                    self.ti_enabled = true;
                    self.ti_state = None;
                }
                if self.ti_state.as_ref() != Some(&new) {
                    // The protocol limits surrounding text to 4000 bytes.
                    if new.0.len() < 4000 {
                        ti.set_surrounding_text(new.0.clone(), new.1 as i32, new.2 as i32);
                    }
                    ti.set_cursor_rectangle(rect[0], rect[1], rect[2], rect[3]);
                    ti.commit();
                    self.ti_state = Some(new);
                }
            }
            None if self.ti_enabled => {
                ti.disable();
                ti.commit();
                self.ti_enabled = false;
                self.ti_state = None;
            }
            None => {}
        }
    }

    fn on_key(&mut self, ev: KeyEvent, repeat: bool) {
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
        if !self.app.key(&mut self.ui, &kp) {
            self.ui.key(kp);
        }
    }
}

fn pick_mime(offered: &[String]) -> Option<String> {
    TEXT_MIMES
        .iter()
        .find(|m| offered.iter().any(|o| o == *m))
        .map(|m| (*m).to_string())
}

fn map_key(k: Keysym) -> Key {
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

// ── SCTK handlers ───────────────────────────────────────────────────────

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // With fractional scaling the viewport does the scaling.
        if self.fractional.is_some() || self.int_scale == factor {
            return;
        }
        self.int_scale = factor.max(1);
        surface.set_buffer_scale(self.int_scale);
        self.apply_size();
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        self.draw(qh);
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        // A layer surface sized for a guessed output is re-placed for the
        // one it actually landed on.
        if matches!(self.surface, Some(Surf::Layer(_))) {
            let out = self.output_size(Some(output));
            let before = self.logical;
            self.place_layer(out);
            if self.logical != before {
                self.apply_size();
            }
        }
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
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.ui.close_requested();
        // The surface is gone; nothing more can be shown.
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (w, h) = c.new_size;
        if w > 0 {
            self.logical.0 = w;
        }
        if h > 0 {
            self.logical.1 = h;
        }
        self.configured = true;
        self.apply_size();
        self.draw(qh);
    }
}

impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.ui.close_requested();
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        if let Some(w) = c.new_size.0 {
            self.logical.0 = w.get();
        }
        if let Some(h) = c.new_size.1 {
            self.logical.1 = h.get();
        }
        self.ui.set_window_focused(c.is_activated());
        self.configured = true;
        self.apply_size();
        self.draw(qh);
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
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
        _: &wl_surface::WlSurface,
        serial: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.serial = serial;
        self.ui.set_window_focused(true);
        #[cfg(feature = "accessibility")]
        if let Some(a) = &mut self.a11y {
            a.focus_changed(true);
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.ui.set_window_focused(false);
        #[cfg(feature = "accessibility")]
        if let Some(a) = &mut self.a11y {
            a.focus_changed(false);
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

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        m: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = m;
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
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            match e.kind {
                PointerEventKind::Enter { serial } => {
                    self.cursor_serial = serial;
                    self.cursor = None;
                    self.ui.pointer_move(x, y);
                }
                PointerEventKind::Leave { .. } => self.ui.pointer_leave(),
                PointerEventKind::Motion { .. } => self.ui.pointer_move(x, y),
                PointerEventKind::Press {
                    button,
                    serial,
                    time,
                } => {
                    self.serial = serial;
                    self.ui.pointer_move(x, y);
                    self.ui.pointer_button(button, true, time);
                }
                PointerEventKind::Release {
                    button,
                    serial,
                    time,
                } => {
                    self.serial = serial;
                    self.ui.pointer_move(x, y);
                    self.ui.pointer_button(button, false, time);
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => {
                    let v120 = |a: &sctk::seat::pointer::AxisScroll| {
                        if a.value120 != 0 {
                            a.value120
                        } else {
                            a.discrete * 120
                        }
                    };
                    self.ui.scroll(
                        horizontal.absolute as f32,
                        vertical.absolute as f32,
                        v120(&horizontal),
                        v120(&vertical),
                    );
                }
            }
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        _: f64,
        _: f64,
        _: &wl_surface::WlSurface,
    ) {
        // ROT-GAP(ui-dnd): drag and drop (as source and target) is not
        // handled; offers are ignored and no drag is ever started.
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}
    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        _: f64,
        _: f64,
    ) {
    }
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
    }
    fn drop_performed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
    }
}

impl DataOfferHandler for State {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: wl_data_device_manager::DndAction,
    ) {
    }
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: wl_data_device_manager::DndAction,
    ) {
    }
}

fn write_all(mut pipe: WritePipe, text: &str) {
    // Small texts; a broken pipe (reader gone) is not an error for us.
    let _ = pipe.write_all(text.as_bytes());
}

impl DataSourceHandler for State {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: String,
        fd: WritePipe,
    ) {
        write_all(fd, &self.clipboard);
    }
    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &wl_data_source::WlDataSource,
    ) {
        if self.copy_source.as_ref().is_some_and(|c| c.inner() == s) {
            self.copy_source = None;
        }
    }
    fn dnd_dropped(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
    }
    fn dnd_finished(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
    }
    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: wl_data_device_manager::DndAction,
    ) {
    }
}

impl PrimarySelectionDeviceHandler for State {
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionDeviceV1,
    ) {
    }
}

impl PrimarySelectionSourceHandler for State {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionSourceV1,
        _: String,
        fd: WritePipe,
    ) {
        write_all(fd, &self.primary);
    }
    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &ZwpPrimarySelectionSourceV1,
    ) {
        if self.primary_source.as_ref().is_some_and(|c| c.inner() == s) {
            self.primary_source = None;
        }
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState];
}

// ── protocols dispatched here ───────────────────────────────────────────

use sctk::dispatch2::Dispatch2;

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

impl Dispatch2<WpFractionalScaleV1, State> for Proto {
    fn event(
        &self,
        st: &mut State,
        _: &WpFractionalScaleV1,
        e: wp_fractional_scale_v1::Event,
        _: &Connection,
        qh: &QueueHandle<State>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = e {
            let s = scale as f32 / 120.0;
            if st.frac_scale != Some(s) {
                if st.int_scale != 1
                    && let Some(surf) = &st.surface
                {
                    surf.wl().set_buffer_scale(1);
                    st.int_scale = 1;
                }
                st.frac_scale = Some(s);
                st.apply_size();
                st.draw(qh);
            }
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

impl Dispatch2<ZwpTextInputManagerV3, State> for Proto {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpTextInputManagerV3,
        _: <ZwpTextInputManagerV3 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpTextInputV3, State> for Proto {
    fn event(
        &self,
        st: &mut State,
        _: &ZwpTextInputV3,
        e: zwp_text_input_v3::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use zwp_text_input_v3::Event as E;
        match e {
            E::Enter { .. } => {
                st.ti_entered = true;
                st.ti_enabled = false;
                st.ti_state = None;
            }
            E::Leave { .. } => {
                st.ti_entered = false;
                if let Some(ti) = &st.text_input {
                    ti.disable();
                    ti.commit();
                }
                st.ti_enabled = false;
            }
            E::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                st.ime.preedit = Some((text.unwrap_or_default(), cursor_begin, cursor_end));
            }
            E::CommitString { text } => st.ime.commit = text,
            E::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                st.ime.delete = Some((before_length, after_length));
            }
            E::Done { .. } => {
                // Order per protocol: delete, commit, then preedit.
                let p = std::mem::take(&mut st.ime);
                if let Some((b, a)) = p.delete {
                    st.ui.ime_input(Input::DeleteSurrounding {
                        before: b as usize,
                        after: a as usize,
                    });
                }
                if let Some(t) = p.commit {
                    st.ui.ime_input(Input::Commit(t));
                }
                let (text, b, e) = p.preedit.unwrap_or_default();
                let cursor = (b >= 0 && e >= 0).then_some((b as usize, e as usize));
                st.ui.ime_input(Input::Preedit { text, cursor });
            }
            _ => {}
        }
    }
}

sctk::delegate_registry!(State);
sctk::delegate_dispatch2!(State);

/// Fail early with a clear message when there is no compositor at all.
pub fn check_display() -> Result<()> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("WAYLAND_SOCKET").is_none()
    {
        bail!("no Wayland session: WAYLAND_DISPLAY is not set");
    }
    Ok(())
}
