//! Protocols Smithay implements for us; this module only wires them in and
//! decides policy (who may bind privileged globals, IME popups, shortcut
//! inhibition, sandboxed clients).
//!
//! Privileged globals — data control (clipboard managers), input method,
//! virtual keyboard, foreign-toplevel management, screencopy, output
//! management, session lock, layer shell's overlay power — are hidden from
//! clients that connected through a `wp_security_context_v1` socket
//! (Flatpak and other sandboxes): see [`unrestricted`].

use std::sync::Arc;

use smithay::backend::input::InputEvent;
use smithay::backend::input::TabletToolDescriptor;
use smithay::desktop::{PopupKind, PopupManager};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::tablet::TabletSeatHandler;
use smithay::reexports::wayland_server::Client;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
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
use smithay::xwayland::XWaylandClientData;
use tracing::{info, warn};

use crate::state::{ClientState, Rot};

/// True for clients that may use privileged protocols: everything except
/// clients connected through a security-context (sandbox) socket.
pub fn unrestricted(client: &Client) -> bool {
    if client.get_data::<XWaylandClientData>().is_some() {
        return true;
    }
    client
        .get_data::<ClientState>()
        .is_none_or(|s| s.security_context.is_none())
}

/// xdg-dialog-v1 modal hint of a toplevel.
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

// ---- clipboard managers ---------------------------------------------------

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

// ---- input methods ----------------------------------------------------------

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

// ---- keyboard shortcut inhibition -----------------------------------------

impl KeyboardShortcutsInhibitHandler for Rot {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.c.kb_inhibit_state
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        // Granted (VMs, remote desktops); Super+Escape always takes the
        // shortcuts back for the compositor (see input.rs).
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
                // Validated (compiled) now, activated with its first key.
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
                // The masks are relative to the device's keymap.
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

// ---- pointer extras, tablets ---------------------------------------------------

impl TabletSeatHandler for Rot {
    type ToolFocus = WlSurface;

    fn tablet_tool_image(&mut self, _tool: &TabletToolDescriptor, image: CursorImageStatus) {
        self.c.cursor_status = image;
        self.queue_redraw_all();
    }
}

// ---- small surface extensions ----------------------------------------------

impl XdgForeignHandler for Rot {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.c.xdg_foreign
    }
}

impl XdgDialogHandler for Rot {
    fn dialog_hint_changed(&mut self, toplevel: ToplevelSurface, hint: ToplevelDialogHint) {
        let is_modal = hint == ToplevelDialogHint::Modal;
        // Modal dialogs float centred over their parent; the kind is read
        // when the window is managed, and a late change re-floats it.
        if let Some(id) = self.c.window_id(toplevel.wl_surface())
            && is_modal
        {
            self.c.wm.state.set_floating(id, true);
            self.apply();
        }
    }
}

impl XdgToplevelIconHandler for Rot {}

// ---- sandboxes ----------------------------------------------------------------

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
