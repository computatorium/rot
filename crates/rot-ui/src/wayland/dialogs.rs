use std::time::Instant;

use sctk::reexports::client::protocol::wl_output::WlOutput;
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::xdg::foreign::zv2::client::zxdg_imported_v2::ZxdgImportedV2;
use sctk::reexports::protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use sctk::shell::WaylandSurface;
use sctk::shell::xdg::XdgShell;
use sctk::shell::xdg::dialog::{Dialog, DialogHandler};
use sctk::shell::xdg::window::{WindowConfigure, WindowDecorations};
use smithay_client_toolkit as sctk;

use crate::ui::Ui;

use crate::dialog::{DialogId, DialogSpec, DialogState};
use crate::geom::Damage;
use crate::surfaces::SurfaceId;
use crate::widget::Event;

use super::State;
use super::protocols::Proto;
use super::spec::screen_cap;
use super::win::{Kind, Surf, Win, WinId};

pub(super) struct DialogInfo {
    pub(super) id: DialogId,
    pub(super) parent: Option<WinId>,
    pub(super) state: DialogState,
    pub(super) modal: bool,
    pub(super) imported: Option<ZxdgImportedV2>,
}

const MAX_HANDLE: usize = 255;

pub fn foreign_handle(handle: &str) -> Option<&str> {
    let ok = !handle.is_empty()
        && handle.len() <= MAX_HANDLE
        && handle.bytes().all(|b| b.is_ascii_graphic());
    ok.then_some(handle)
}

enum Owner {
    Window(Option<XdgToplevel>),
    Foreign(Option<String>),
}

struct Placement {
    did: DialogId,
    parent: Option<WinId>,
    owner: Owner,
    scale: f32,
    int_scale: i32,
    frac_scale: Option<f32>,
    output: Option<WlOutput>,
}

impl State {
    pub(super) fn close_dialog_of(&mut self, from: WinId, did: DialogId) {
        if let Some(i) = self.dialog_win(from, did) {
            let id = self.win(i).map(|w| w.id);
            if let Some(id) = id {
                self.remove_tree(id);
            }
        }
    }

    pub(super) fn dialog_win(&self, from: WinId, did: DialogId) -> Option<usize> {
        let root = self.root_of(from);
        self.wins.iter().position(|w| {
            matches!(&w.kind, Kind::Dialog(d) if d.id == did
                && d.parent.is_some_and(|p| self.root_of(p) == root))
        })
    }

    pub(super) fn modal_open(&self) -> bool {
        self.wins
            .iter()
            .any(|w| matches!(&w.kind, Kind::Dialog(d) if d.modal && d.parent.is_some()))
    }

    pub(super) fn open_dialog(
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
        let Some(from_win) = self.win(fi) else { return };
        let ui = from_win.ui.new_like();
        let at = Placement {
            did,
            parent: Some(from),
            owner: Owner::Window(from_win.surf.toplevel().cloned()),
            scale: from_win.scale(),
            int_scale: from_win.int_scale,
            frac_scale: from_win.frac_scale,
            output: from_win.output.clone(),
        };
        let id = self.alloc_id();
        self.place_dialog(qh, id, spec, ui, at);
    }

    pub(super) fn open_free_dialog(
        &mut self,
        spec: DialogSpec,
        ui: Ui,
        parent: Option<String>,
    ) -> anyhow::Result<WinId> {
        if self.xdg.is_none() {
            anyhow::bail!("dialogs need xdg_wm_base, which the compositor does not offer");
        }
        if parent
            .as_deref()
            .is_some_and(|h| foreign_handle(h).is_none())
        {
            anyhow::bail!("the parent window handle is not a valid xdg-foreign handle");
        }
        let qh = self.qh.clone();
        let id = self.alloc_id();
        let at = Placement {
            did: DialogId(id),
            parent: None,
            owner: Owner::Foreign(parent),
            scale: 1.0,
            int_scale: 1,
            frac_scale: None,
            output: None,
        };
        self.place_dialog(&qh, id, spec, ui, at);
        Ok(id)
    }

    fn place_dialog(
        &mut self,
        qh: &QueueHandle<State>,
        id: WinId,
        spec: DialogSpec,
        mut ui: Ui,
        at: Placement,
    ) {
        let (title, modal) = (spec.title.clone(), spec.modal);
        let floor = spec.width_in(&ui.theme().metrics).ceil() as u32;
        let state = DialogState::build(spec, &mut ui);

        let narrowest = ui.min_content_size().0.ceil().max(1.0) as u32;
        let (screen_w, screen_h) = self.output_size(at.output.as_ref());
        let cap_w = screen_cap(screen_w);
        let cap_h = screen_cap(screen_h);
        let preferred = ui.preferred_size(None).0.ceil().max(1.0) as u32;
        let w = floor.max(preferred).min(cap_w).max(narrowest);
        let natural = ui.preferred_size(Some(w as f32)).1.ceil().max(1.0) as u32;
        let h = natural.min(cap_h);
        let min = (narrowest.min(w), h);
        ui.resize(w as f32, h as f32, at.scale);

        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, id, qh);
        let Some(xdg) = self.xdg.as_ref() else { return };
        let window = |xdg: &XdgShell| {
            let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
            win.set_title(title.clone());
            win.set_app_id(self.app_id.clone());
            win.set_min_size(Some(min));
            win
        };
        let mut imported = None;
        let surf = match at.owner {
            Owner::Window(Some(p)) => {
                match xdg.create_dialog(wl.clone(), WindowDecorations::RequestServer, qh, &p) {
                    Ok(d) => {
                        d.xdg_toplevel().set_title(title.clone());
                        d.xdg_toplevel().set_app_id(self.app_id.clone());
                        d.xdg_toplevel().set_min_size(min.0 as i32, min.1 as i32);
                        d.set_modal(modal);
                        d.wl_surface().commit();
                        Surf::Dialog(d)
                    }
                    Err(_) => {
                        let win = window(xdg);
                        win.xdg_toplevel().set_parent(Some(&p));
                        win.commit();
                        Surf::Window(win)
                    }
                }
            }
            Owner::Window(None) | Owner::Foreign(None) => {
                let win = window(xdg);
                win.commit();
                Surf::Window(win)
            }
            Owner::Foreign(Some(handle)) => {
                let win = window(xdg);
                imported = self.importer.as_ref().map(|i| {
                    let imp = i.import_toplevel(handle, qh, Proto);
                    imp.set_parent_of(&wl);
                    imp
                });
                win.commit();
                Surf::Window(win)
            }
        };
        if fractional.is_none() && at.int_scale != 1 {
            wl.set_buffer_scale(at.int_scale);
        }
        self.wins.push(Win {
            id,
            kind: Kind::Dialog(DialogInfo {
                id: at.did,
                parent: at.parent,
                state,
                modal,
                imported,
            }),
            surf,
            ui,
            viewport,
            fractional,
            int_scale: at.int_scale,
            frac_scale: at.frac_scale,
            logical: (w, h),
            output: None,
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
            pool: None,
            opened: Some(Instant::now()),
            min: (0, 0),
            opaque: None,
            render: rot_text::RenderConfig::default(),
        });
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
