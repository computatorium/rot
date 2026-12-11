use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;

use smithay::backend::input::InputEvent;
use smithay::backend::input::TabletToolDescriptor;
use smithay::desktop::{PopupKind, PopupManager};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::tablet::TabletSeatHandler;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Resource};
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::input_method::{InputMethodHandler, PopupSurface};
use smithay::wayland::keyboard_shortcuts_inhibit::{
    KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
};
use smithay::wayland::security_context::{
    SecurityContext, SecurityContextHandler, SecurityContextListenerSource,
};
use smithay::wayland::selection::{ext_data_control, wlr_data_control};
use smithay::wayland::shell::xdg::ToplevelSurface;
use smithay::wayland::shell::xdg::dialog::{ToplevelDialogHint, XdgDialogHandler};
use smithay::wayland::virtual_keyboard::{
    VirtualKeyboardBackend, VirtualKeyboardHandler, VirtualKeyboardSpecialEvent,
};
use smithay::wayland::xdg_foreign::{XdgForeignHandler, XdgForeignState};
use smithay::wayland::xdg_toplevel_icon::XdgToplevelIconHandler;
use smithay::wayland::xdg_toplevel_tag::XdgToplevelTagHandler;
use smithay::xwayland::XWaylandClientData;
use tracing::{info, warn};

use crate::state::{ClientState, Rot};

pub fn unrestricted(client: &Client) -> bool {
    if client.get_data::<XWaylandClientData>().is_some() {
        return true;
    }
    client
        .get_data::<ClientState>()
        .is_none_or(|s| s.security_context.is_none())
}

pub fn trusted(client: &Client) -> bool {
    client.get_data::<ClientState>().is_some_and(|s| s.trusted)
}

pub fn locker(client: &Client) -> bool {
    client.get_data::<ClientState>().is_some_and(|s| s.locker)
}

const PROTECTED: (&str, &str) = ("/usr/bin/rot-secrets", "rot-secrets.service");
const PORTAL: (&str, &str) = ("/usr/bin/rot-file-chooser", "rot-file-chooser.service");
const UNIT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

pub fn protected_surface(surface: &WlSurface) -> bool {
    surface
        .client()
        .is_some_and(|c| c.get_data::<ClientState>().is_some_and(|s| s.protected))
}

async fn unit_main_pid(pid: u32) -> Option<(String, u32)> {
    let conn = zbus::Connection::session().await.ok()?;
    let manager = zbus::Proxy::new(
        &conn,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await
    .ok()?;
    let unit: zbus::zvariant::OwnedObjectPath = manager.call("GetUnitByPID", &(pid,)).await.ok()?;
    let service = zbus::Proxy::new(
        &conn,
        "org.freedesktop.systemd1",
        unit,
        "org.freedesktop.systemd1.Service",
    )
    .await
    .ok()?;
    let main: u32 = service.get_property("MainPID").await.ok()?;
    let id: String = zbus::Proxy::new(
        &conn,
        "org.freedesktop.systemd1",
        service.path().to_owned(),
        "org.freedesktop.systemd1.Unit",
    )
    .await
    .ok()?
    .get_property("Id")
    .await
    .ok()?;
    Some((id, main))
}

pub fn is_protected_peer(stream: &UnixStream) -> bool {
    is_unit_peer(stream, PROTECTED)
}

pub fn is_portal_peer(stream: &UnixStream) -> bool {
    is_unit_peer(stream, PORTAL)
}

fn is_unit_peer(stream: &UnixStream, (path, unit): (&str, &str)) -> bool {
    let (Ok(peer), Ok(exe)) = (rot_sys::ipc::peer(stream), rot_sys::ipc::peer_exe(stream)) else {
        return false;
    };
    if exe != Path::new(path) {
        return false;
    }
    let lookup = async {
        futures_lite::future::or(unit_main_pid(peer.pid), async {
            async_io::Timer::after(UNIT_WAIT).await;
            None
        })
        .await
    };
    async_io::block_on(lookup).is_some_and(|(id, main)| id == unit && main == peer.pid)
}

pub fn peer_pid(stream: &UnixStream) -> Option<u32> {
    rot_sys::ipc::peer(stream).ok().map(|p| p.pid)
}

pub fn peer_exe(stream: &UnixStream) -> Option<std::path::PathBuf> {
    let peer = rot_sys::ipc::peer(stream).ok()?;
    std::fs::read_link(format!("/proc/{}/exe", peer.pid)).ok()
}

pub fn is_trusted_exe(exe: Option<&Path>, allowed: &[String]) -> bool {
    exe.is_some_and(|exe| allowed.iter().any(|a| exe == Path::new(a)))
}

pub fn program(client: &Client) -> String {
    client
        .get_data::<ClientState>()
        .map(|s| s.program.clone())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "an unknown program".to_string())
}

pub fn is_modal(t: &ToplevelSurface) -> bool {
    smithay::wayland::compositor::with_states(t.wl_surface(), |st| {
        st.data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .and_then(|d| {
                d.lock()
                    .ok()
                    .map(|d| d.dialog_hint == ToplevelDialogHint::Modal)
            })
            .unwrap_or(false)
    })
}

impl wlr_data_control::DataControlHandler for Rot {
    fn data_control_state(&mut self) -> &mut wlr_data_control::DataControlState {
        &mut self.c.wlr_data_control
    }
}

impl ext_data_control::DataControlHandler for Rot {
    fn data_control_state(&mut self) -> &mut ext_data_control::DataControlState {
        &mut self.c.ext_data_control
    }
}

impl InputMethodHandler for Rot {
    fn new_popup(&mut self, surface: PopupSurface) {
        if let Err(e) = self.c.popups.track_popup(PopupKind::from(surface)) {
            warn!(error = ?e, "tracking input-method popup");
        }
    }

    fn dismiss_popup(&mut self, surface: PopupSurface) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn popup_repositioned(&mut self, _surface: PopupSurface) {}

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.c
            .window_id(parent)
            .and_then(|id| self.c.windows.get(&id))
            .and_then(|w| self.c.space.element_geometry(w))
            .unwrap_or_default()
    }
}

impl KeyboardShortcutsInhibitHandler for Rot {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.c.kb_inhibit_state
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        info!("keyboard shortcuts inhibited by a client (Super+Escape restores them)");
        inhibitor.activate();
    }
}

impl smithay::wayland::text_input::TextInputActivation for Rot {}

impl VirtualKeyboardHandler for Rot {
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        match event {
            InputEvent::DeviceAdded { device }
            | InputEvent::Special(VirtualKeyboardSpecialEvent::KeymapChanged { device }) => {
                if device.keymap().is_some() {
                    self.c.kb_device = None;
                    self.activate_virtual_keymap(&device);
                }
            }
            InputEvent::Keyboard { event } => {
                let seat = self.c.seat.clone();
                self.c.idle_notifier.notify_activity(&seat);
                self.activity();
                self.virtual_key(event);
            }
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers {
                device,
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            }) => {
                self.activate_virtual_keymap(&device);
                if let Some(kb) = self.c.seat.get_keyboard() {
                    kb.with_xkb_state(self, |mut ctx| {
                        ctx.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group);
                    });
                }
            }
            _ => {}
        }
    }
}

impl TabletSeatHandler for Rot {
    type ToolFocus = WlSurface;

    fn tablet_tool_image(&mut self, _tool: &TabletToolDescriptor, image: CursorImageStatus) {
        self.c.cursor_status = image;
        self.queue_redraw_all();
    }
}

impl XdgForeignHandler for Rot {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.c.xdg_foreign
    }
}

impl XdgDialogHandler for Rot {
    fn dialog_hint_changed(&mut self, toplevel: ToplevelSurface, hint: ToplevelDialogHint) {
        let is_modal = hint == ToplevelDialogHint::Modal;

        if let Some(id) = self.c.window_id(toplevel.wl_surface())
            && is_modal
        {
            self.c.wm.state.set_floating(id, true);
            self.apply();
        }
    }
}

impl XdgToplevelIconHandler for Rot {}

impl XdgToplevelTagHandler for Rot {}

impl SecurityContextHandler for Rot {
    fn context_created(&mut self, source: SecurityContextListenerSource, ctx: SecurityContext) {
        info!(
            engine = ctx.sandbox_engine.as_deref().unwrap_or("?"),
            app = ctx.app_id.as_deref().unwrap_or("?"),
            "sandboxed client socket created"
        );
        let res = self.c.handle.insert_source(source, move |stream, _, rot| {
            let st = ClientState {
                security_context: Some(ctx.clone()),
                ..ClientState::default()
            };
            if let Err(e) = rot.c.dh.insert_client(stream, Arc::new(st)) {
                warn!(error = %e, "adding sandboxed client");
            }
        });
        if let Err(e) = res {
            warn!(error = %e, "security context listener");
        }
    }
}
