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
//! XWayland is started once the Wayland socket exists (eagerly; see the
//! `wm-xwayland-lazy` gap) and restarted (at most 3 times) if it dies.

use std::os::fd::OwnedFd;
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
/// - MENU, DROPDOWN_MENU, POPUP_MENU, TOOLTIP, NOTIFICATION that are not
///   override-redirect → Popup (floats where the client put it, no focus);
/// - everything else → Normal (tiles). Transient-for alone is handled by
///   the built-in transient rule (floats over the parent).
pub fn x11_kind(ty: Option<WmWindowType>, modal: bool, fixed_size: bool) -> X11Class {
    use WmWindowType as T;
    let kind = match ty {
        Some(T::Dialog) => WindowKind::Dialog,
        Some(T::Utility | T::Toolbar | T::Splash) => WindowKind::Utility,
        Some(T::Menu | T::DropdownMenu | T::PopupMenu | T::Tooltip | T::Notification) => {
            WindowKind::Popup
        }
        Some(T::Normal) | None if modal || fixed_size => WindowKind::Dialog,
        Some(T::Normal) | None => WindowKind::Normal,
    };
    X11Class::Managed(kind)
}

const MAX_RESTARTS: u32 = 3;

/// Spawn XWayland; the window manager attaches when it is ready.
pub fn start(rot: &mut Rot) {
    // ROT-GAP(wm-xwayland-lazy): XWayland starts with the session, not on
    // the first X11 connection: Smithay 0.7 binds the X11 sockets inside
    // `XWayland::spawn`, so Rot cannot listen first and spawn on demand.
    if !rot.c.config.raw.xwayland.enable || rot.c.xwayland_running {
        return;
    }
    let cursor = &rot.c.config.raw.input.cursor;
    let env = [
        ("XCURSOR_THEME", cursor.theme.clone()),
        ("XCURSOR_SIZE", cursor.size.to_string()),
    ];
    let (xwayland, client) = match XWayland::spawn(
        &rot.c.dh,
        None,
        env,
        true,
        Stdio::null(),
        Stdio::null(),
        |_| (),
    ) {
        Ok(x) => x,
        Err(e) => {
            warn!(error = %e, "XWayland could not be started (is xorg-xwayland installed?); X11 programs will not run");
            rot.xwayland_settled();
            return;
        }
    };
    rot.c.xwayland_running = true;
    let res = rot
        .c
        .handle
        .insert_source(xwayland, move |event, _, rot| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number,
            } => {
                let scale = rot.c.config.raw.xwayland.scale;
                rot.client_compositor_state(&client).set_client_scale(scale);
                match X11Wm::start_wm(rot.c.handle.clone(), x11_socket, client.clone()) {
                    Ok(mut wm) => {
                        if let Some((px, size, hot)) = rot.c.cursors.default_image()
                            && let Err(e) = wm.set_cursor(&px, size.into(), hot.into())
                        {
                            warn!(error = %e, "XWayland root cursor");
                        }
                        rot.c.xwm = Some(wm);
                        rot.c.x_display = Some(display_number);
                        info!(display = display_number, scale, "XWayland ready");
                        rot.update_child_env();
                    }
                    Err(e) => error!(error = %e, "attaching the X11 window manager failed"),
                }
                rot.xwayland_settled();
            }
            XWaylandEvent::Error => {
                warn!("XWayland exited during startup");
                rot.c.xwayland_running = false;
                rot.xwayland_settled();
            }
        });
    if let Err(e) = res {
        error!(error = %e, "XWayland event source");
        rot.c.xwayland_running = false;
        rot.xwayland_settled();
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
        let X11Class::Managed(kind) = x11_kind(x.window_type(), x.is_popup(), fixed);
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
        self.c.xwm = None;
        self.c.x_display = None;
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
        self.update_child_env();
        if self.c.xwayland_restarts < MAX_RESTARTS && !self.c.exiting {
            self.c.xwayland_restarts += 1;
            warn!(
                attempt = self.c.xwayland_restarts,
                "XWayland disconnected; restarting"
            );
            start(self);
        } else {
            error!("XWayland disconnected; not restarting (too many failures)");
        }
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
smithay::delegate_xwayland_shell!(Rot);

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
smithay::delegate_xwayland_keyboard_grab!(Rot);

impl XwmHandler for Rot {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        // Smithay only calls this for the running window manager.
        self.c
            .xwm
            .as_mut()
            .expect("X11 event without a running X11 window manager")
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
                g.size.w = w as i32;
            }
            if let Some(h) = h {
                g.size.h = h as i32;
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
