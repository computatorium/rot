//! XWayland: X11 programs as ordinary Rot windows.
//!
//! Smithay runs the X server and its window manager connection
//! ([`X11Wm`]); this module decides policy. Managed X11 windows go through
//! the same `rot_layout::State` as Wayland toplevels (rules, tags, tiling,
//! fullscreen); [`x11_kind`] maps EWMH window types and transient-for onto
//! rot-layout's window kinds. Override-redirect windows (menus, tooltips,
//! drag icons) are not managed: they are drawn where they put themselves,
//! above every window. Clipboard and primary selection are bridged both
//! ways. X11 windows use client scale `xwayland.scale` (default 1).
//!
//! XWayland starts on demand: at session start Rot binds the X11 display
//! sockets itself (so `DISPLAY` is exported at once) and spawns XWayland
//! when the first X11 client connects, handing it those sockets with
//! `-listenfd` (the waiting connection is accepted by XWayland). If it
//! exits, the sockets are watched again and the next X11 client starts a
//! new one; three failed starts in a row stop that (clients are refused,
//! not left hanging).

use std::os::fd::{AsRawFd, OwnedFd};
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

use crate::focus::KbTarget;
use crate::ipc::EventKind;
use crate::state::Rot;

/// How rot-layout should treat an X11 window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X11Class {
    /// Managed with this kind (rules apply; dialogs/utility float).
    Managed(WindowKind),
}

/// EWMH window type + transient-for + modal + fixed size → kind.
///
/// - DIALOG, or NORMAL/none that is modal or has a fixed size → Dialog
///   (floats centred; transient ones over their parent);
/// - UTILITY, TOOLBAR, SPLASH → Utility (floats centred);
/// - MENU, DROPDOWN_MENU, POPUP_MENU, TOOLTIP, NOTIFICATION, COMBO, DND
///   and DOCK that are not override-redirect → Popup (floats where the
///   client put it, no focus);
/// - everything else → Normal (tiles). Transient-for alone is handled by
///   the built-in transient rule (floats over the parent).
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

/// Window managers of exited XWayland servers kept for late callbacks.
const RETIRED_WMS: usize = 2;

/// Consecutive failed starts after which XWayland is given up.
const MAX_FAILED_STARTS: u32 = 3;

/// X11 display sockets owned by Rot (filesystem and abstract), with the
/// display's lock file. Dropping removes both files.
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
    /// Claim the first free display from :0 to :32 (stale locks of dead
    /// servers are taken over).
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

/// Create `/tmp/.X<d>-lock` with our pid, or take over a stale one.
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
                // A lock whose owner is gone is stale.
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

/// Bind the X11 display (once per session) and wait for the first client.
pub fn start(rot: &mut Rot) {
    if !rot.c.config.raw.xwayland.enable || rot.c.xsockets.is_some() {
        rot.xwayland_settled();
        return;
    }
    match XSockets::bind() {
        Ok(s) => {
            info!(
                display = s.display,
                "X11 display ready; XWayland starts with the first X11 client"
            );
            rot.c.x_display = Some(s.display);
            rot.c.xsockets = Some(s);
            rot.update_child_env();
            listen_for_clients(rot);
        }
        Err(e) => warn!(error = %e, "no X11 display; X11 programs will not run"),
    }
    rot.xwayland_settled();
}

/// Watch the display sockets; the first connection starts XWayland (or,
/// after repeated failures, is refused).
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
                // Given up or disabled: refuse instead of leaving the client waiting.
                // SAFETY: not used to close or replace the descriptor.
                #[expect(
                    unsafe_code,
                    reason = "calloop hands out its source mutably only through unsafe get_mut"
                )]
                let fd = unsafe { fd.get_mut() };
                while smithay::reexports::rustix::net::accept(&*fd).is_ok() {}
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

/// Spawn XWayland on Rot's sockets; the window manager attaches when it
/// is ready.
fn spawn(rot: &mut Rot) {
    if rot.c.xwayland_running || rot.c.exiting {
        return;
    }
    stop_listening(rot);
    let Some(s) = &rot.c.xsockets else { return };
    // Inheritable duplicates (dup clears close-on-exec) for `-listenfd`;
    // closed again right after the spawn.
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
    let mut args = Vec::with_capacity(2 * inherit.len());
    for d in &inherit {
        args.push("-listenfd".to_string());
        args.push(d.as_raw_fd().to_string());
    }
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
                let scale = rot.c.config.raw.xwayland.scale;
                rot.client_compositor_state(&client).set_client_scale(scale);
                let dh = rot.c.dh.clone();
                match X11Wm::start_wm(rot.c.handle.clone(), &dh, x11_socket, client.clone()) {
                    Ok(mut wm) => {
                        if let Some((px, size, hot)) = rot.c.cursors.default_image()
                            && let Err(e) = wm.set_cursor(&px, size.into(), hot.into())
                        {
                            warn!(error = %e, "XWayland root cursor");
                        }
                        rot.c.xwm = Some(wm);
                        info!(display = ?rot.c.x_display, scale, "XWayland ready");
                    }
                    Err(e) => error!(error = %e, "attaching the X11 window manager failed"),
                }
            }
            XWaylandEvent::Error => {
                warn!("XWayland exited during startup");
                rot.c.xwayland_running = false;
                // Not from inside this source's own callback.
                rot.c.handle.insert_idle(|rot| {
                    forget_server(rot);
                    start_failed(rot);
                });
            }
        });
    match res {
        // Kept until the server exits: it owns XWayland's own display lock.
        Ok(t) => rot.c.x_source = Some(t),
        Err(e) => {
            error!(error = %e, "XWayland event source");
            rot.c.xwayland_running = false;
            start_failed(rot);
        }
    }
}

/// Drop the event source of an exited server (and with it its display
/// lock and sockets).
fn forget_server(rot: &mut Rot) {
    if let Some(t) = rot.c.x_source.take() {
        rot.c.handle.remove(t);
    }
}

/// A start failed: count it and wait for the next client (refused once
/// the limit is reached).
fn start_failed(rot: &mut Rot) {
    rot.c.xwayland_failed += 1;
    if rot.c.xwayland_failed >= MAX_FAILED_STARTS {
        error!(
            "XWayland failed to start {MAX_FAILED_STARTS} times; X11 clients are refused until reload"
        );
    }
    listen_for_clients(rot);
}

/// `[xwayland] enable` turned off: refuse X11 from now on (the running
/// server keeps its clients until it exits).
pub fn reconfigure(rot: &mut Rot) {
    if rot.c.config.raw.xwayland.enable {
        rot.c.xwayland_failed = 0;
        if rot.c.xsockets.is_none() {
            start(rot);
        }
    }
}

impl Rot {
    /// The managed window of an X11 surface.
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

    /// Selection access from X11 only while one of its windows is focused.
    fn x11_focused(&self, xwm: XwmId) -> bool {
        self.c
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .is_some_and(|f| matches!(f, KbTarget::X11(x, _) if x.xwm_id() == Some(xwm)))
    }

    /// XWayland went away: forget its windows, maybe restart it.
    fn xwayland_lost(&mut self) {
        // Keep the dead window manager a while: clipboard transfers still
        // in flight call back into it (by id) after the disconnect.
        if let Some(old) = self.c.xwm.take() {
            if self.c.xwm_retired.len() == RETIRED_WMS {
                self.c.xwm_retired.remove(0);
            }
            self.c.xwm_retired.push(old);
        }
        // `DISPLAY` stays: the sockets are Rot's and outlive the server.
        forget_server(self);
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
        // A crash right after starting counts as a failed start.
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
        // Now it can receive keyboard focus and be drawn.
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
            // `position` just found this index.
            (false, Some(i)) => c
                .xwm_retired
                .get_mut(i)
                .expect("retired window manager vanished"),
            _ => {
                #[allow(clippy::expect_used)]
                // Smithay calls this only from sources of a window manager Rot keeps (current or retired)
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
            // Not managed yet: grant as asked (it is placed at map time).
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
                // Floating windows may resize and move themselves (games
                // centre their window); the border stays outside.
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
                // Tiled/fullscreen: the layout decides; repeat our answer.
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
        // Tiling decides sizes; answer with the current geometry.
        let _ = window.configure(None);
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let _ = window.configure(None);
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
        // Not inside the X11 connection's own event callback: dropping the
        // window manager there would tear down the source being dispatched.
        self.c.handle.insert_idle(|rot| rot.xwayland_lost());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WmWindowType as T;

    fn kind(ty: Option<WmWindowType>, modal: bool, fixed: bool) -> WindowKind {
        let X11Class::Managed(k) = x11_kind(ty, modal, fixed);
        k
    }

    #[test]
    fn window_types_map_to_rule_kinds() {
        assert_eq!(kind(None, false, false), WindowKind::Normal);
        assert_eq!(kind(Some(T::Normal), false, false), WindowKind::Normal);
        assert_eq!(kind(Some(T::Dialog), false, false), WindowKind::Dialog);
        assert_eq!(kind(Some(T::Utility), false, false), WindowKind::Utility);
        assert_eq!(kind(Some(T::Toolbar), false, false), WindowKind::Utility);
        assert_eq!(kind(Some(T::Splash), false, false), WindowKind::Utility);
        for t in [
            T::Menu,
            T::DropdownMenu,
            T::PopupMenu,
            T::Tooltip,
            T::Notification,
        ] {
            assert_eq!(kind(Some(t), false, false), WindowKind::Popup, "{t:?}");
        }
        // Modal or fixed-size normal windows are dialogs.
        assert_eq!(kind(Some(T::Normal), true, false), WindowKind::Dialog);
        assert_eq!(kind(None, false, true), WindowKind::Dialog);
    }

    #[test]
    fn kinds_resolve_through_the_built_in_rules() {
        use rot_layout::{Subject, default_rules, resolve};
        let float = |k| {
            resolve(
                &default_rules(),
                &Subject {
                    app_id: "x",
                    title: "",
                    kind: k,
                    transient: false,
                },
            )
        };
        assert_eq!(float(WindowKind::Normal).floating, None);
        assert_eq!(float(WindowKind::Dialog).floating, Some(true));
        assert_eq!(float(WindowKind::Utility).floating, Some(true));
        let p = float(WindowKind::Popup);
        assert_eq!((p.floating, p.no_focus), (Some(true), Some(true)));
    }
}
