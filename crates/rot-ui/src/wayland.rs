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
//! - clipboard (wl_data_device) and primary selection, any MIME types;
//! - text-input-v3 for input methods; AccessKit over AT-SPI.
//!
//! The loop blocks in `epoll` between events: no timers run unless a key
//! repeats.

use std::any::Any;
use std::io::{Read, Write};
use std::rc::Rc;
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
    EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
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

use crate::clipboard::{ClipData, pick_mime};

/// Largest clipboard payload accepted by a paste.
const PASTE_LIMIT: usize = 64 << 20;
const PASTE_TOO_LARGE: &str =
    "Paste failed: the clipboard content is larger than 64 MiB. Copy less and try again.";

/// Add a chunk of a pasted payload; past [`PASTE_LIMIT`] the data is
/// dropped and `over` set, so the paste ends in an error, not a truncation.
fn paste_accumulate(buf: &mut Vec<u8>, over: &mut bool, chunk: &[u8]) {
    if *over || buf.len() + chunk.len() > PASTE_LIMIT {
        *over = true;
        *buf = Vec::new();
    } else {
        buf.extend_from_slice(chunk);
    }
}
use crate::dialog::{DialogId, DialogOut, DialogSpec, DialogState};
use crate::geom::{Bounds, Damage, PxRect};
use crate::paint::Painter;
use crate::popup::{Adjust, IRect, KeyAction, PopupContent, PopupResult, PopupSpec, Side};
use crate::surfaces::{OutputEvent, OutputId, OutputInfo, Registry, SurfaceId};
use crate::theme::tooltip_delay_ms;
use crate::ui::Ui;
use crate::waker::{Message, Waker};
use crate::watch::{Reload, ThemeWatch, Watcher, appearance_dirs};
use crate::widget::{
    CursorShape, Event, Input, Key, KeyPress, Mods, Request, SurfaceRequest, WidgetId,
};
use crate::widgets::tooltip_popup;

/// The application side of the loop for any number of surfaces (see
/// [`run_multi`]). Every callback gets the [`Host`], through which the app
/// opens and closes surfaces and reaches each surface's [`Ui`].
pub trait MultiApp {
    /// Called once when the loop starts, after the compositor's outputs are
    /// known (they are announced right after, as [`OutputEvent::Added`]).
    /// Keep the [`Waker`] to deliver results from worker threads.
    fn start(&mut self, _host: &mut Host<'_>, _waker: Waker) {}
    /// An output appeared, changed or went away.
    fn output(&mut self, _host: &mut Host<'_>, _ev: OutputEvent) {}
    /// Every key press on `surface` first comes here. Return true to
    /// consume it.
    fn key(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _k: &KeyPress) -> bool {
        false
    }
    /// Widget and window events of `surface` (a dialog's events arrive at
    /// the surface that opened it).
    fn event(&mut self, host: &mut Host<'_>, surface: SurfaceId, e: Event);
    /// A message sent through a [`Waker`], on the UI thread.
    fn message(&mut self, _host: &mut Host<'_>, _msg: Message) {}
    /// The compositor closed a surface (a layer surface whose output went
    /// away); it is already gone from the host.
    fn surface_closed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId) {}
    /// `rot.toml [appearance]` changed; every surface already has the new
    /// theme.
    fn theme_changed(&mut self, _host: &mut Host<'_>, _tokens: &crate::Tokens) {}
    /// The compositor announced a new scale for `surface` (its text
    /// metrics, and so a content-sized layer surface, may change).
    fn scale_changed(&mut self, _host: &mut Host<'_>, _surface: SurfaceId, _scale: f32) {}
}

/// The loop as the app sees it during a callback.
pub struct Host<'a> {
    st: &'a mut State,
}

impl Host<'_> {
    /// Open a top-level surface with its own `Ui`. A layer surface goes to
    /// `output` (`None`: the compositor's choice, normally the focused
    /// output).
    pub fn open(
        &mut self,
        spec: WindowSpec,
        output: Option<OutputId>,
        ui: Ui,
    ) -> Result<SurfaceId> {
        self.st.open_surface(spec, output, ui)
    }

    /// Close a surface with its popups and dialogs. Unknown ids are
    /// ignored.
    pub fn close(&mut self, id: SurfaceId) {
        self.st.close_surface(id);
    }

    /// The widget tree of a surface.
    pub fn ui(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        let i = self.st.idx(id.raw())?;
        Some(&mut self.st.wins[i].ui)
    }

    /// The open top-level surfaces, oldest first.
    pub fn surfaces(&self) -> Vec<SurfaceId> {
        self.st.reg.surfaces()
    }

    /// The output a surface was opened on.
    pub fn output_of(&self, id: SurfaceId) -> Option<OutputId> {
        self.st.reg.output_of(id)
    }

    /// The surfaces opened on `output`.
    pub fn surfaces_on(&self, output: OutputId) -> Vec<SurfaceId> {
        self.st.reg.on_output(output)
    }

    /// One output by id.
    pub fn output(&self, id: OutputId) -> Option<&OutputInfo> {
        self.st.reg.output(id)
    }

    /// The compositor's outputs.
    pub fn outputs(&self) -> &[OutputInfo] {
        self.st.reg.outputs()
    }

    /// Change a layer surface's placement (size, margins, anchor, layer,
    /// keyboard, exclusive zone). Extents are resolved again, so call it
    /// after the content of an [`Extent::Content`] surface changed size.
    pub fn set_layer(&mut self, id: SurfaceId, spec: LayerSpec) {
        self.st.set_layer(id, spec);
    }

    /// End the loop.
    pub fn quit(&mut self) {
        self.st.exit = true;
    }

    /// Close a dialog that `surface` opened; no result reaches the app
    /// (see [`crate::Ui::close_dialog`]). Unknown ids are ignored.
    pub fn close_dialog(&mut self, surface: SurfaceId, id: DialogId) {
        self.st.close_dialog_of(surface.raw(), id);
    }

    /// Bind protocols rot-ui does not know on its own connection.
    pub fn wire(&mut self) -> Wire<'_> {
        Wire { st: self.st }
    }
}

/// Access to rot-ui's own Wayland connection for protocols it does not
/// know (ext-workspace, wlr-output-management, ...). Bind the objects with
/// `wire.globals().bind(&wire.queue(), versions, user_data)` where the user
/// data implements `sctk::dispatch2::Dispatch2<Proxy, WlState>`; their events
/// arrive on rot-ui's loop with no extra thread. Keep the app's state for
/// the handlers in an `Rc` shared with the app ([`Wire::set_extra`]) and send
/// results to the app as [`Message`]s through a [`Waker`]. Requests on the
/// objects are flushed after the callback that made them.
pub struct Wire<'a> {
    st: &'a mut State,
}

impl Wire<'_> {
    pub fn globals(&self) -> &GlobalList {
        &self.st.globals
    }

    pub fn queue(&self) -> QueueHandle<State> {
        self.st.qh.clone()
    }

    /// The compositor's outputs with a key (name, else description).
    pub fn output_keys(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.st.output_keys()
    }

    /// Store the state the protocol handlers reach with [`State::extra`].
    pub fn set_extra<T: 'static>(&mut self, extra: Rc<T>) {
        self.st.extra = Some(extra);
    }
}

impl State {
    /// The app's state stored by [`Wire::set_extra`], if it is a `T`.
    pub fn extra<T: 'static>(&self) -> Option<Rc<T>> {
        self.extra.clone()?.downcast::<T>().ok()
    }

    /// The compositor's outputs with a key (name, else description).
    pub fn output_keys(&self) -> Vec<(wl_output::WlOutput, String)> {
        self.output_state
            .outputs()
            .filter_map(|o| {
                let i = self.output_state.info(&o)?;
                Some((o, i.name.or(i.description)?))
            })
            .collect()
    }
}

/// Adapter: an [`App`] with one surface is a [`MultiApp`].
struct Single<A: App> {
    app: A,
    open: Option<(WindowSpec, Ui)>,
    surface: Option<SurfaceId>,
}

impl<A: App> MultiApp for Single<A> {
    fn start(&mut self, host: &mut Host<'_>, waker: Waker) {
        self.app.wire(&mut host.wire(), &waker);
        let Some((spec, ui)) = self.open.take() else {
            return;
        };
        match host.open(spec, None, ui) {
            Ok(id) => {
                self.surface = Some(id);
                if let Some(ui) = host.ui(id) {
                    self.app.start(ui, waker);
                }
            }
            Err(e) => {
                eprintln!("rot-ui: {e:#}");
                host.quit();
            }
        }
    }

    fn key(&mut self, host: &mut Host<'_>, s: SurfaceId, k: &KeyPress) -> bool {
        host.ui(s).is_some_and(|ui| self.app.key(ui, k))
    }

    fn event(&mut self, host: &mut Host<'_>, s: SurfaceId, e: Event) {
        if let Some(ui) = host.ui(s) {
            self.app.event(ui, e);
        }
    }

    fn message(&mut self, host: &mut Host<'_>, m: Message) {
        if let Some(id) = self.surface
            && let Some(ui) = host.ui(id)
        {
            self.app.message(ui, m);
        }
    }

    fn surface_closed(&mut self, host: &mut Host<'_>, _: SurfaceId) {
        // The only surface is gone; nothing more can be shown.
        host.quit();
    }
}

/// The application side of the loop for a single window (see [`run`]).
pub trait App {
    /// Called once before `start`: bind extra protocols on rot-ui's
    /// connection (see [`Wire`]).
    fn wire(&mut self, _wire: &mut Wire<'_>, _waker: &Waker) {}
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
    /// Distances from the other edges (with the matching anchors).
    pub margin_right: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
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
    /// A top-level surface of the app (window or layer surface).
    Surface(Box<WindowSpec>),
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
    parent: WinId,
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
            // A zero destination is a protocol error; (-1, -1) unsets it
            // until the surface has a real size.
            if w > 0 && h > 0 {
                vp.set_destination(w as i32, h as i32);
            } else {
                vp.set_destination(-1, -1);
            }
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

/// The loop's Wayland state. Opaque: apps implement
/// `sctk::dispatch2::Dispatch2<Proxy, WlState>` for the user data of the
/// protocol objects they bind through [`Wire`], and reach their own state
/// from those handlers with [`State::extra`].
pub struct State {
    globals: GlobalList,
    /// The app's state for protocols it bound itself ([`Wire::set_extra`]).
    extra: Option<Rc<dyn Any>>,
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
    app_id: String,
    layer_shell: Option<LayerShell>,
    reg: Registry,
    qh: QueueHandle<State>,
    app: Option<Box<dyn MultiApp>>,
    /// `MultiApp::start` ran: output changes are reported.
    started: bool,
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
    clipboard: ClipData,
    psm: Option<PrimarySelectionManagerState>,
    primary_device: Option<PrimarySelectionDevice>,
    primary_source: Option<PrimarySelectionSource>,
    primary: ClipData,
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

/// Open one surface and run until [`Ui::quit`] or the compositor closes it:
/// the single-window convenience over [`run_multi`].
pub fn run(spec: WindowSpec, ui: Ui, app: impl App + 'static) -> Result<()> {
    let (title, app_id) = (spec.title.clone(), spec.app_id.clone());
    let tokens = ui.theme().tokens.clone();
    let app = Single {
        app,
        open: Some((spec, ui)),
        surface: None,
    };
    run_multi(&title, &app_id, &tokens, app)
}

/// Connect to the compositor and run `app` until [`Ui::quit`] on any of its
/// surfaces or [`Host::quit`]. The app opens its surfaces itself (from
/// `start` and from output events). `title` names the application for
/// accessibility, `app_id` is the id of its dialogs; `tokens` are the theme
/// the app currently uses (changes of `rot.toml` are reported against it).
pub fn run_multi(
    title: &str,
    app_id: &str,
    tokens: &crate::Tokens,
    app: impl MultiApp + 'static,
) -> Result<()> {
    #[cfg(not(feature = "accessibility"))]
    let _ = title;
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
        Ok(w) => Some((w, ThemeWatch::new(tokens))),
        Err(e) => {
            eprintln!("rot-ui: not watching rot.toml for changes: {e}");
            None
        }
    };
    let mut state = State {
        registry: RegistryState::new(&globals),
        extra: None,
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        pool,
        wins: Vec::new(),
        next_win: 1,
        xdg: XdgShell::bind(&globals, &qh).ok(),
        frac_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        viewporter: globals.bind(&qh, 1..=1, Proto).ok(),
        app_id: app_id.to_string(),
        layer_shell: LayerShell::bind(&globals, &qh).ok(),
        reg: Registry::default(),
        qh: qh.clone(),
        app: Some(Box::new(app)),
        started: false,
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
        clipboard: ClipData::new(),
        psm: PrimarySelectionManagerState::bind(&globals, &qh).ok(),
        primary_device: None,
        primary_source: None,
        primary: ClipData::new(),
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
        globals,
    };
    // Output sizes are needed to place a layer surface.
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;

    #[cfg(feature = "accessibility")]
    {
        let (tx, rx) = sctk::reexports::calloop::channel::channel::<crate::a11y::Msg>();
        state.a11y = Some(crate::a11y::A11y::new(tx, title));
        event_loop
            .handle()
            .insert_source(rx, |ev, _, st: &mut State| {
                let sctk::reexports::calloop::channel::Event::Msg(m) = ev else {
                    return;
                };
                match m {
                    crate::a11y::Msg::Activate => {
                        if let Some(i) = st.main_idx() {
                            st.wins[i].ui.take_access_dirty();
                            if let Some(a) = &mut st.a11y {
                                a.update(&mut st.wins[i].ui);
                            }
                        }
                    }
                    crate::a11y::Msg::Action(r) => {
                        if let Some(i) = st.main_idx() {
                            crate::a11y::A11y::action(&mut st.wins[i].ui, &r);
                        }
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("accessibility channel: {e}"))?;
    }

    let waker = crate::waker::attach(&event_loop.handle(), |st: &mut State, m| {
        st.with_app(|app, h| app.message(h, m));
    })
    .map_err(|e| anyhow::anyhow!(e))?;
    state.with_app(|app, h| app.start(h, waker));
    // Outputs known before the app existed are announced now.
    state.started = true;
    for info in state.reg.outputs().to_vec() {
        state.with_app(|app, h| app.output(h, OutputEvent::Added(info)));
    }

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

    /// Run `f` with the app (taken out of the state for the call) and a
    /// host over this state.
    fn with_app<R>(&mut self, f: impl FnOnce(&mut dyn MultiApp, &mut Host<'_>) -> R) -> Option<R> {
        let mut app = self.app.take()?;
        let r = f(app.as_mut(), &mut Host { st: self });
        self.app = Some(app);
        Some(r)
    }

    /// First top-level surface (the one accessibility exports).
    fn main_idx(&self) -> Option<usize> {
        self.wins
            .iter()
            .position(|w| matches!(w.kind, Kind::Surface(_)))
    }

    fn wl_output(&self, id: OutputId) -> Option<wl_output::WlOutput> {
        self.output_state.outputs().find(|o| output_id(o) == id)
    }

    fn output_info(&self, o: &wl_output::WlOutput) -> Option<OutputInfo> {
        let i = self.output_state.info(o)?;
        Some(OutputInfo {
            id: output_id(o),
            name: i.name,
            description: i.description,
            scale: i.scale_factor,
            logical_size: i.logical_size,
        })
    }

    fn open_surface(
        &mut self,
        spec: WindowSpec,
        output: Option<OutputId>,
        ui: Ui,
    ) -> Result<SurfaceId> {
        let qh = self.qh.clone();
        let wl = self.compositor.create_surface(&qh);
        let id = self.alloc_id();
        let (fractional, viewport) = self.scale_objects(&wl, id, &qh);
        let mut logical = (0, 0);
        let surf = match &spec.kind {
            SurfaceKind::Toplevel { width, height } => {
                let xdg = self.xdg.as_ref().context("xdg_wm_base missing")?;
                let w = xdg.create_window(wl, WindowDecorations::RequestServer, &qh);
                w.set_title(spec.title.clone());
                w.set_app_id(spec.app_id.clone());
                w.set_min_size(Some((160, 80)));
                logical = (*width, *height);
                w.commit();
                Surf::Window(w)
            }
            SurfaceKind::Layer(ls) => {
                let shell = self
                    .layer_shell
                    .as_ref()
                    .context("the compositor does not offer wlr-layer-shell")?;
                let out = output.and_then(|o| self.wl_output(o));
                let l = shell.create_layer_surface(
                    &qh,
                    wl,
                    ls.layer,
                    Some(ls.namespace.clone()),
                    out.as_ref(),
                );
                apply_layer(&l, ls);
                Surf::Layer(l)
            }
        };
        let is_layer = matches!(surf, Surf::Layer(_));
        self.wins.push(Win {
            id,
            kind: Kind::Surface(Box::new(spec)),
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
        let sid = SurfaceId::new(id);
        self.reg.add_surface(sid, output);
        if is_layer {
            let out = self.output_size(output.and_then(|o| self.wl_output(o)).as_ref());
            self.place_layer(self.wins.len() - 1, out);
        }
        Ok(sid)
    }

    fn close_surface(&mut self, id: SurfaceId) {
        if self.reg.contains(id) {
            self.remove_tree(id.raw());
        }
    }

    fn set_layer(&mut self, id: SurfaceId, spec: LayerSpec) {
        let Some(i) = self.idx(id.raw()) else { return };
        let Kind::Surface(w) = &mut self.wins[i].kind else {
            return;
        };
        let SurfaceKind::Layer(ls) = &mut w.kind else {
            return;
        };
        *ls = spec.clone();
        if let Surf::Layer(l) = &self.wins[i].surf {
            apply_layer(l, &spec);
        }
        let o = self.reg.output_of(id).and_then(|o| self.wl_output(o));
        let out = self.output_size(o.as_ref());
        let before = self.wins[i].logical;
        self.place_layer(i, out);
        if self.wins[i].logical != before {
            self.wins[i].apply_size();
        }
    }

    /// Tell the app that top-level surface `i` has a new scale.
    fn scale_notify(&mut self, i: usize) {
        if matches!(self.wins[i].kind, Kind::Surface(_)) {
            let (id, scale) = (SurfaceId::new(self.wins[i].id), self.wins[i].scale());
            self.with_app(|app, h| app.scale_changed(h, id, scale));
        }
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

    /// Size and place layer surface `i` for an output, then commit.
    fn place_layer(&mut self, i: usize, out: (i32, i32)) {
        let Kind::Surface(spec) = &self.wins[i].kind else {
            return;
        };
        let SurfaceKind::Layer(ls) = &spec.kind else {
            return;
        };
        let ls = ls.clone();
        let Surf::Layer(l) = &self.wins[i].surf else {
            return;
        };
        let l = l.clone();
        let w = ls.width.resolve(out.0);
        let h = match ls.height {
            Extent::Content { max } => {
                let (_, ph) = self.wins[i].ui.preferred_size(Some(w as f32));
                (ph.ceil() as u32).min(max).max(1)
            }
            e => e.resolve(out.1),
        };
        let top = ls.margin_top.resolve(out.1) as i32;
        l.set_size(w, h);
        l.set_margin(top, ls.margin_right, ls.margin_bottom, ls.margin_left);
        // 0 means "as the anchors say": the configure event has the size.
        if w > 0 {
            self.wins[i].logical.0 = w;
        }
        if h > 0 {
            self.wins[i].logical.1 = h;
        }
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
        if self
            .wins
            .iter()
            .any(|w| matches!(w.kind, Kind::Surface(_)) && w.ui.should_quit())
        {
            self.exit = true;
            return;
        }
        self.update_tooltip();
        self.update_cursor();
        self.update_ime();
        self.draw_all(qh);
        #[cfg(feature = "accessibility")]
        if let Some(i) = self.main_idx()
            && self.wins[i].ui.take_access_dirty()
            && let Some(a) = &mut self.a11y
        {
            a.update(&mut self.wins[i].ui);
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
                    SurfaceRequest::ClosePopupsOf(owner) => self.close_popups_of(id, owner),
                    SurfaceRequest::PopupResult(r) => self.finish_popup(id, r),
                    SurfaceRequest::OpenDialog { id: did, spec } => {
                        self.open_dialog(qh, id, did, *spec);
                    }
                    SurfaceRequest::CloseDialog(did) => self.close_dialog_of(id, did),
                    SurfaceRequest::UpdateDialog { id: did, update } => {
                        if let Some(w) = self.dialog_win(id, did) {
                            update(&mut self.wins[w].ui);
                        }
                    }
                }
            }
        }
        progressed
    }

    /// Close dialog `did` opened from window `from` (or from a window of
    /// the same top-level surface). No event: the app asked for it.
    fn close_dialog_of(&mut self, from: WinId, did: DialogId) {
        if let Some(i) = self.dialog_win(from, did) {
            let id = self.wins[i].id;
            self.remove_tree(id);
        }
    }

    /// Index of the window of dialog `did` that a window of the same
    /// top-level surface as `from` opened.
    fn dialog_win(&self, from: WinId, did: DialogId) -> Option<usize> {
        let root = self.root_of(from);
        self.wins.iter().position(
            |w| matches!(&w.kind, Kind::Dialog(d) if d.id == did && self.root_of(d.parent) == root),
        )
    }

    /// The top-level surface a popup or dialog window belongs to.
    fn root_of(&self, mut id: WinId) -> WinId {
        while let Some(i) = self.idx(id) {
            match &self.wins[i].kind {
                Kind::Popup(p) => id = p.parent,
                Kind::Dialog(d) => id = d.parent,
                Kind::Surface(_) => break,
            }
        }
        id
    }

    /// One event of a window's Ui: the app's (surface), the popup content's
    /// or the dialog's.
    fn on_event(&mut self, id: WinId, e: Event) {
        let Some(i) = self.idx(id) else { return };
        let w = &mut self.wins[i];
        match &mut w.kind {
            Kind::Surface(_) => {
                self.with_app(|app, h| app.event(h, SurfaceId::new(id), e));
            }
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
            Kind::Dialog(d) => match d.state.event(&w.ui, e) {
                Some(DialogOut::Close(r)) => {
                    let (did, parent) = (d.id, d.parent);
                    self.remove_tree(id);
                    let to = SurfaceId::new(self.root_of(parent));
                    self.with_app(|app, h| app.event(h, to, Event::DialogClosed(did, r)));
                }
                Some(DialogOut::Forward(ev)) => {
                    let (did, parent) = (d.id, d.parent);
                    let to = SurfaceId::new(self.root_of(parent));
                    self.with_app(|app, h| app.event(h, to, Event::Dialog(did, Box::new(ev))));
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

    /// The widget `owner` of window `parent` is gone: close its popups.
    fn close_popups_of(&mut self, parent: WinId, owner: WidgetId) {
        let kids: Vec<WinId> = self
            .wins
            .iter()
            .filter(|w| matches!(&w.kind, Kind::Popup(p) if p.parent == parent && p.owner == owner))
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
        // Creation order, so children come after their parents.
        for w in &self.wins {
            let parent = match &w.kind {
                Kind::Popup(p) => Some(p.parent),
                Kind::Dialog(d) => Some(d.parent),
                Kind::Surface(_) => None,
            };
            if let Some(p) = parent
                && tree.contains(&p)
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
        let w = self.wins.remove(i);
        self.reg.remove_surface(SurfaceId::new(w.id));
        if self.tip.as_ref().is_some_and(|t| t.win == w.id) {
            self.hide_tooltip();
        }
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

    /// A dialog of window `from`.
    fn open_dialog(
        &mut self,
        qh: &QueueHandle<State>,
        from: WinId,
        did: DialogId,
        spec: DialogSpec,
    ) {
        let Some(fi) = self.idx(from) else { return };
        if self.xdg.is_none() {
            eprintln!("rot-ui: dialogs need xdg_wm_base, which the compositor does not offer");
            let to = SurfaceId::new(self.root_of(from));
            self.with_app(|app, h| {
                app.event(
                    h,
                    to,
                    Event::DialogClosed(did, crate::dialog::DialogResult::new(None)),
                )
            });
            return;
        }
        let id = self.alloc_id();
        let (title, width, modal) = (spec.title.clone(), spec.width, spec.modal);
        let scale = self.wins[fi].scale();
        let (int_scale, frac_scale) = (self.wins[fi].int_scale, self.wins[fi].frac_scale);
        let text = self.text_pool.pop().unwrap_or_default();
        let mut ui = self.wins[fi].ui.new_like(text);
        let state = DialogState::build(spec, &mut ui);
        let (_, ph) = ui.preferred_size(Some(width));
        let (w, h) = (width.ceil() as u32, ph.ceil().max(1.0) as u32);
        ui.resize(w as f32, h as f32, scale);

        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, id, qh);
        let Some(xdg) = self.xdg.as_ref() else { return };
        let parent = match &self.wins[fi].surf {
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
                    d.xdg_toplevel().set_app_id(self.app_id.clone());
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
                    win.set_app_id(self.app_id.clone());
                    win.set_parent(Some(p));
                    win.set_min_size(Some((w, h)));
                    win.commit();
                    Surf::Window(win)
                }
            },
            None => {
                let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
                win.set_title(title);
                win.set_app_id(self.app_id.clone());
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
                parent: from,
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
            Some((win, widget, ref text, _))
                if self
                    .tip
                    .as_ref()
                    .is_some_and(|t| t.win == win && t.widget == widget && t.text == *text) => {}
            Some((win, widget, text, anchor)) => {
                self.hide_tooltip();
                let ms = self
                    .idx(win)
                    .map_or(500, |i| tooltip_delay_ms(&self.wins[i].ui.theme().tokens));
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
                    .filter(|w| matches!(&w.kind, Kind::Popup(_)))
                    .map(|w| w.id)
                    .collect();
                for p in popups {
                    if self.idx(p).is_some() {
                        self.remove_tree(p);
                    }
                }
                if let Some(m) = self.main_idx() {
                    self.wins[m].ui.set_tokens(&t);
                    let theme = self.wins[m].ui.theme().clone();
                    for (i, w) in self.wins.iter_mut().enumerate() {
                        if i != m {
                            w.ui.adopt_theme(&theme);
                        }
                    }
                }
                self.with_app(|app, h| app.theme_changed(h, &t));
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
        if w == 0 || h == 0 {
            // Nothing to show (e.g. an empty notification overlay): never
            // attach a zero-sized buffer.
            return;
        }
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
            Request::SetClipboard(d) => {
                let (Some(ddm), Some(dev)) = (&self.ddm, &self.data_device) else {
                    return;
                };
                let src = ddm.create_copy_paste_source(qh, d.mimes());
                src.set_selection(dev, self.serial);
                self.copy_source = Some(src);
                self.clipboard = d;
            }
            Request::SetPrimary(d) => {
                let (Some(psm), Some(dev)) = (&self.psm, &self.primary_device) else {
                    return;
                };
                let src = psm.create_selection_source(qh, d.mimes());
                src.set_selection(dev, self.serial);
                self.primary_source = Some(src);
                self.primary = d;
            }
            Request::Paste { target, primary } => {
                self.paste(id, target, primary, crate::clipboard::text_mimes(), true);
            }
            Request::PasteAs {
                target,
                primary,
                mimes,
            } => self.paste(id, target, primary, mimes, false),
        }
    }

    /// Read the best of `wanted` from the selection and deliver it to
    /// `target`: as text (`as_text`) or as typed data. The pipe is read as
    /// it becomes readable, so a slow source never blocks the UI.
    fn paste(
        &mut self,
        id: WinId,
        target: WidgetId,
        primary: bool,
        wanted: Vec<String>,
        as_text: bool,
    ) {
        // Our own selection: no pipe round trip (and no deadlock).
        let own = if primary {
            self.primary_source.is_some().then_some(&self.primary)
        } else {
            self.copy_source.is_some().then_some(&self.clipboard)
        };
        if let Some(own) = own {
            let offered: Vec<String> = own.mimes().map(str::to_string).collect();
            if let Some(m) = pick_mime(&wanted, &offered)
                && let Some(data) = own.produce(m)
            {
                let m = m.to_string();
                self.pasted(id, target, m, data, as_text);
            }
            return;
        }
        let pick = |offered: &[String]| pick_mime(&wanted, offered).map(str::to_string);
        let got = if primary {
            self.primary_device
                .as_ref()
                .and_then(|d| d.data().selection_offer())
                .and_then(|o| {
                    let m = o.with_mime_types(pick)?;
                    o.receive(m.clone()).ok().map(|p| (m, p))
                })
        } else {
            self.data_device
                .as_ref()
                .and_then(|d| d.data().selection_offer())
                .and_then(|o| {
                    let m = o.with_mime_types(pick)?;
                    o.receive(m.clone()).ok().map(|p| (m, p))
                })
        };
        let Some((mime, pipe)) = got else { return };
        let mut buf = Vec::new();
        let mut over = false;
        let res = self
            .handle
            .insert_source(pipe, move |_, file, st: &mut State| {
                let mut chunk = [0u8; 16384];
                let f: &std::fs::File = file;
                match (&*f).read(&mut chunk) {
                    Ok(0) | Err(_) => {
                        if over {
                            st.paste_too_large(id, target);
                        } else {
                            st.pasted(id, target, mime.clone(), std::mem::take(&mut buf), as_text);
                        }
                        PostAction::Remove
                    }
                    Ok(n) => {
                        // Bounded: 64 MiB is plenty for a file list or text;
                        // more is an error, never a truncated delivery.
                        paste_accumulate(&mut buf, &mut over, &chunk[..n]);
                        PostAction::Continue
                    }
                }
            });
        if let Err(e) = res {
            eprintln!("rot-ui: reading the clipboard: {e}");
        }
    }

    fn paste_too_large(&mut self, id: WinId, target: WidgetId) {
        eprintln!("rot-ui: the clipboard content is larger than 64 MiB; paste refused");
        let Some(i) = self.idx(id) else { return };
        self.wins[i]
            .ui
            .paste_failed(target, PASTE_TOO_LARGE.to_string());
    }

    fn pasted(&mut self, id: WinId, target: WidgetId, mime: String, data: Vec<u8>, as_text: bool) {
        let Some(i) = self.idx(id) else { return };
        if as_text {
            self.wins[i]
                .ui
                .paste(target, String::from_utf8_lossy(&data).into_owned());
        } else {
            self.wins[i].ui.paste_data(target, mime, data);
        }
    }

    /// Window that gets keys: the topmost grabbing popup, else the one with
    /// keyboard focus, else the main window.
    fn key_target(&self) -> Option<usize> {
        self.wins
            .iter()
            .rposition(|w| matches!(&w.kind, Kind::Popup(p) if p.grab))
            .or_else(|| self.kbd_focus.and_then(|id| self.idx(id)))
            .or_else(|| self.main_idx())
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
                CursorShape::ResizeCol => Shape::ColResize,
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
        let st = self
            .key_target()
            .and_then(|t| self.wins.get(t))
            .and_then(|w| w.ui.ime());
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
        let Some(i) = self.key_target() else { return };
        let id = self.wins[i].id;
        let modal = self.modal_open();
        let w = &mut self.wins[i];
        match &mut w.kind {
            Kind::Surface(_) => {
                // A modal dialog owns the keyboard.
                if modal {
                    return;
                }
                let sid = SurfaceId::new(id);
                let used = self
                    .with_app(|app, h| app.key(h, sid, &kp))
                    .unwrap_or(false);
                if !used && let Some(i) = self.idx(id) {
                    self.wins[i].ui.key(kp);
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
        self.scale_notify(i);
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
        if let Some(i) = self.win_at(surface)
            && matches!(self.wins[i].surf, Surf::Layer(_))
            && matches!(self.wins[i].kind, Kind::Surface(_))
        {
            let out = self.output_size(Some(output));
            let before = self.wins[i].logical;
            self.place_layer(i, out);
            if self.wins[i].logical != before {
                self.wins[i].apply_size();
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
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        self.output_changed(&o);
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        self.output_changed(&o);
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, o: wl_output::WlOutput) {
        let id = output_id(&o);
        self.reg.remove_output(id);
        if self.started {
            self.with_app(|app, h| app.output(h, OutputEvent::Removed(id)));
        }
    }
}

impl State {
    /// An output appeared or its properties changed.
    fn output_changed(&mut self, o: &wl_output::WlOutput) {
        let Some(info) = self.output_info(o) else {
            return;
        };
        let new = self.reg.upsert_output(info.clone());
        if self.started {
            let ev = if new {
                OutputEvent::Added(info)
            } else {
                OutputEvent::Changed(info)
            };
            self.with_app(|app, h| app.output(h, ev));
        }
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor took the surface away (its output went).
        let Some(i) = self.win_at(layer.wl_surface()) else {
            return;
        };
        let id = self.wins[i].id;
        self.remove_tree(id);
        self.with_app(|app, h| app.surface_closed(h, SurfaceId::new(id)));
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(i) = self.win_at(layer.wl_surface()) else {
            return;
        };
        let w = &mut self.wins[i];
        let (nw, nh) = c.new_size;
        if nw > 0 {
            w.logical.0 = nw;
        }
        if nh > 0 {
            w.logical.1 = nh;
        }
        w.configured = true;
        w.apply_size();
        self.draw_win(i, qh);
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
        w.ui.set_visible(
            !c.state
                .contains(sctk::reexports::csd_frame::WindowState::SUSPENDED),
        );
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
        if let Some(i) = self.win_at(surface) {
            if self.kbd_focus == Some(self.wins[i].id) {
                self.kbd_focus = None;
            }
            self.wins[i].ui.set_window_focused(false);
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
            let id = self.wins[i].id;
            // A modal dialog blocks the window under it.
            let blocked = matches!(self.wins[i].kind, Kind::Surface(_)) && self.modal_open();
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

/// Produce `mime` and write it to the reader on a worker thread: the
/// producer may be slow and the reader may not read until it is ready.
fn send(data: &ClipData, mime: &str, mut pipe: WritePipe) {
    let Some(f) = data.producer(mime) else { return };
    std::thread::spawn(move || {
        // A broken pipe (reader gone) is not an error for us.
        let _ = pipe.write_all(&f());
    });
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
        mime: String,
        fd: WritePipe,
    ) {
        send(&self.clipboard, &mime, fd);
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
        mime: String,
        fd: WritePipe,
    ) {
        send(&self.primary, &mime, fd);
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
                let Some(wi) = st.key_target() else { return };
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

fn output_id(o: &wl_output::WlOutput) -> OutputId {
    OutputId::new(o.id().protocol_id())
}

/// Everything of a layer spec the compositor is told besides size and
/// margins.
fn apply_layer(l: &LayerSurface, ls: &LayerSpec) {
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
    l.set_layer(ls.layer);
    l.set_keyboard_interactivity(match ls.keyboard {
        KeyboardMode::None => KeyboardInteractivity::None,
        KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
        KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
    });
    l.set_exclusive_zone(ls.exclusive_zone);
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn oversized_paste_is_an_error_not_a_truncation() {
        let mut buf = Vec::new();
        let mut over = false;
        let chunk = vec![1u8; 1 << 20];
        for _ in 0..64 {
            paste_accumulate(&mut buf, &mut over, &chunk);
        }
        assert!(!over);
        assert_eq!(buf.len(), PASTE_LIMIT);
        paste_accumulate(&mut buf, &mut over, &[1]);
        assert!(over && buf.is_empty());
        paste_accumulate(&mut buf, &mut over, &[1]);
        assert!(over && buf.is_empty());
    }
}
