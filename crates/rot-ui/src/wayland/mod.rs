//! Platform layer: every Wayland surface of the app driven by one calloop
//! loop.
//!
//! - xdg-toplevel (server-side decorations requested; Rot's compositor is
//!   chromeless) or wlr layer-shell surface, chosen by [`WindowSpec`];
//! - wl_shm buffers from a per-window SCTK `SlotPool` (sized for that
//!   window, recreated smaller when it needs under a quarter of it and no
//!   buffer is on screen): a buffer is reused once the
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
//! The loop blocks in `epoll` between events. Its only timer is [`sched`]'s
//! one deadline timer for the earliest `Ui` timer (tooltip delays, widget
//! timers); animation runs on frame callbacks, which are requested only
//! while a widget asked for a frame; with neither, the process sleeps. After
//! a batch of events, app events and requests settle for at
//! most 8 rounds; anything still pending continues from an idle callback.

use std::any::Any;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sctk::compositor::CompositorState;
use sctk::data_device_manager::DataDeviceManagerState;
use sctk::data_device_manager::data_device::DataDevice;
use sctk::data_device_manager::data_source::CopyPasteSource;
use sctk::output::OutputState;
use sctk::primary_selection::PrimarySelectionManagerState;
use sctk::primary_selection::device::PrimarySelectionDevice;
use sctk::primary_selection::selection::PrimarySelectionSource;
use sctk::reexports::calloop::generic::Generic;
use sctk::reexports::calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::reexports::client::globals::{GlobalList, registry_queue_init};
use sctk::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1;
use sctk::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::WpFractionalScaleV1,
};
use sctk::reexports::protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use sctk::reexports::protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::ZwpTextInputV3,
};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::SeatState;
use sctk::seat::keyboard::Modifiers;
use sctk::seat::pointer::cursor_shape::CursorShapeManager;
use sctk::shell::wlr_layer::LayerShell;
use sctk::shell::xdg::XdgShell;
use sctk::shm::Shm;
use smithay_client_toolkit as sctk;

use crate::clipboard::ClipData;
use crate::dialog::DialogOut;
use crate::popup::PopupResult;
use crate::surfaces::{OutputEvent, OutputId, OutputInfo, Registry, SurfaceId};
use crate::ui::Ui;
use crate::watch::{Reload, ThemeWatch, Watcher, appearance_dirs};
use crate::widget::{CursorShape, Event, SurfaceRequest};

use self::app::Single;
use self::ime::ImePending;
use self::protocols::{Proto, ScaleData};
use self::sched::{Armed, TimerArm};
use self::surface::output_id;
use self::win::{Kind, Win, WinId};

/// Rounds of event/request settling per dispatch before the rest is left
/// to an idle callback.
const PUMP_ROUNDS: usize = 8;

mod app;
mod data;
mod dialogs;
mod ime;
mod popups;
mod protocols;
mod sched;
mod seat;
mod spec;
mod surface;
mod video;
mod win;

pub use app::{App, Host, MultiApp, Wire};
pub use spec::{Anchor, Extent, KeyboardMode, LayerSpec, SurfaceKind, WindowSpec};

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
    wins: Vec<Win>,
    next_win: WinId,
    xdg: Option<XdgShell>,
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    subcompositor: Option<sctk::subcompositor::SubcompositorState>,
    /// Native surfaces of video widgets.
    videos: Vec<video::VideoSub>,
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
    /// The one deadline timer (see [`sched`]).
    timer: TimerArm,
    /// `zwp_idle_inhibit_manager_v1`, when offered, and the inhibitors held
    /// (window id, inhibitor); `idle_logged`: the "not offered" line was
    /// printed.
    idle_mgr: Option<ZwpIdleInhibitManagerV1>,
    inhibitors: Vec<(WinId, ZwpIdleInhibitorV1)>,
    idle_logged: bool,
    /// A drag over one of our surfaces.
    drag: Option<data::Drag>,
    watch: Option<(Watcher, ThemeWatch)>,
    #[cfg(feature = "accessibility")]
    a11y: Option<crate::a11y::A11y>,
    /// An idle callback continues pumping (see `schedule_pump`).
    idle_pump: bool,
    exit: bool,
    /// Timestamp of the input event the next commit answers (ms,
    /// compositor clock), for the input-to-commit budget.
    input_ms: Option<u32>,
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
    let subcompositor = video::bind(&compositor, &globals, &qh);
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
        wins: Vec::new(),
        next_win: 1,
        xdg: XdgShell::bind(&globals, &qh).ok(),
        frac_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        viewporter: globals.bind(&qh, 1..=1, Proto).ok(),
        subcompositor,
        videos: Vec::new(),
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
        timer: TimerArm::default(),
        idle_mgr: globals.bind(&qh, 1..=1, Proto).ok(),
        inhibitors: Vec::new(),
        idle_logged: false,
        drag: None,
        watch,
        #[cfg(feature = "accessibility")]
        a11y: None,
        idle_pump: false,
        exit: false,
        input_ms: None,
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
                        if let Some(i) = st.main_idx()
                            && let Some(w) = st.wins.get_mut(i)
                            && let Some(a) = &mut st.a11y
                        {
                            a.activate(&mut w.ui);
                        }
                    }
                    crate::a11y::Msg::Action(r) => {
                        if let Some(w) = st.main_idx().and_then(|i| st.wins.get_mut(i)) {
                            crate::a11y::A11y::action(&mut w.ui, &r);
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

    // The image loader thread wakes this loop when an icon is ready; the
    // loop then runs `after_dispatch`, whose layout notices the arrival and
    // damages the widgets that waited for it.
    let (wake_tx, wake_rx) = sctk::reexports::calloop::channel::channel::<()>();
    event_loop
        .handle()
        .insert_source(wake_rx, |_, _, _: &mut State| {})
        .map_err(|e| anyhow::anyhow!("image loader channel: {e}"))?;
    crate::env::set_wake(move || {
        // The loop is gone at shutdown; nothing to wake then.
        let _ = wake_tx.send(());
    });

    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("adding the Wayland source: {e}"))?;
    while !state.exit {
        // Pending idle work (see `schedule_pump`) must not wait for an event.
        let timeout = state.armed_sources().idle.then_some(Duration::ZERO);
        event_loop
            .dispatch(timeout, &mut state)
            .context("event loop")?;
        rot_base::stats::count(rot_base::stats::Stat::Wakeups);
        state.after_dispatch(&qh);
        // Flush requests made outside Wayland callbacks.
        conn.flush().context("flushing to the compositor")?;
    }
    crate::report::summary();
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

    /// The window at index `i` (as `idx` and `win_at` return them).
    fn win(&self, i: usize) -> Option<&Win> {
        self.wins.get(i)
    }

    fn win_mut(&mut self, i: usize) -> Option<&mut Win> {
        self.wins.get_mut(i)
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

    /// Everything that happens after a batch of events: app events,
    /// popup/dialog plumbing, platform requests, cursor, IME,
    /// accessibility, drawing.
    fn after_dispatch(&mut self, qh: &QueueHandle<State>) {
        // Events can cause requests that cause events (a chosen menu item
        // reaches the app through its owner widget): settle, bounded. What
        // is still pending after that continues from an idle callback, not
        // at the next wakeup.
        let settled = (0..PUMP_ROUNDS).any(|_| !self.pump(qh));
        if self
            .wins
            .iter()
            .any(|w| matches!(w.kind, Kind::Surface(_)) && w.ui.should_quit())
        {
            self.exit = true;
            return;
        }
        self.track_popups();
        self.update_tooltip();
        self.update_cursor();
        self.update_ime();
        self.draw_all(qh);
        self.arm_timer();
        #[cfg(feature = "accessibility")]
        if let Some(i) = self.main_idx()
            && let Some(w) = self.wins.get_mut(i)
            && let Some(a) = &mut self.a11y
        {
            a.update(&mut w.ui);
        }
        if !settled {
            self.schedule_pump();
        }
    }

    /// Continue [`Self::after_dispatch`] from an idle callback (the loop
    /// does not block while one is pending).
    fn schedule_pump(&mut self) {
        if self.idle_pump {
            return;
        }
        self.idle_pump = true;
        self.handle.insert_idle(|st: &mut State| {
            st.idle_pump = false;
            let qh = st.qh.clone();
            st.after_dispatch(&qh);
        });
    }

    /// Re-arm the one timer for the earliest deadline of any window.
    fn arm_timer(&mut self) {
        let want = self.wins.iter().filter_map(|w| w.ui.next_deadline()).min();
        self.timer.sync(&self.handle, want, State::timer_fired);
    }

    /// The deadline timer expired: every window delivers what is due.
    fn timer_fired(&mut self) {
        self.timer.fired();
        let now = std::time::Instant::now();
        for w in &mut self.wins {
            w.ui.fire_timers(now);
        }
    }

    /// What keeps the process awake right now (core plan I7).
    fn armed_sources(&self) -> Armed {
        Armed {
            timer: self.timer.is_armed(),
            frames: self.wins.iter().filter(|w| w.frame_pending).count(),
            idle: self.idle_pump,
        }
    }

    /// Hand every window's pending events, requests and surface requests
    /// on. True if anything was pending.
    fn pump(&mut self, qh: &QueueHandle<State>) -> bool {
        let mut progressed = false;
        let ids: Vec<WinId> = self.wins.iter().map(|w| w.id).collect();
        for id in ids {
            while let Some(i) = self.idx(id)
                && let Some(e) = self.win_mut(i).and_then(|w| w.ui.next_event())
            {
                progressed = true;
                self.on_event(id, e);
            }
            let Some(i) = self.idx(id) else { continue };
            let requests = self.win_mut(i).map(|w| w.ui.take_requests());
            for r in requests.into_iter().flatten() {
                progressed = true;
                self.request(qh, id, r);
            }
            let Some(i) = self.idx(id) else { continue };
            let surface_requests = self.win_mut(i).map(|w| w.ui.take_surface_requests());
            for s in surface_requests.into_iter().flatten() {
                progressed = true;
                match s {
                    SurfaceRequest::OpenPopup { owner, spec } => {
                        self.open_popup(qh, id, owner, spec);
                    }
                    SurfaceRequest::CloseChildren => self.close_children(id),
                    SurfaceRequest::CloseTooltip => self.close_tooltips(id),
                    SurfaceRequest::ClosePopupsOf(owner) => self.close_popups_of(id, owner),
                    SurfaceRequest::PopupResult(r) => self.finish_popup(id, r),
                    SurfaceRequest::OpenDialog { id: did, spec } => {
                        self.open_dialog(qh, id, did, *spec);
                    }
                    SurfaceRequest::CloseDialog(did) => self.close_dialog_of(id, did),
                    SurfaceRequest::UpdateDialog { id: did, update } => {
                        if let Some(w) = self.dialog_win(id, did).and_then(|w| self.win_mut(w)) {
                            update(&mut w.ui);
                        }
                    }
                    SurfaceRequest::SetTitle(t) => self.set_title(id, t),
                    SurfaceRequest::SetFullscreen(on) => self.set_fullscreen(id, on),
                    SurfaceRequest::InhibitIdle(on) => self.inhibit_idle(id, on),
                    SurfaceRequest::PlaceVideo { id: widget, place } => {
                        self.place_video(id, widget, place);
                    }
                    SurfaceRequest::RemoveVideo(widget) => self.remove_video(id, widget),
                }
            }
        }
        progressed
    }

    /// The top-level surface a popup or dialog window belongs to.
    fn root_of(&self, mut id: WinId) -> WinId {
        while let Some(i) = self.idx(id) {
            match self.win(i).map(|w| &w.kind) {
                Some(Kind::Popup(p)) => id = p.parent,
                Some(Kind::Dialog(d)) => id = d.parent,
                Some(Kind::Surface(_)) | None => break,
            }
        }
        id
    }

    /// One event of a window's Ui: the app's (surface), the popup content's
    /// or the dialog's.
    fn on_event(&mut self, id: WinId, e: Event) {
        let Some(w) = self.idx(id).and_then(|i| self.wins.get_mut(i)) else {
            return;
        };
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
            Kind::Dialog(d) => match d.state.event(&mut w.ui, e) {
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
        self.drop_videos_of(w.id);
        self.reg.remove_surface(SurfaceId::new(w.id));
        if self.kbd_focus == Some(w.id) {
            self.kbd_focus = None;
        }
        if self.ptr_focus == Some(w.id) {
            self.ptr_focus = None;
        }
        if let Some(p) = self.inhibitors.iter().position(|(i, _)| *i == w.id) {
            self.inhibitors.remove(p).1.destroy();
        }
        if self.drag.as_ref().is_some_and(|d| d.win == w.id) {
            self.drag = None;
        }
        let Win {
            viewport,
            fractional,
            ..
        } = w;
        if let Some(v) = viewport {
            v.destroy();
        }
        if let Some(f) = fractional {
            f.destroy();
        }
    }

    // ── theme ───────────────────────────────────────────────────────────

    /// rot.toml or a palette changed on disk.
    fn theme_changed(&mut self) {
        let Some((w, _)) = &mut self.watch else {
            return;
        };
        let changed = w.drain();
        if changed.is_empty() {
            return;
        }
        // Component files (`monitor.toml`, …) go to the app; any change may
        // be the appearance (rot.toml, palettes), and an equal result is a
        // no-op.
        for name in changed.iter().filter(|n| n.as_str() != "rot.toml") {
            self.with_app(|app, h| app.config_changed(h, name));
        }
        let Some((_, tw)) = &mut self.watch else {
            return;
        };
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
                // One shared environment: every surface restyles at its next
                // layout.
                if let Some(w) = self.main_idx().and_then(|m| self.wins.get_mut(m)) {
                    w.ui.set_tokens(&t);
                }
                self.with_app(|app, h| app.theme_changed(h, &t));
            }
            Reload::Invalid(line) => eprintln!("{line}"),
            Reload::Unchanged => {}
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

/// Fail early with a clear message when there is no compositor at all.
pub fn check_display() -> Result<()> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("WAYLAND_SOCKET").is_none()
    {
        bail!("no Wayland session: WAYLAND_DISPLAY is not set");
    }
    Ok(())
}
