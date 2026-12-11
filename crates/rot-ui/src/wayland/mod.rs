use std::any::Any;
use std::rc::Rc;
use std::time::{Duration, Instant};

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
use sctk::reexports::protocols::xdg::foreign::zv2::client::zxdg_importer_v2::ZxdgImporterV2;
use sctk::reexports::protocols::xdg::toplevel_tag::v1::client::xdg_toplevel_tag_manager_v1::XdgToplevelTagManagerV1;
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
use crate::standard::Component;
use crate::surfaces::{OutputEvent, OutputId, OutputInfo, Registry, SurfaceId};
use crate::ui::Ui;
use crate::watch::{Reload, ThemeWatch};
use crate::widget::{CursorShape, Event, SurfaceRequest};
use rot_core::config::Loaded;
use rot_core::watch::{ConfigWatcher, config_dirs};

use self::app::Single;
use self::ime::ImePending;
use self::protocols::{Proto, ScaleData};
use self::sched::{Armed, TimerArm};
use self::surface::output_id;
use self::win::{Kind, Win, WinId};

const PUMP_ROUNDS: usize = 8;

mod app;
mod data;
mod dialogs;
mod ime;
mod lock;
mod popups;
mod protocols;
mod sched;
mod seat;
mod spec;
mod surface;
mod video;
mod win;

pub use app::{App, Host, MultiApp, Wire};
pub use dialogs::foreign_handle;
pub use lock::{KeyboardState, LockEvent};
pub use spec::{Anchor, Extent, KeyboardMode, LayerSpec, SurfaceKind, WindowSize, WindowSpec};

pub struct State {
    globals: GlobalList,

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
    importer: Option<ZxdgImporterV2>,
    viewporter: Option<WpViewporter>,
    subcompositor: Option<sctk::subcompositor::SubcompositorState>,

    videos: Vec<video::VideoSub>,
    app_id: String,
    layer_shell: Option<LayerShell>,
    session_lock: Option<sctk::session_lock::SessionLock>,
    reg: Registry,
    qh: QueueHandle<State>,
    app: Option<Box<dyn MultiApp>>,

    started: bool,
    handle: LoopHandle<'static, State>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,

    kbd_focus: Option<WinId>,
    ptr_focus: Option<WinId>,
    cursor_mgr: Option<CursorShapeManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    cursor_serial: u32,
    cursor: Option<CursorShape>,
    mods: Modifiers,
    layouts: Vec<String>,
    layout_index: u32,
    keyboard_state: lock::KeyboardState,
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

    ti_entered: bool,
    ti_state: Option<(String, usize, usize, [i32; 4])>,
    ime: ImePending,

    timer: TimerArm,

    idle_mgr: Option<ZwpIdleInhibitManagerV1>,
    toplevel_tag: Option<XdgToplevelTagManagerV1>,
    inhibitors: Vec<(WinId, ZwpIdleInhibitorV1)>,
    idle_logged: bool,

    drag: Option<data::Drag>,
    drag_out: Option<data::DragOut>,
    watch: Option<(ConfigWatcher, ThemeWatch)>,
    config_tx: sctk::reexports::calloop::channel::Sender<rot_core::config::LayerTexts>,
    #[cfg(feature = "accessibility")]
    a11y: Option<crate::a11y::A11y>,

    idle_pump: bool,
    pump_ids: Vec<WinId>,
    exit: bool,

    input_at: Option<Instant>,
}

pub fn run<T, A>(
    config: crate::standard::Config<T>,
    build: impl FnOnce(&mut Ui, Loaded<T>, Component) -> (WindowSpec, A),
) -> Result<()>
where
    T: serde::de::DeserializeOwned + Default,
    A: App + 'static,
{
    let tokens = crate::theme::load_tokens_or_builtin();
    serve(&tokens, config, |loaded, component| {
        let mut ui = Ui::new(&tokens);
        let (spec, app) = build(&mut ui, loaded, component);
        (
            spec.title.clone(),
            spec.app_id.clone(),
            Single {
                app,
                open: Some((spec, ui)),
                surface: None,
            },
        )
    })
}

pub fn run_multi<T, M>(
    title: &str,
    app_id: &str,
    tokens: &crate::Tokens,
    config: crate::standard::Config<T>,
    build: impl FnOnce(Loaded<T>, Component) -> M,
) -> Result<()>
where
    T: serde::de::DeserializeOwned + Default,
    M: MultiApp + 'static,
{
    serve(tokens, config, |loaded, component| {
        (
            title.to_string(),
            app_id.to_string(),
            build(loaded, component),
        )
    })
}

fn serve<T, M>(
    tokens: &crate::Tokens,
    config: crate::standard::Config<T>,
    build: impl FnOnce(Loaded<T>, Component) -> (String, String, M),
) -> Result<()>
where
    T: serde::de::DeserializeOwned + Default,
    M: MultiApp + 'static,
{
    crate::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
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
    let watch = match ConfigWatcher::new(config_dirs()) {
        Ok(w) => Some((w, ThemeWatch::new(tokens))),
        Err(e) => {
            eprintln!("rot-ui: not watching rot.toml for changes: {e}");
            None
        }
    };
    let (config_tx, config_rx) =
        sctk::reexports::calloop::channel::channel::<rot_core::config::LayerTexts>();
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
        importer: globals.bind(&qh, 1..=1, Proto).ok(),
        viewporter: globals.bind(&qh, 1..=1, Proto).ok(),
        subcompositor,
        videos: Vec::new(),
        app_id: String::new(),
        layer_shell: LayerShell::bind(&globals, &qh).ok(),
        session_lock: None,
        reg: Registry::default(),
        qh: qh.clone(),
        app: None,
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
        layouts: Vec::new(),
        layout_index: 0,
        keyboard_state: lock::KeyboardState::default(),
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
        toplevel_tag: globals.bind(&qh, 1..=1, Proto).ok(),
        inhibitors: Vec::new(),
        idle_logged: false,
        drag: None,
        drag_out: None,
        watch,
        config_tx,
        #[cfg(feature = "accessibility")]
        a11y: None,
        idle_pump: false,
        pump_ids: Vec::new(),
        exit: false,
        input_at: None,
        globals,
    };

    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    let (loaded, component) = config.wait();
    let (title, app_id, app) = build(loaded, component);
    #[cfg(not(feature = "accessibility"))]
    let _ = title;
    state.app_id = app_id;
    state.app = Some(Box::new(app));

    #[cfg(feature = "accessibility")]
    {
        let (tx, rx) = sctk::reexports::calloop::channel::channel::<crate::a11y::Msg>();
        state.a11y = Some(crate::a11y::A11y::new(tx, &title));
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

    event_loop
        .handle()
        .insert_source(config_rx, |ev, _, st: &mut State| {
            if let sctk::reexports::calloop::channel::Event::Msg(t) = ev {
                st.with_app(|app, h| app.config_changed(h, t));
            }
        })
        .map_err(|e| anyhow::anyhow!("configuration channel: {e}"))?;

    let waker = crate::waker::attach(&event_loop.handle(), |st: &mut State, m| {
        if let Some(m) = st.offer_to_dialogs(m) {
            st.with_app(|app, h| app.message(h, m));
        }
    })
    .map_err(|e| anyhow::anyhow!(e))?;
    state.with_app(|app, h| app.start(h, waker));

    state.started = true;
    for info in state.reg.outputs().to_vec() {
        state.with_app(|app, h| app.output(h, OutputEvent::Added(info)));
    }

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

    let (wake_tx, wake_rx) = sctk::reexports::calloop::channel::channel::<()>();
    event_loop
        .handle()
        .insert_source(wake_rx, |_, _, _: &mut State| {})
        .map_err(|e| anyhow::anyhow!("image loader channel: {e}"))?;
    crate::env::set_wake(move || {
        let _ = wake_tx.send(());
    });

    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("adding the Wayland source: {e}"))?;
    while !state.exit {
        let timeout = state.armed_sources().idle.then_some(Duration::ZERO);
        event_loop
            .dispatch(timeout, &mut state)
            .context("event loop")?;
        rot_base::stats::count(rot_base::stats::Stat::Wakeups);
        state.after_dispatch(&qh);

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

    fn win(&self, i: usize) -> Option<&Win> {
        self.wins.get(i)
    }

    fn win_mut(&mut self, i: usize) -> Option<&mut Win> {
        self.wins.get_mut(i)
    }

    fn win_at(&self, s: &wl_surface::WlSurface) -> Option<usize> {
        self.wins.iter().position(|w| w.surf.wl() == s)
    }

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

    fn with_app<R>(&mut self, f: impl FnOnce(&mut dyn MultiApp, &mut Host<'_>) -> R) -> Option<R> {
        let mut app = self.app.take()?;
        let r = f(app.as_mut(), &mut Host { st: self });
        self.app = Some(app);
        Some(r)
    }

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

    fn after_dispatch(&mut self, qh: &QueueHandle<State>) {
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

    fn arm_timer(&mut self) {
        let want = self.wins.iter().filter_map(|w| w.ui.next_deadline()).min();
        self.timer.sync(&self.handle, want, State::timer_fired);
    }

    fn timer_fired(&mut self) {
        self.timer.fired();
        let now = std::time::Instant::now();
        for w in &mut self.wins {
            w.ui.fire_timers(now);
        }
    }

    fn armed_sources(&self) -> Armed {
        Armed {
            timer: self.timer.is_armed(),
            frames: self.wins.iter().filter(|w| w.frame_pending).count(),
            idle: self.idle_pump,
        }
    }

    fn pump(&mut self, qh: &QueueHandle<State>) -> bool {
        let mut progressed = false;
        let mut ids = std::mem::take(&mut self.pump_ids);
        ids.clear();
        ids.extend(self.wins.iter().map(|w| w.id));
        for &id in &ids {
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
                    SurfaceRequest::Minimize => self.minimize(id),
                    SurfaceRequest::InhibitIdle(on) => self.inhibit_idle(id, on),
                    SurfaceRequest::PlaceVideo { id: widget, place } => {
                        self.place_video(id, widget, place);
                    }
                    SurfaceRequest::RemoveVideo(widget) => self.remove_video(id, widget),
                }
            }
        }
        self.pump_ids = ids;
        progressed
    }

    fn root_of(&self, mut id: WinId) -> WinId {
        while let Some(i) = self.idx(id) {
            match self.win(i).map(|w| &w.kind) {
                Some(Kind::Popup(p)) => id = p.parent,
                Some(Kind::Dialog(d)) => match d.parent {
                    Some(p) => id = p,
                    None => break,
                },
                Some(Kind::Surface(_)) | None => break,
            }
        }
        id
    }

    fn offer_to_dialogs(&mut self, mut m: crate::waker::Message) -> Option<crate::waker::Message> {
        for w in &mut self.wins {
            if let Kind::Dialog(d) = &mut w.kind {
                m = d.state.message(&mut w.ui, m)?;
            }
        }
        Some(m)
    }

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
                    let nested = parent
                        .and_then(|p| self.idx(p))
                        .and_then(|i| self.win(i))
                        .is_some_and(|w| matches!(w.kind, Kind::Dialog(_)));
                    match parent {
                        Some(p) if nested => self.on_event(p, Event::DialogClosed(did, r)),
                        _ => {
                            let to = SurfaceId::new(parent.map_or(id, |p| self.root_of(p)));
                            self.with_app(|app, h| app.event(h, to, Event::DialogClosed(did, r)));
                        }
                    }
                }
                Some(DialogOut::Forward(ev)) => {
                    let (did, parent) = (d.id, d.parent);
                    let to = SurfaceId::new(parent.map_or(id, |p| self.root_of(p)));
                    self.with_app(|app, h| app.event(h, to, Event::Dialog(did, Box::new(ev))));
                }
                None => {}
            },
        }
    }

    fn remove_tree(&mut self, id: WinId) {
        let mut tree = vec![id];

        for w in &self.wins {
            let parent = match &w.kind {
                Kind::Popup(p) => Some(p.parent),
                Kind::Dialog(d) => d.parent,
                Kind::Surface(_) => None,
            };
            if let Some(p) = parent
                && tree.contains(&p)
            {
                tree.push(w.id);
            }
        }
        for &t in &tree {
            self.drop_videos_of(t);
        }

        let mut order: Vec<usize> = tree.iter().filter_map(|t| self.idx(*t)).collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for i in order {
            self.remove_win(i);
        }
    }

    fn remember_size(w: &Win) {
        if let Kind::Surface(spec) = &w.kind
            && matches!(spec.kind, SurfaceKind::Toplevel { .. })
            && w.ui.window_state() == (false, false)
            && w.logical.0 > 0
            && w.logical.1 > 0
        {
            let slug = spec::app_slug(&spec.app_id);
            let mut state = rot_core::viewstate::ViewState::load(&slug);
            if state.window != Some(w.logical) {
                state.window = Some(w.logical);
                state.save(&slug);
            }
        }
    }

    fn remove_win(&mut self, i: usize) {
        let w = self.wins.remove(i);
        Self::remember_size(&w);
        if let Kind::Popup(p) = &w.kind
            && let Some(r) = p.rect
            && let Some(parent) = self.idx(p.parent).and_then(|pi| self.win_mut(pi))
        {
            parent.ui.damage_region(crate::geom::Bounds::new(
                r.x as f32,
                r.y as f32,
                r.x1() as f32,
                r.y1() as f32,
            ));
        }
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
            kind,
            ..
        } = w;
        if let Kind::Dialog(dialogs::DialogInfo {
            imported: Some(i), ..
        }) = kind
        {
            i.destroy();
        }
        if let Some(v) = viewport {
            v.destroy();
        }
        if let Some(f) = fractional {
            f.destroy();
        }
    }

    fn theme_changed(&mut self) {
        let Some((w, _)) = &mut self.watch else {
            return;
        };
        let changed = w.drain();
        if changed.is_empty() {
            return;
        }

        if changed.iter().any(|n| n == "rot.toml") && rot_desktop::icons::reload() {
            crate::image::icons_changed();
            for w in &mut self.wins {
                w.ui.refresh_env();
            }
        }

        for component in changed
            .iter()
            .filter(|n| n.as_str() != "rot.toml")
            .filter_map(|n| n.strip_suffix(".toml"))
        {
            let (tx, component) = (self.config_tx.clone(), component.to_string());
            std::thread::spawn(move || {
                let _ = tx.send(rot_core::config::read_layers(&component));
            });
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

                if let Some(w) = self.main_idx().and_then(|m| self.wins.get_mut(m)) {
                    w.ui.set_tokens(&t);
                }
                for w in &mut self.wins {
                    w.ui.refresh_env();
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

pub fn check_display() -> Result<()> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("WAYLAND_SOCKET").is_none()
    {
        bail!("no Wayland session: WAYLAND_DISPLAY is not set");
    }
    Ok(())
}
