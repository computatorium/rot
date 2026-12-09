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
use std::time::Duration;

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
use sctk::reexports::calloop::generic::Generic;
use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::calloop::{
    self, EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
};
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
use sctk::reexports::protocols::xdg::shell::client::{xdg_positioner, xdg_surface};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use sctk::seat::pointer::cursor_shape::CursorShapeManager;
use sctk::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::{
    self, KeyboardInteractivity, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use sctk::shell::xdg::dialog::{Dialog, DialogHandler};
use sctk::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use sctk::shell::xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler};
use sctk::shell::xdg::{XdgPositioner, XdgShell, XdgSurface as XdgSurfaceExt};
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use rot_text::TextSystem;

use crate::dialog::{DialogId, DialogOut, DialogSpec, DialogState};
use crate::geom::{Bounds, Damage, PxRect};
use crate::paint::Painter;
use crate::popup::{Adjust, IRect, KeyAction, PopupContent, PopupResult, PopupSpec, Side};
use crate::theme::tooltip_delay_ms;
use crate::ui::Ui;
use crate::waker::{Message, Waker};
use crate::watch::{Reload, ThemeWatch, Watcher, appearance_dirs};
use crate::widget::{
    CursorShape, Event, Input, Key, KeyPress, Mods, Request, SurfaceRequest, WidgetId,
};
use crate::widgets::tooltip_popup;

/// The application side of the loop.
pub trait App {
    /// Every key press first comes here (bindings, list navigation from a
    /// search field…). Return true to consume it.
    fn key(&mut self, _ui: &mut Ui, _k: &KeyPress) -> bool {
        false
    }
    /// Widget and window events.
    fn event(&mut self, ui: &mut Ui, e: Event);
    /// Called once when the loop starts. Keep the [`Waker`] (or clones of
    /// it) to deliver results from worker threads.
    fn start(&mut self, _ui: &mut Ui, _waker: Waker) {}
    /// A message sent through a [`Waker`], on the UI thread.
    fn message(&mut self, _ui: &mut Ui, _msg: Message) {}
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

type WinId = u32;

enum Surf {
    Window(Window),
    Layer(LayerSurface),
    Popup(Popup),
    Dialog(Dialog),
}

impl Surf {
    fn wl(&self) -> &wl_surface::WlSurface {
        match self {
            Surf::Window(w) => w.wl_surface(),
            Surf::Layer(l) => l.wl_surface(),
            Surf::Popup(p) => p.wl_surface(),
            Surf::Dialog(d) => d.wl_surface(),
        }
    }

    /// The `xdg_surface` popups attach to (layer surfaces use
    /// `get_popup` instead).
    fn xdg_surface(&self) -> Option<xdg_surface::XdgSurface> {
        match self {
            Surf::Window(w) => Some(XdgSurfaceExt::xdg_surface(w).clone()),
            Surf::Popup(p) => Some(p.xdg_surface().clone()),
            Surf::Dialog(d) => Some(d.xdg_surface().clone()),
            Surf::Layer(_) => None,
        }
    }
}

/// What a surface is for.
enum Kind {
    Main,
    Popup(PopupInfo),
    Dialog(DialogInfo),
}

struct PopupInfo {
    /// The widget (in the parent's Ui) that asked for it.
    owner: WidgetId,
    parent: WinId,
    content: Box<dyn PopupContent>,
    tooltip: bool,
    grab: bool,
}

struct DialogInfo {
    id: DialogId,
    state: DialogState,
    modal: bool,
}

/// One Wayland surface with its Ui, scale and buffers: the main window, a
/// popup or a dialog.
struct Win {
    id: WinId,
    kind: Kind,
    surf: Surf,
    ui: Ui,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    int_scale: i32,
    frac_scale: Option<f32>,
    logical: (u32, u32),
    configured: bool,
    frame_pending: bool,
    buffers: Vec<Buf>,
    pending: Damage,
}

impl Win {
    fn scale(&self) -> f32 {
        self.frac_scale.unwrap_or(self.int_scale as f32)
    }

    fn apply_size(&mut self) {
        let (w, h) = self.logical;
        let s = self.scale();
        self.ui.resize(w as f32, h as f32, s);
        if let (Some(vp), true) = (&self.viewport, self.frac_scale.is_some()) {
            vp.set_destination(w as i32, h as i32);
        }
    }
}

/// The tooltip being waited for or shown.
struct Tip {
    win: WinId,
    widget: WidgetId,
    text: String,
    anchor: Bounds,
    timer: Option<RegistrationToken>,
    shown: bool,
}

#[derive(Default)]
struct ImePending {
    preedit: Option<(String, i32, i32)>,
    commit: Option<String>,
    delete: Option<(u32, u32)>,
}

/// User data for protocol objects this module dispatches itself.
pub(crate) struct Proto;

/// User data of a surface's fractional-scale object: which window.
pub(crate) struct ScaleData(WinId);

struct State {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    wins: Vec<Win>,
    next_win: WinId,
    xdg: Option<XdgShell>,
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    spec: WindowSpec,
    qh: QueueHandle<State>,
    app: Box<dyn App>,
    handle: LoopHandle<'static, State>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Window with keyboard focus / under the pointer.
    kbd_focus: Option<WinId>,
    ptr_focus: Option<WinId>,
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
    /// Text systems of closed popups, reused by the next ones.
    text_pool: Vec<TextSystem>,
    tip: Option<Tip>,
    watch: Option<(Watcher, ThemeWatch)>,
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
    let watch = match Watcher::new(appearance_dirs()) {
        Ok(w) => Some((w, ThemeWatch::new(&ui.theme().tokens))),
        Err(e) => {
            eprintln!("rot-ui: not watching rot.toml for changes: {e}");
            None
        }
    };
    let mut state = State {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        pool,
        wins: Vec::new(),
        next_win: 1,
        xdg: None,
        frac_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        viewporter: globals.bind(&qh, 1..=1, Proto).ok(),
        spec: spec.clone(),
        qh: qh.clone(),
        app: Box::new(app),
        handle: event_loop.handle(),
        seat: None,
        keyboard: None,
        pointer: None,
        kbd_focus: None,
        ptr_focus: None,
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
        text_pool: Vec::new(),
        tip: None,
        watch,
        #[cfg(feature = "accessibility")]
        a11y: None,
        exit: false,
    };
    // Output sizes are needed to place a layer surface.
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    state.create_surface(&globals, &qh, ui)?;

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
                        st.wins[0].ui.take_access_dirty();
                        if let Some(a) = &mut st.a11y {
                            a.update(&mut st.wins[0].ui);
                        }
                    }
                    crate::a11y::Msg::Action(r) => {
                        crate::a11y::A11y::action(&mut st.wins[0].ui, &r);
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("accessibility channel: {e}"))?;
    }

    let waker = crate::waker::attach(&event_loop.handle(), |st: &mut State, m| {
        st.app.message(&mut st.wins[0].ui, m);
    })
    .map_err(|e| anyhow::anyhow!(e))?;
    state.app.start(&mut state.wins[0].ui, waker);

    // Live appearance: the inotify descriptor wakes the loop on changes.
    if let Some((w, _)) = &state.watch {
        match w.fd().try_clone_to_owned() {
            Ok(fd) => {
                event_loop
                    .handle()
                    .insert_source(
                        Generic::new(fd, Interest::READ, Mode::Level),
                        |_, _, st: &mut State| {
                            st.theme_changed();
                            Ok(PostAction::Continue)
                        },
                    )
                    .map_err(|e| anyhow::anyhow!("watching rot.toml: {e}"))?;
            }
            Err(e) => eprintln!("rot-ui: not watching rot.toml for changes: {e}"),
        }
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
    fn alloc_id(&mut self) -> WinId {
        let id = self.next_win;
        self.next_win += 1;
        id
    }

    fn idx(&self, id: WinId) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    fn win_at(&self, s: &wl_surface::WlSurface) -> Option<usize> {
        self.wins.iter().position(|w| w.surf.wl() == s)
    }

    /// Fractional-scale and viewport objects for a new surface (both or
    /// neither; integer buffer scale otherwise).
    fn scale_objects(
        &self,
        wl: &wl_surface::WlSurface,
        id: WinId,
        qh: &QueueHandle<State>,
    ) -> (Option<WpFractionalScaleV1>, Option<WpViewport>) {
        match (&self.frac_mgr, &self.viewporter) {
            (Some(fm), Some(vp)) => (
                Some(fm.get_fractional_scale(wl, qh, ScaleData(id))),
                Some(vp.get_viewport(wl, qh, Proto)),
            ),
            _ => (None, None),
        }
    }

    fn create_surface(
        &mut self,
        globals: &GlobalList,
        qh: &QueueHandle<State>,
        ui: Ui,
    ) -> Result<()> {
        let wl = self.compositor.create_surface(qh);
        let id = self.alloc_id();
        let (fractional, viewport) = self.scale_objects(&wl, id, qh);
        let mut logical = (0, 0);
        let surf = match self.spec.kind.clone() {
            SurfaceKind::Toplevel { width, height } => {
                let xdg = XdgShell::bind(globals, qh).context("xdg_wm_base missing")?;
                let w = xdg.create_window(wl, WindowDecorations::RequestServer, qh);
                w.set_title(self.spec.title.clone());
                w.set_app_id(self.spec.app_id.clone());
                w.set_min_size(Some((160, 80)));
                logical = (width, height);
                w.commit();
                self.xdg = Some(xdg);
                Surf::Window(w)
            }
            SurfaceKind::Layer(ls) => {
                let shell = LayerShell::bind(globals, qh)
                    .context("the compositor does not offer wlr-layer-shell")?;
                // Popups of a layer surface still need xdg_wm_base.
                self.xdg = XdgShell::bind(globals, qh).ok();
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
                Surf::Layer(l)
            }
        };
        let is_layer = matches!(surf, Surf::Layer(_));
        self.wins.push(Win {
            id,
            kind: Kind::Main,
            surf,
            ui,
            viewport,
            fractional,
            int_scale: 1,
            frac_scale: None,
            logical,
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
        });
        if is_layer {
            let out = self.output_size(None);
            self.place_layer(out);
        }
        Ok(())
    }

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
        let Some(Surf::Layer(l)) = self.wins.first().map(|w| &w.surf) else {
            return;
        };
        let l = l.clone();
        let w = ls.width.resolve(out.0);
        let h = match ls.height {
            Extent::Content { max } => {
                let (_, ph) = self.wins[0].ui.preferred_size(Some(w as f32));
                (ph.ceil() as u32).min(max).max(1)
            }
            e => e.resolve(out.1),
        };
        let top = ls.margin_top.resolve(out.1) as i32;
        l.set_size(w, h);
        l.set_margin(top, 0, 0, 0);
        self.wins[0].logical = (w, h);
        l.commit();
    }

    // ROT-GAP(text-subpixel-config): glyphs are always grayscale; rot-text
    // supports RGB/BGR subpixel per output, but there is no per-output
    // setting (rot.toml / wl_output subpixel + transform + scale policy) to
    // turn it on here.

    /// Everything that happens after a batch of events: app events,
    /// popup/dialog plumbing, platform requests, cursor, IME,
    /// accessibility, drawing.
    fn after_dispatch(&mut self, qh: &QueueHandle<State>) {
        // Events can cause requests that cause events (a chosen menu item
        // reaches the app through its owner widget): settle, bounded.
        for _ in 0..8 {
            if !self.pump(qh) {
                break;
            }
        }
        if self.wins[0].ui.should_quit() {
            self.exit = true;
            return;
        }
        self.update_tooltip();
        self.update_cursor();
        self.update_ime();
        self.draw_all(qh);
        #[cfg(feature = "accessibility")]
        if self.wins[0].ui.take_access_dirty()
            && let Some(a) = &mut self.a11y
        {
            a.update(&mut self.wins[0].ui);
        }
    }

    /// Hand every window's pending events, requests and surface requests
    /// on. True if anything was pending.
    fn pump(&mut self, qh: &QueueHandle<State>) -> bool {
        let mut progressed = false;
        let ids: Vec<WinId> = self.wins.iter().map(|w| w.id).collect();
        for id in ids {
            while let Some(i) = self.idx(id)
                && let Some(e) = self.wins[i].ui.next_event()
            {
                progressed = true;
                self.on_event(id, e);
            }
            let Some(i) = self.idx(id) else { continue };
            for r in self.wins[i].ui.take_requests() {
                progressed = true;
                self.request(qh, id, r);
            }
            let Some(i) = self.idx(id) else { continue };
            for s in self.wins[i].ui.take_surface_requests() {
                progressed = true;
                match s {
                    SurfaceRequest::OpenPopup { owner, spec } => {
                        self.open_popup(qh, id, owner, spec);
                    }
                    SurfaceRequest::CloseChildren => self.close_children(id),
                    SurfaceRequest::PopupResult(r) => self.finish_popup(id, r),
                    SurfaceRequest::OpenDialog { id: did, spec } => {
                        self.open_dialog(qh, did, *spec);
                    }
                }
            }
        }
        progressed
    }

    /// One event of a window's Ui: the app's (main), the popup content's or
    /// the dialog's.
    fn on_event(&mut self, id: WinId, e: Event) {
        let Some(i) = self.idx(id) else { return };
        let w = &mut self.wins[i];
        match &mut w.kind {
            Kind::Main => self.app.event(&mut w.ui, e),
            Kind::Popup(p) => {
                let r = if e == Event::Cancel {
                    Some(PopupResult::Dismissed)
                } else {
                    p.content.event(&mut w.ui, e)
                };
                if let Some(r) = r {
                    self.finish_popup(id, r);
                }
            }
            Kind::Dialog(d) => match d.state.event(e) {
                Some(DialogOut::Close(r)) => {
                    let did = d.id;
                    self.remove_tree(id);
                    self.app
                        .event(&mut self.wins[0].ui, Event::DialogClosed(did, r));
                }
                Some(DialogOut::Forward(ev)) => {
                    let did = d.id;
                    self.app
                        .event(&mut self.wins[0].ui, Event::Dialog(did, Box::new(ev)));
                }
                None => {}
            },
        }
    }

    // ── popups ──────────────────────────────────────────────────────────

    /// A popup (menu, combo list, tooltip) of window `from`, owned by widget
    /// `owner` of that window's Ui.
    // ROT-GAP(ui-popups): popups are placed once when opened — no
    // xdg_popup.reposition / set_reactive when the parent moves or resizes
    // and no resize afterwards.
    fn open_popup(
        &mut self,
        qh: &QueueHandle<State>,
        from: WinId,
        owner: WidgetId,
        spec: PopupSpec,
    ) {
        let Some(fi) = self.idx(from) else { return };
        if self.xdg.is_none() {
            eprintln!("rot-ui: popups need xdg_wm_base, which the compositor does not offer");
            return;
        }
        let tooltip = !spec.grab;
        if spec.grab {
            // A new menu replaces the open ones of the same window.
            self.hide_tooltip();
            self.close_children(from);
        }
        let scale = self.wins[fi].scale();
        let (int_scale, frac_scale) = (self.wins[fi].int_scale, self.wins[fi].frac_scale);
        let pid = self.alloc_id();
        let text = self.text_pool.pop().unwrap_or_default();
        let mut ui = self.wins[fi].ui.new_like(text);
        let PopupSpec {
            anchor_rect,
            anchor,
            gravity,
            adjust,
            offset,
            min_width,
            grab,
            mut content,
        } = spec;
        content.build(&mut ui);
        let (pw, ph) = ui.preferred_size(None);
        let (w, h) = (
            (pw.max(min_width).ceil() as i32).max(1),
            (ph.ceil() as i32).max(1),
        );
        ui.resize(w as f32, h as f32, scale);

        let Some(xdg) = self.xdg.as_ref() else { return };
        let Ok(pos) = XdgPositioner::new(xdg) else {
            return;
        };
        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, pid, qh);
        let r = IRect::around(anchor_rect);
        pos.set_size(w, h);
        pos.set_anchor_rect(r.x, r.y, r.w, r.h);
        pos.set_anchor(map_anchor(anchor));
        pos.set_gravity(map_gravity(gravity));
        pos.set_constraint_adjustment(map_adjust(adjust));
        pos.set_offset(offset.0, offset.1);

        let parent = self.wins[fi].surf.xdg_surface();
        let popup = match Popup::from_surface(parent.as_ref(), &pos, qh, wl.clone(), xdg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("rot-ui: cannot create a popup: {e}");
                return;
            }
        };
        if let Surf::Layer(l) = &self.wins[fi].surf {
            l.get_popup(popup.xdg_popup());
        }
        if grab && let Some(seat) = &self.seat {
            popup.xdg_popup().grab(seat, self.serial);
        }
        if fractional.is_none() && int_scale != 1 {
            wl.set_buffer_scale(int_scale);
        }
        popup.wl_surface().commit();
        self.wins.push(Win {
            id: pid,
            kind: Kind::Popup(PopupInfo {
                owner,
                parent: from,
                content,
                tooltip,
                grab,
            }),
            surf: Surf::Popup(popup),
            ui,
            viewport,
            fractional,
            int_scale,
            frac_scale,
            logical: (w as u32, h as u32),
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
        });
    }

    /// Close every popup opened from `parent` (and what they opened).
    fn close_children(&mut self, parent: WinId) {
        let kids: Vec<WinId> = self
            .wins
            .iter()
            .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.parent == parent))
            .map(|w| w.id)
            .collect();
        for k in kids {
            self.remove_tree(k);
        }
    }

    /// The popup ended: close it and what it opened, and tell its owner.
    fn finish_popup(&mut self, id: WinId, r: PopupResult) {
        let Some(i) = self.idx(id) else { return };
        let Kind::Popup(p) = &self.wins[i].kind else {
            return;
        };
        let (owner, parent, tooltip) = (p.owner, p.parent, p.tooltip);
        self.remove_tree(id);
        if tooltip {
            return;
        }
        if let Some(pi) = self.idx(parent) {
            self.wins[pi].ui.popup_result(owner, r);
        }
    }

    /// Remove a window and every popup opened from it, topmost first
    /// (xdg_popup must be destroyed in stacking order).
    fn remove_tree(&mut self, id: WinId) {
        let mut tree = vec![id];
        for w in &self.wins {
            if let Kind::Popup(p) = &w.kind
                && tree.contains(&p.parent)
            {
                tree.push(w.id);
            }
        }
        // Creation order = stacking order; remove the newest first.
        let mut order: Vec<usize> = tree.iter().filter_map(|t| self.idx(*t)).collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for i in order {
            self.remove_win(i);
        }
    }

    fn remove_win(&mut self, i: usize) {
        if i == 0 {
            return;
        }
        let w = self.wins.remove(i);
        if self.kbd_focus == Some(w.id) {
            self.kbd_focus = None;
        }
        if self.ptr_focus == Some(w.id) {
            self.ptr_focus = None;
        }
        let Win {
            viewport,
            fractional,
            ui,
            ..
        } = w;
        if let Some(v) = viewport {
            v.destroy();
        }
        if let Some(f) = fractional {
            f.destroy();
        }
        self.text_pool.push(ui.into_text_system());
    }

    fn has_grab_popup(&self) -> bool {
        self.wins
            .iter()
            .any(|w| matches!(&w.kind, Kind::Popup(p) if p.grab))
    }

    fn modal_open(&self) -> bool {
        self.wins
            .iter()
            .any(|w| matches!(&w.kind, Kind::Dialog(d) if d.modal))
    }

    // ── dialogs ─────────────────────────────────────────────────────────

    fn open_dialog(&mut self, qh: &QueueHandle<State>, did: DialogId, spec: DialogSpec) {
        if self.xdg.is_none() {
            eprintln!("rot-ui: dialogs need xdg_wm_base, which the compositor does not offer");
            self.app
                .event(&mut self.wins[0].ui, Event::DialogClosed(did, None));
            return;
        }
        let id = self.alloc_id();
        let (title, width, modal) = (spec.title.clone(), spec.width, spec.modal);
        let scale = self.wins[0].scale();
        let (int_scale, frac_scale) = (self.wins[0].int_scale, self.wins[0].frac_scale);
        let text = self.text_pool.pop().unwrap_or_default();
        let mut ui = self.wins[0].ui.new_like(text);
        let state = DialogState::build(spec, &mut ui);
        let (_, ph) = ui.preferred_size(Some(width));
        let (w, h) = (width.ceil() as u32, ph.ceil().max(1.0) as u32);
        ui.resize(w as f32, h as f32, scale);

        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, id, qh);
        let Some(xdg) = self.xdg.as_ref() else { return };
        let parent = match &self.wins[0].surf {
            Surf::Window(p) => Some(p.clone()),
            _ => None,
        };
        let surf = match &parent {
            Some(p) => match xdg.create_dialog(
                wl.clone(),
                WindowDecorations::RequestServer,
                qh,
                p.xdg_toplevel(),
            ) {
                Ok(d) => {
                    d.xdg_toplevel().set_title(title);
                    d.xdg_toplevel().set_app_id(self.spec.app_id.clone());
                    d.xdg_toplevel().set_min_size(w as i32, h as i32);
                    d.set_modal(modal);
                    d.wl_surface().commit();
                    Surf::Dialog(d)
                }
                // No xdg-dialog-v1: a plain child toplevel; the input gate
                // below still blocks the parent.
                Err(_) => {
                    let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
                    win.set_title(title);
                    win.set_app_id(self.spec.app_id.clone());
                    win.set_parent(Some(p));
                    win.set_min_size(Some((w, h)));
                    win.commit();
                    Surf::Window(win)
                }
            },
            None => {
                let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
                win.set_title(title);
                win.set_app_id(self.spec.app_id.clone());
                win.set_min_size(Some((w, h)));
                win.commit();
                Surf::Window(win)
            }
        };
        if fractional.is_none() && int_scale != 1 {
            wl.set_buffer_scale(int_scale);
        }
        self.wins.push(Win {
            id,
            kind: Kind::Dialog(DialogInfo {
                id: did,
                state,
                modal,
            }),
            surf,
            ui,
            viewport,
            fractional,
            int_scale,
            frac_scale,
            logical: (w, h),
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
        });
    }

    // ── tooltips ────────────────────────────────────────────────────────

    /// Arm, keep or drop the tooltip for what the pointer rests on.
    fn update_tooltip(&mut self) {
        let want = if self.has_grab_popup() {
            None
        } else {
            self.ptr_focus.and_then(|id| self.idx(id)).and_then(|i| {
                let w = &self.wins[i];
                w.ui.tooltip_target().map(|(wd, t, b)| (w.id, wd, t, b))
            })
        };
        match want {
            Some((win, widget, ..))
                if self
                    .tip
                    .as_ref()
                    .is_some_and(|t| t.win == win && t.widget == widget) => {}
            Some((win, widget, text, anchor)) => {
                self.hide_tooltip();
                let ms = tooltip_delay_ms(&self.wins[0].ui.theme().tokens);
                let timer = self
                    .handle
                    .insert_source(
                        Timer::from_duration(Duration::from_millis(u64::from(ms))),
                        |_, _, st: &mut State| {
                            st.tooltip_fire();
                            TimeoutAction::Drop
                        },
                    )
                    .ok();
                self.tip = Some(Tip {
                    win,
                    widget,
                    text,
                    anchor,
                    timer,
                    shown: false,
                });
            }
            None => self.hide_tooltip(),
        }
    }

    fn hide_tooltip(&mut self) {
        let Some(t) = self.tip.take() else { return };
        if let Some(tok) = t.timer {
            self.handle.remove(tok);
        }
        if t.shown {
            let tips: Vec<WinId> = self
                .wins
                .iter()
                .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.tooltip))
                .map(|w| w.id)
                .collect();
            for id in tips {
                self.remove_tree(id);
            }
        }
    }

    fn tooltip_fire(&mut self) {
        let Some(t) = self.tip.as_mut() else { return };
        t.timer = None;
        if t.shown {
            return;
        }
        t.shown = true;
        let (win, widget, text, anchor) = (t.win, t.widget, t.text.clone(), t.anchor);
        let qh = self.qh.clone();
        self.open_popup(&qh, win, widget, tooltip_popup(&text, anchor));
    }

    // ── theme ───────────────────────────────────────────────────────────

    /// rot.toml or a palette changed on disk.
    fn theme_changed(&mut self) {
        let Some((w, tw)) = &mut self.watch else {
            return;
        };
        if !w.drain() {
            return;
        }
        match tw.apply(crate::theme::load_tokens()) {
            Reload::Changed(t) => {
                self.hide_tooltip();
                let popups: Vec<WinId> = self
                    .wins
                    .iter()
                    .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.parent == self.wins[0].id))
                    .map(|w| w.id)
                    .collect();
                for p in popups {
                    self.remove_tree(p);
                }
                self.wins[0].ui.set_tokens(&t);
                let theme = self.wins[0].ui.theme().clone();
                for w in self.wins.iter_mut().skip(1) {
                    w.ui.adopt_theme(&theme);
                }
            }
            Reload::Invalid(line) => eprintln!("{line}"),
            Reload::Unchanged => {}
        }
    }

    // ── drawing ─────────────────────────────────────────────────────────

    fn draw_all(&mut self, qh: &QueueHandle<State>) {
        for i in 0..self.wins.len() {
            self.draw_win(i, qh);
        }
    }

    fn draw_win(&mut self, i: usize, qh: &QueueHandle<State>) {
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        if !win.configured || win.frame_pending {
            return;
        }
        let wl = win.surf.wl().clone();
        let new = win.ui.take_damage();
        win.pending.extend(&new);
        if win.pending.is_empty() {
            return;
        }
        let (w, h) = win.ui.buffer_size();
        win.buffers.retain(|b| b.size == (w, h));
        let free = (0..win.buffers.len())
            .find(|&b| win.buffers[b].buffer.canvas(&mut self.pool).is_some());
        let idx = match free {
            Some(b) => b,
            None if win.buffers.len() < MAX_BUFFERS => {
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
                win.buffers.push(Buf {
                    buffer,
                    size: (w, h),
                    stale,
                });
                win.buffers.len() - 1
            }
            // All buffers held: retry on the next frame callback.
            None => return,
        };
        let frame = win.pending.take();
        for b in &mut win.buffers {
            b.stale.extend(&frame);
        }
        let region = win.buffers[idx].stale.take();
        let Some(canvas) = win.buffers[idx].buffer.canvas(&mut self.pool) else {
            return;
        };
        let mut painter = Painter::new(canvas, w, h, rot_text::PixelOrder::Bgra);
        win.ui.paint(&mut painter, &region);
        for r in &frame {
            wl.damage_buffer(r.x0, r.y0, r.w(), r.h());
        }
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = win.buffers[idx].buffer.attach_to(&wl) {
            eprintln!("rot-ui: attaching buffer: {e}");
            return;
        }
        win.frame_pending = true;
        wl.commit();
    }

    /// Clipboard and selection requests of window `id`.
    fn request(&mut self, qh: &QueueHandle<State>, id: WinId, r: Request) {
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
                    self.paste_to(id, target, t);
                    return;
                }
                if !primary && self.copy_source.is_some() {
                    let t = self.clipboard.clone();
                    self.paste_to(id, target, t);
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
                                st.paste_to(id, target, text);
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

    fn paste_to(&mut self, id: WinId, target: WidgetId, text: String) {
        if let Some(i) = self.idx(id) {
            self.wins[i].ui.paste(target, text);
        }
    }

    /// Window that gets keys: the topmost grabbing popup, else the one with
    /// keyboard focus, else the main window.
    fn key_target(&self) -> usize {
        self.wins
            .iter()
            .rposition(|w| matches!(&w.kind, Kind::Popup(p) if p.grab))
            .or_else(|| self.kbd_focus.and_then(|id| self.idx(id)))
            .unwrap_or(0)
    }

    fn update_cursor(&mut self) {
        let want = self
            .ptr_focus
            .and_then(|id| self.idx(id))
            .map_or(CursorShape::Default, |i| self.wins[i].ui.cursor());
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

    /// Keep text-input-v3 in step with the focused widget of the window
    /// that has the keyboard.
    fn update_ime(&mut self) {
        let Some(ti) = &self.text_input else { return };
        if !self.ti_entered {
            return;
        }
        let target = self.key_target();
        let st = self.wins.get(target).and_then(|w| w.ui.ime());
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
        self.hide_tooltip();
        let i = self.key_target();
        let id = self.wins[i].id;
        let modal = self.modal_open();
        let w = &mut self.wins[i];
        match &mut w.kind {
            Kind::Main => {
                // A modal dialog owns the keyboard.
                if modal {
                    return;
                }
                if !self.app.key(&mut w.ui, &kp) {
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
        let Some(i) = self.win_at(surface) else {
            return;
        };
        let w = &mut self.wins[i];
        // With fractional scaling the viewport does the scaling.
        if w.fractional.is_some() || w.int_scale == factor {
            return;
        }
        w.int_scale = factor.max(1);
        surface.set_buffer_scale(w.int_scale);
        w.apply_size();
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
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(i) = self.win_at(surface) {
            self.wins[i].frame_pending = false;
            self.draw_win(i, qh);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        // A layer surface sized for a guessed output is re-placed for the
        // one it actually landed on.
        if self.win_at(surface) == Some(0) && matches!(self.wins[0].surf, Surf::Layer(_)) {
            let out = self.output_size(Some(output));
            let before = self.wins[0].logical;
            self.place_layer(out);
            if self.wins[0].logical != before {
                self.wins[0].apply_size();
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
        self.wins[0].ui.close_requested();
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
        let w = &mut self.wins[0];
        let (nw, nh) = c.new_size;
        if nw > 0 {
            w.logical.0 = nw;
        }
        if nh > 0 {
            w.logical.1 = nh;
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(0, qh);
    }
}

impl State {
    /// A toplevel (the main window or a dialog) was configured.
    fn toplevel_configured(
        &mut self,
        qh: &QueueHandle<State>,
        surface: &wl_surface::WlSurface,
        c: &WindowConfigure,
    ) {
        let Some(i) = self.win_at(surface) else {
            return;
        };
        let w = &mut self.wins[i];
        if let Some(nw) = c.new_size.0 {
            w.logical.0 = nw.get();
        }
        if let Some(nh) = c.new_size.1 {
            w.logical.1 = nh.get();
        }
        w.ui.set_window_focused(c.is_activated());
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }

    fn close_requested_for(&mut self, surface: &wl_surface::WlSurface) {
        if let Some(i) = self.win_at(surface) {
            self.wins[i].ui.close_requested();
        }
    }
}

impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, w: &Window) {
        self.close_requested_for(w.wl_surface());
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        w: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        self.toplevel_configured(qh, w.wl_surface(), &c);
    }
}

impl DialogHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, d: &Dialog) {
        self.close_requested_for(d.wl_surface());
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        d: &Dialog,
        c: WindowConfigure,
        _: u32,
    ) {
        self.toplevel_configured(qh, d.wl_surface(), &c);
    }
}

impl PopupHandler for State {
    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        c: PopupConfigure,
    ) {
        let Some(i) = self.win_at(popup.wl_surface()) else {
            return;
        };
        let w = &mut self.wins[i];
        if c.width > 0 && c.height > 0 {
            w.logical = (c.width as u32, c.height as u32);
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
    }

    /// The compositor dismissed the popup (outside click, focus lost).
    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if let Some(i) = self.win_at(popup.wl_surface()) {
            let id = self.wins[i].id;
            self.finish_popup(id, PopupResult::Dismissed);
        }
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
        if let Some(i) = self.win_at(surface) {
            self.kbd_focus = Some(self.wins[i].id);
            self.wins[i].ui.set_window_focused(true);
            #[cfg(feature = "accessibility")]
            if i == 0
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
        if let Some(i) = self.win_at(surface) {
            if self.kbd_focus == Some(self.wins[i].id) {
                self.kbd_focus = None;
            }
            self.wins[i].ui.set_window_focused(false);
            #[cfg(feature = "accessibility")]
            if i == 0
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
            let Some(i) = self.win_at(&e.surface) else {
                continue;
            };
            let id = self.wins[i].id;
            // A modal dialog blocks the window under it.
            let blocked = i == 0 && self.modal_open();
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            let ui = &mut self.wins[i].ui;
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
                PointerEventKind::Motion { .. } if !blocked => ui.pointer_move(x, y),
                PointerEventKind::Press {
                    button,
                    serial,
                    time,
                } => {
                    self.serial = serial;
                    if !blocked {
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
        let w = &mut st.wins[i];
        if w.frac_scale != Some(s) {
            if w.int_scale != 1 {
                w.surf.wl().set_buffer_scale(1);
                w.int_scale = 1;
            }
            w.frac_scale = Some(s);
            w.apply_size();
            st.draw_win(i, qh);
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
                let wi = st.key_target();
                if let Some((b, a)) = p.delete {
                    st.wins[wi].ui.ime_input(Input::DeleteSurrounding {
                        before: b as usize,
                        after: a as usize,
                    });
                }
                if let Some(t) = p.commit {
                    st.wins[wi].ui.ime_input(Input::Commit(t));
                }
                let (text, b, e) = p.preedit.unwrap_or_default();
                let cursor = (b >= 0 && e >= 0).then_some((b as usize, e as usize));
                st.wins[wi].ui.ime_input(Input::Preedit { text, cursor });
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

fn map_anchor(s: Side) -> xdg_positioner::Anchor {
    use xdg_positioner::Anchor as A;
    match s {
        Side::None => A::None,
        Side::Top => A::Top,
        Side::Bottom => A::Bottom,
        Side::Left => A::Left,
        Side::Right => A::Right,
        Side::TopLeft => A::TopLeft,
        Side::TopRight => A::TopRight,
        Side::BottomLeft => A::BottomLeft,
        Side::BottomRight => A::BottomRight,
    }
}

fn map_gravity(s: Side) -> xdg_positioner::Gravity {
    use xdg_positioner::Gravity as G;
    match s {
        Side::None => G::None,
        Side::Top => G::Top,
        Side::Bottom => G::Bottom,
        Side::Left => G::Left,
        Side::Right => G::Right,
        Side::TopLeft => G::TopLeft,
        Side::TopRight => G::TopRight,
        Side::BottomLeft => G::BottomLeft,
        Side::BottomRight => G::BottomRight,
    }
}

fn map_adjust(a: Adjust) -> xdg_positioner::ConstraintAdjustment {
    use xdg_positioner::ConstraintAdjustment as C;
    let mut c = C::None;
    if a.slide_x {
        c |= C::SlideX;
    }
    if a.slide_y {
        c |= C::SlideY;
    }
    if a.flip_x {
        c |= C::FlipX;
    }
    if a.flip_y {
        c |= C::FlipY;
    }
    c
}
