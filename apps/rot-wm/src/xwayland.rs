use std::borrow::Cow;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Stdio;

use rot_layout::{Rect, WindowId, WindowKind, WindowProps};
use serde_json::json;
use smithay::desktop::Window;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::compositor::CompositorHandler;
use smithay::wayland::selection::SelectionTarget;
use smithay::wayland::selection::data_device::{
    clear_data_device_selection, current_data_device_selection_userdata,
    request_data_device_client_selection, set_data_device_selection,
};
use smithay::wayland::selection::primary_selection::{
    clear_primary_selection, current_primary_selection_userdata, request_primary_client_selection,
    set_primary_selection,
};
use smithay::wayland::xwayland_keyboard_grab::XWaylandKeyboardGrabHandler;
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::{Reorder, ResizeEdge, WmWindowProperty, WmWindowType, XwmId};
use smithay::xwayland::{X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler};
use tracing::{error, info, warn};
use x11rb::rust_connection::{DefaultStream, RustConnection};

use crate::config::XFollow;
use crate::focus::KbTarget;
use crate::ipc::EventKind;
use crate::state::{Core, Rot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X11Class {
    Managed(WindowKind),
}

pub fn x11_kind(ty: Option<WmWindowType>, modal: bool, fixed_size: bool) -> X11Class {
    use WmWindowType as T;
    let kind = match ty {
        Some(T::Dialog) => WindowKind::Dialog,
        Some(T::Utility | T::Toolbar | T::Splash) => WindowKind::Utility,
        Some(
            T::Menu
            | T::DropdownMenu
            | T::PopupMenu
            | T::Tooltip
            | T::Notification
            | T::Combo
            | T::Dnd
            | T::Dock,
        ) => WindowKind::Popup,
        Some(T::Desktop) => WindowKind::Normal,
        Some(T::Normal) | None if modal || fixed_size => WindowKind::Dialog,
        Some(T::Normal) | None => WindowKind::Normal,
    };
    X11Class::Managed(kind)
}

const RETIRED_WMS: usize = 2;

const MAX_FAILED_STARTS: u32 = 3;
const MAX_RESOURCES: u32 = 64 * 1024;

pub struct XSockets {
    display: u32,
    fds: Vec<OwnedFd>,
}

impl Drop for XSockets {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{}", self.display));
        let _ = std::fs::remove_file(format!("/tmp/.X{}-lock", self.display));
    }
}

impl XSockets {
    fn bind() -> std::io::Result<XSockets> {
        let _ = std::fs::create_dir("/tmp/.X11-unix");
        for d in 0..33 {
            if !grab_lock(d) {
                continue;
            }
            match open_sockets(d) {
                Ok(fds) => return Ok(XSockets { display: d, fds }),
                Err(e) => {
                    warn!(display = d, error = %e, "X11 display sockets");
                    let _ = std::fs::remove_file(format!("/tmp/.X{d}-lock"));
                }
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "no free X11 display between :0 and :32",
        ))
    }
}

fn grab_lock(d: u32) -> bool {
    use std::io::Write;
    let path = format!("/tmp/.X{d}-lock");
    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                if writeln!(f, "{:>10}", std::process::id()).is_ok() {
                    return true;
                }
                let _ = std::fs::remove_file(&path);
                return false;
            }
            Err(_) => {
                let pid = rot_sys::fsutil::read_capped(std::path::Path::new(&path), 1 << 20)
                    .ok()
                    .and_then(|s| s.trim().parse::<i32>().ok());

                let stale = pid.is_some_and(|p| {
                    p > 0
                        && std::path::Path::new(&format!("/proc/{p}"))
                            .symlink_metadata()
                            .is_err()
                });
                if !stale || std::fs::remove_file(&path).is_err() {
                    return false;
                }
            }
        }
    }
    false
}

fn open_sockets(d: u32) -> std::io::Result<Vec<OwnedFd>> {
    use smithay::reexports::rustix::net::{
        AddressFamily, SocketAddrUnix, SocketFlags, SocketType, bind, listen, socket_with,
    };
    let path = format!("/tmp/.X11-unix/X{d}");
    let _ = std::fs::remove_file(&path);
    let mut fds = Vec::with_capacity(2);
    for addr in [
        SocketAddrUnix::new(path.as_bytes())?,
        SocketAddrUnix::new_abstract_name(path.as_bytes())?,
    ] {
        let fd = socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )?;
        bind(&fd, &addr)?;
        listen(&fd, 64)?;
        fds.push(fd);
    }
    Ok(fds)
}

pub fn start(rot: &mut Rot) {
    if !rot.c.config.raw.xwayland.enable || rot.c.xsockets.is_some() {
        rot.xwayland_settled();
        return;
    }
    match XSockets::bind() {
        Ok(s) => {
            info!(
                display = s.display,
                "X11 display bound; XWayland starts with the first X11 client"
            );
            rot.c.x_display = Some(s.display);
            rot.c.xsockets = Some(s);
            ready_channel(rot);
            rot.update_child_env();
            listen_for_clients(rot);
        }
        Err(e) => warn!(error = %e, "no X11 display; X11 programs will not run"),
    }
    rot.xwayland_settled();
}

pub struct Initialized {
    init: RustConnection,
    wm: UnixStream,
}

fn init_socket(display: u32) -> std::io::Result<(OwnedFd, UnixStream)> {
    use smithay::reexports::rustix::net::{
        AddressFamily, SocketAddrUnix, SocketFlags, SocketType, bind, connect, listen, socket_with,
    };
    let name = format!("rot-wm-xinit-{}-{display}", std::process::id());
    let addr = SocketAddrUnix::new_abstract_name(name.as_bytes())?;
    let stream = || socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None);
    let listener = stream()?;
    bind(&listener, &addr)?;
    listen(&listener, 1)?;
    let client = stream()?;
    connect(&client, &addr)?;
    Ok((listener, UnixStream::from(client)))
}

fn listen_for_clients(rot: &mut Rot) {
    use smithay::reexports::calloop::generic::Generic;
    use smithay::reexports::calloop::{Interest, Mode, PostAction};
    let Some(s) = &rot.c.xsockets else { return };
    let mut fds = Vec::with_capacity(s.fds.len());
    for fd in &s.fds {
        match fd.try_clone() {
            Ok(f) => fds.push(f),
            Err(e) => {
                error!(error = %e, "X11 socket");
                return;
            }
        }
    }
    for fd in fds {
        let src = Generic::new(fd, Interest::READ, Mode::Level);
        let res = rot.c.handle.insert_source(src, |_, fd, rot| {
            if rot.c.xwayland_failed >= MAX_FAILED_STARTS || !rot.c.config.raw.xwayland.enable {
                while smithay::reexports::rustix::net::accept(&**fd).is_ok() {}
                return Ok(PostAction::Continue);
            }
            rot.c.handle.insert_idle(spawn);
            Ok(PostAction::Disable)
        });
        match res {
            Ok(t) => rot.c.x_listen.push(t),
            Err(e) => error!(error = %e, "X11 socket source"),
        }
    }
}

fn stop_listening(rot: &mut Rot) {
    for t in rot.c.x_listen.drain(..) {
        rot.c.handle.remove(t);
    }
}

fn spawn(rot: &mut Rot) {
    if rot.c.xwayland_running || rot.c.exiting {
        return;
    }
    stop_listening(rot);
    let Some(s) = &rot.c.xsockets else { return };

    let mut inherit = Vec::with_capacity(s.fds.len());
    for fd in &s.fds {
        match smithay::reexports::rustix::io::dup(fd) {
            Ok(d) => inherit.push(d),
            Err(e) => {
                error!(error = %e, "X11 socket");
                return;
            }
        }
    }
    let mut args = Vec::with_capacity(2 * inherit.len() + 2);
    for d in &inherit {
        args.push("-listenfd".to_string());
        args.push(d.as_raw_fd().to_string());
    }
    let mut init = match init_socket(s.display)
        .and_then(|(l, c)| Ok((smithay::reexports::rustix::io::dup(&l)?, c)))
    {
        Ok((listener, client)) => {
            args.push("-initfd".to_string());
            args.push(listener.as_raw_fd().to_string());
            inherit.push(listener);
            Some(client)
        }
        Err(e) => {
            warn!(error = %e, "X11 init socket; X11 clients may start before Xft.dpi is set");
            None
        }
    };
    let cursor = &rot.c.config.raw.input.cursor;
    let env = [
        ("XCURSOR_THEME", cursor.theme.clone()),
        ("XCURSOR_SIZE", cursor.size.to_string()),
    ];
    let spawned = XWayland::spawn(
        &rot.c.dh,
        None,
        env,
        args,
        false,
        Stdio::null(),
        Stdio::null(),
        |_| (),
    );
    drop(inherit);
    let (xwayland, client) = match spawned {
        Ok(x) => x,
        Err(e) => {
            warn!(error = %e, "XWayland could not be started (is xorg-xwayland installed?)");
            start_failed(rot);
            return;
        }
    };
    rot.c.xwayland_running = true;
    rot.c.xwayland_started = Some(std::time::Instant::now());
    info!("X11 client connected; starting XWayland");
    let res = rot
        .c
        .handle
        .insert_source(xwayland, move |event, _, rot| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number: _,
            } => {
                rot.c.x_client = Some(client.clone());
                let scale = rescale(rot);
                let cursor = rot.c.config.raw.input.cursor.size;
                match (init.take(), rot.c.x_ready.clone()) {
                    (Some(stream), Some(done)) => {
                        publish_resources(Via::Init(stream, x11_socket, done), scale, cursor);
                    }
                    _ => {
                        if let Some(d) = rot.c.x_display {
                            publish_resources(Via::Display(d), scale, cursor);
                        }
                        start_wm(rot, x11_socket);
                    }
                }
            }
            XWaylandEvent::Error => {
                warn!("XWayland exited during startup");
                rot.c.xwayland_running = false;

                rot.c.handle.insert_idle(|rot| {
                    forget_server(rot);
                    start_failed(rot);
                });
            }
        });
    match res {
        Ok(t) => rot.c.x_source = Some(t),
        Err(e) => {
            error!(error = %e, "XWayland event source");
            rot.c.xwayland_running = false;
            start_failed(rot);
        }
    }
}

fn start_wm(rot: &mut Rot, socket: UnixStream) {
    let Some(client) = rot.c.x_client.clone() else {
        return;
    };
    let dh = rot.c.dh.clone();
    match X11Wm::start_wm(rot.c.handle.clone(), &dh, socket, client) {
        Ok(mut wm) => {
            if let Some((px, size, hot)) = rot.c.cursors.default_image()
                && let Err(e) = wm.set_cursor(&px, size.into(), hot.into())
            {
                warn!(error = %e, "XWayland root cursor");
            }
            rot.c.xwm = Some(wm);
            info!(display = ?rot.c.x_display, scale = rot.c.x_scale, "XWayland ready");
        }
        Err(e) => error!(error = %e, "attaching the X11 window manager failed"),
    }
}

fn forget_server(rot: &mut Rot) {
    if let Some(t) = rot.c.x_source.take() {
        rot.c.handle.remove(t);
    }
}

fn start_failed(rot: &mut Rot) {
    rot.c.xwayland_failed += 1;
    if rot.c.xwayland_failed >= MAX_FAILED_STARTS {
        error!(
            "XWayland failed to start {MAX_FAILED_STARTS} times; X11 clients are refused until reload"
        );
    }
    listen_for_clients(rot);
}

pub fn reconfigure(rot: &mut Rot) -> Result<(), String> {
    if rot.c.config.raw.xwayland.enable {
        rot.c.xwayland_failed = 0;
        if rot.c.xsockets.is_none() {
            start(rot);
        }
        apply_scale(rot);
        return Ok(());
    }
    if rot.c.xsockets.is_none() {
        return Ok(());
    }
    if rot.c.windows.values().any(|w| w.is_x11()) {
        return Err(
            "xwayland.enable is off but X11 programs are still open; X11 support stops when the last one closes"
                .to_string(),
        );
    }
    stop(rot);
    Ok(())
}

fn ready_channel(rot: &mut Rot) {
    use smithay::reexports::calloop::channel::{Event, channel};
    if rot.c.x_ready.is_some() {
        return;
    }
    let (tx, rx) = channel::<Initialized>();
    let res = rot.c.handle.insert_source(rx, |e, _, rot| {
        if let Event::Msg(done) = e {
            rot.c.x_init = Some(done.init);
            start_wm(rot, done.wm);
        }
    });
    match res {
        Ok(_) => rot.c.x_ready = Some(tx),
        Err(e) => error!(error = %e, "X11 readiness source"),
    }
}

pub fn effective_scale(c: &Core) -> f64 {
    let x = &c.config.raw.xwayland;
    let scale = |o: &smithay::output::Output| o.current_scale().fractional_scale();
    match x.follow {
        XFollow::Fixed => x.scale.max(1.0),
        XFollow::Sharpest => c.space.outputs().map(scale).fold(1.0, f64::max),
        XFollow::Primary => c
            .space
            .outputs()
            .find(|o| {
                c.space
                    .output_geometry(o)
                    .is_some_and(|g| g.contains((0, 0)))
            })
            .or_else(|| c.space.outputs().next())
            .map_or(1.0, scale)
            .max(1.0),
    }
}

fn x_clients_open(c: &Core) -> bool {
    !c.x11_or.is_empty() || c.windows.values().any(|w| w.is_x11())
}

const SCALED: [&str; 4] = [
    "GDK_SCALE",
    "GDK_DPI_SCALE",
    "QT_SCALE_FACTOR",
    "STEAM_FORCE_DESKTOPUI_SCALING",
];

pub fn spawn_env<'a>(c: &'a Core, argv: &[String]) -> Cow<'a, [(String, String)]> {
    let Some(scale) = argv
        .first()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .and_then(|n| c.config.raw.xwayland.app_scale.get(n))
        .copied()
    else {
        return Cow::Borrowed(&c.child_env);
    };
    let whole = rot_base::round_step(scale, 1.0).max(1.0);
    let mut env: Vec<(String, String)> = c
        .child_env
        .iter()
        .filter(|(k, _)| !SCALED.contains(&k.as_str()))
        .cloned()
        .collect();
    for (k, v) in SCALED.iter().zip([whole, scale / whole, scale, scale]) {
        env.push(((*k).to_string(), v.to_string()));
    }
    Cow::Owned(env)
}

pub fn scale_changed(rot: &mut Rot) {
    apply_scale(rot);
    rot.update_child_env();
}

fn apply_scale(rot: &mut Rot) {
    let scale = effective_scale(&rot.c);
    if rot.c.x_client.is_none()
        || rot.c.x_scale == scale
        || rot.c.x_scale > 0.0 && x_clients_open(&rot.c)
    {
        return;
    }
    let scale = rescale(rot);
    if let Some(d) = rot.c.x_display {
        publish_resources(Via::Display(d), scale, rot.c.config.raw.input.cursor.size);
    }
}

fn rescale(rot: &mut Rot) -> f64 {
    let scale = effective_scale(&rot.c);
    rot.c.x_scale = scale;
    if let Some(client) = rot.c.x_client.clone() {
        rot.client_compositor_state(&client).set_client_scale(scale);
    }
    rot.c.x11_conf.clear();
    rot.apply();
    scale
}

enum Via {
    Display(u32),
    Init(
        UnixStream,
        UnixStream,
        smithay::reexports::calloop::channel::Sender<Initialized>,
    ),
}

const OURS: [&str; 2] = ["Xft.dpi", "Xcursor.size"];

fn publish_resources(via: Via, scale: f64, cursor: u32) {
    let ours = [rot_base::px(96.0, scale), rot_base::px(cursor, scale)];
    let spawned = std::thread::Builder::new()
        .name("rot-wm-xresources".into())
        .spawn(move || match via {
            Via::Display(display) => {
                let set = x11rb::connect(Some(&format!(":{display}")))
                    .map_err(|e| e.to_string())
                    .and_then(|(conn, screen)| write_resources(&conn, screen, ours));
                if let Err(e) = set {
                    warn!(error = %e, "X resources (Xft.dpi) not set");
                }
            }
            Via::Init(stream, wm, done) => {
                let conn = DefaultStream::from_unix_stream(stream)
                    .map_err(|e| e.to_string())
                    .and_then(|(s, _)| {
                        RustConnection::connect_to_stream(s, 0).map_err(|e| e.to_string())
                    });
                match conn {
                    Ok(init) => {
                        if let Err(e) = write_resources(&init, 0, ours) {
                            warn!(error = %e, "X resources (Xft.dpi) not set");
                        }
                        let _ = done.send(Initialized { init, wm });
                    }
                    Err(e) => warn!(error = %e, "X11 init connection; the X11 window manager does not start"),
                }
            }
        });
    if let Err(e) = spawned {
        warn!(error = %e, "X resources: cannot start the worker");
    }
}

fn merged(old: &[u8], ours: [i32; 2]) -> String {
    let mut text: String = String::from_utf8_lossy(old)
        .lines()
        .filter(|l| {
            let name = l.split(':').next().unwrap_or("").trim();
            !OURS.contains(&name)
        })
        .map(|l| format!("{l}\n"))
        .collect();
    for (name, v) in OURS.iter().zip(ours) {
        text.push_str(&format!("{name}:\t{v}\n"));
    }
    text
}

fn write_resources(
    conn: &impl x11rb::connection::Connection,
    screen: usize,
    ours: [i32; 2],
) -> Result<(), String> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::protocol::xproto::{AtomEnum, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|s| s.root)
        .ok_or("the X server has no screen")?;
    let old = conn
        .get_property(
            false,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            0,
            MAX_RESOURCES,
        )
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let text = merged(&old.value, ours);
    conn.change_property8(
        PropMode::REPLACE,
        root,
        AtomEnum::RESOURCE_MANAGER,
        AtomEnum::STRING,
        text.as_bytes(),
    )
    .map_err(|e| e.to_string())?
    .check()
    .map_err(|e| e.to_string())
}

pub fn settle_disabled(rot: &mut Rot) {
    if !rot.c.config.raw.xwayland.enable
        && rot.c.xwm.is_some()
        && !rot.c.windows.values().any(|w| w.is_x11())
    {
        stop(rot);
    }
}

fn stop(rot: &mut Rot) {
    stop_listening(rot);
    rot.teardown_x11();
    rot.c.xsockets = None;
    rot.c.x_display = None;
    rot.c.xwayland_failed = 0;
    rot.update_child_env();
    info!("X11 support stopped");
}

impl Rot {
    pub fn x11_window_id(&self, x: &X11Surface) -> Option<WindowId> {
        self.c
            .windows
            .iter()
            .find(|(_, w)| w.x11_surface() == Some(x))
            .map(|(id, _)| *id)
    }

    fn manage_x11(&mut self, x: X11Surface) {
        if self.x11_window_id(&x).is_some() {
            return;
        }
        let geo = x.geometry();
        let fixed = matches!((x.min_size(), x.max_size()), (Some(a), Some(b)) if a == b && a.w > 0);
        let X11Class::Managed(kind) = x11_kind(x.window_type(), x.is_modal(), fixed);
        let parent = x.is_transient_for().and_then(|t| {
            self.c
                .windows
                .iter()
                .find(|(_, w)| w.x11_surface().is_some_and(|s| s.window_id() == t))
                .map(|(id, _)| *id)
        });
        let b = 2.0 * self.c.wm.border_width();
        let pos = self.c.pointer_location();
        let floating_size =
            (kind != WindowKind::Normal || parent.is_some()) && geo.size.w > 0 && geo.size.h > 0;
        let props = WindowProps {
            app_id: x.class(),
            title: x.title(),
            tag: String::new(),
            kind,
            parent,
            size: floating_size.then(|| (f64::from(geo.size.w) + b, f64::from(geo.size.h) + b)),
            pointer: Some(rot_layout::Point { x: pos.x, y: pos.y }),
        };
        let id = self.c.wm.next_window_id();
        self.c.wm.map(id, props);
        if kind == WindowKind::Popup {
            let h = b / 2.0;
            let r = Rect::new(
                f64::from(geo.loc.x) - h,
                f64::from(geo.loc.y) - h,
                f64::from(geo.size.w) + b,
                f64::from(geo.size.h) + b,
            );
            self.c.wm.state.move_floating(id, r);
        }
        if x.is_fullscreen() {
            self.c.wm.state.set_fullscreen(id, true);
        }
        self.c.windows.insert(id, Window::new_x11_window(x));
        self.window_added(id);
    }

    fn x11_focused(&self, xwm: XwmId) -> bool {
        self.c
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| matches!(f, KbTarget::X11(x, _) if x.xwm_id() == Some(xwm)))
    }

    fn teardown_x11(&mut self) {
        if let Some(old) = self.c.xwm.take() {
            if self.c.xwm_retired.len() == RETIRED_WMS {
                self.c.xwm_retired.remove(0);
            }
            self.c.xwm_retired.push(old);
        }

        forget_server(self);
        self.c.x_init = None;
        self.c.x_client = None;
        self.c.x_scale = 0.0;
        self.c.xwayland_running = false;
        self.c.x11_or.clear();
        let ids: Vec<WindowId> = self
            .c
            .windows
            .iter()
            .filter(|(_, w)| w.is_x11())
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.unmanage(id);
        }
    }

    fn xwayland_lost(&mut self) {
        self.teardown_x11();
        if self
            .c
            .xwayland_started
            .take()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(10))
        {
            self.c.xwayland_failed += 1;
        } else {
            self.c.xwayland_failed = 0;
        }
        if self.c.exiting {
            return;
        }
        warn!("XWayland exited; the next X11 client starts it again");
        listen_for_clients(self);
    }
}

impl XWaylandShellHandler for Rot {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.c.xwayland_shell
    }

    fn surface_associated(&mut self, _xwm: XwmId, _wl: WlSurface, surface: X11Surface) {
        if self.x11_window_id(&surface).is_some() {
            self.update_focus();
        }
        self.queue_redraw_all();
    }
}

impl XWaylandKeyboardGrabHandler for Rot {
    fn keyboard_focus_for_xsurface(&self, surface: &WlSurface) -> Option<KbTarget> {
        self.c.windows.values().find_map(|w| {
            let x = w.x11_surface()?;
            (x.wl_surface().as_ref() == Some(surface))
                .then(|| KbTarget::x11(x))
                .flatten()
        })
    }
}

impl XwmHandler for Rot {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        let c = &mut self.c;
        let current = c.xwm.as_ref().is_some_and(|w| w.id() == xwm);
        let retired = c.xwm_retired.iter().position(|w| w.id() == xwm);
        match (current, retired) {
            #[allow(clippy::expect_used)]
            (false, Some(i)) => c
                .xwm_retired
                .get_mut(i)
                .expect("retired window manager vanished"),
            _ =>
            {
                #[allow(clippy::expect_used)]
                c.xwm
                    .as_mut()
                    .or(c.xwm_retired.last_mut())
                    .expect("X11 callback with no window manager ever started")
            }
        }
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}
    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(e) = window.set_mapped(true) {
            warn!(error = %e, "mapping X11 window");
            return;
        }
        self.manage_x11(window);
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if !self.c.x11_or.contains(&window) {
            self.c.x11_or.push(window);
        }
        self.queue_redraw_all();
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let len = self.c.x11_or.len();
        self.c.x11_or.retain(|w| w != &window);
        if len != self.c.x11_or.len() {
            self.queue_redraw_all();
            return;
        }
        if let Some(id) = self.x11_window_id(&window) {
            self.unmanage(id);
        }
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.c.x11_or.retain(|w| w != &window);
        if let Some(id) = self.x11_window_id(&window) {
            self.unmanage(id);
        }
        self.queue_redraw_all();
        if !x_clients_open(&self.c) {
            scale_changed(self);
        }
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let Some(id) = self.x11_window_id(&window) else {
            let mut g = window.geometry();
            if let Some(x) = x {
                g.loc.x = x;
            }
            if let Some(y) = y {
                g.loc.y = y;
            }
            if let Some(w) = w {
                g.size.w = i32::try_from(w).unwrap_or(i32::MAX);
            }
            if let Some(h) = h {
                g.size.h = i32::try_from(h).unwrap_or(i32::MAX);
            }
            let _ = window.configure(g);
            return;
        };
        let floating = self
            .c
            .wm
            .state
            .window(id)
            .is_some_and(|w| (w.floating || w.scratchpad.is_some()) && !w.fullscreen);
        let cur = self
            .c
            .wm
            .state
            .arrange()
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.rect);
        match (floating, cur) {
            (true, Some(r)) => {
                let b = self.c.wm.border_width();
                let nw = w.map_or(r.w, |w| f64::from(w) + 2.0 * b);
                let nh = h.map_or(r.h, |h| f64::from(h) + 2.0 * b);
                let nx = x.map_or(r.x, |x| f64::from(x) - b);
                let ny = y.map_or(r.y, |y| f64::from(y) - b);
                self.c.wm.state.move_floating(id, Rect::new(nx, ny, nw, nh));
                self.c.x11_conf.remove(&id);
                self.apply();
            }
            _ => {
                self.c.x11_conf.remove(&id);
                self.apply();
            }
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        if window.is_override_redirect() && self.c.x11_or.contains(&window) {
            self.queue_redraw_all();
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        let Some(id) = self.x11_window_id(&window) else {
            return;
        };
        if property == WmWindowProperty::Title {
            self.c.wm.state.set_title(id, &window.title());
            self.window_changed(id);
            let v = json!({"change": "title", "window": self.c.window_json(id)});
            self.c.broadcast(EventKind::Window, v);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            self.c.wm.state.set_fullscreen(id, true);
            self.apply();
        } else {
            let _ = window.set_fullscreen(true);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            self.c.wm.state.set_fullscreen(id, false);
            self.apply();
        } else {
            let _ = window.set_fullscreen(false);
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            self.c.wm.state.set_maximized(id, true);
            self.apply();
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            self.c.wm.state.set_maximized(id, false);
            self.apply();
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            self.c.wm.state.set_minimized(id, true);
            self.apply();
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.x11_window_id(&window) {
            crate::toplevels::activate(self, id);
        }
    }

    fn resize_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32, _edge: ResizeEdge) {
        if let Some(id) = self.x11_window_id(&window) {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            crate::input::start_x11_grab(self, id, serial, true);
        }
    }

    fn move_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32) {
        if let Some(id) = self.x11_window_id(&window) {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            crate::input::start_x11_grab(self, id, serial, false);
        }
    }

    fn allow_selection_access(&mut self, xwm: XwmId, _selection: SelectionTarget) -> bool {
        self.x11_focused(xwm)
    }

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
    ) {
        let res = match selection {
            SelectionTarget::Clipboard => {
                request_data_device_client_selection(&self.c.seat, mime_type, fd)
                    .map_err(|e| e.to_string())
            }
            SelectionTarget::Primary => {
                request_primary_client_selection(&self.c.seat, mime_type, fd)
                    .map_err(|e| e.to_string())
            }
        };
        if let Err(e) = res {
            warn!(error = %e, ?selection, "Wayland selection for X11");
        }
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        match selection {
            SelectionTarget::Clipboard => {
                set_data_device_selection(&self.c.dh, &self.c.seat, mime_types, ())
            }
            SelectionTarget::Primary => {
                set_primary_selection(&self.c.dh, &self.c.seat, mime_types, ())
            }
        }
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        match selection {
            SelectionTarget::Clipboard => {
                if current_data_device_selection_userdata(&self.c.seat).is_some() {
                    clear_data_device_selection(&self.c.dh, &self.c.seat);
                }
            }
            SelectionTarget::Primary => {
                if current_primary_selection_userdata(&self.c.seat).is_some() {
                    clear_primary_selection(&self.c.dh, &self.c.seat);
                }
            }
        }
    }

    fn disconnected(&mut self, _xwm: XwmId) {
        self.c.handle.insert_idle(|rot| rot.xwayland_lost());
    }
}
