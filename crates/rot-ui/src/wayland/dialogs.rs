use sctk::reexports::client::{Connection, QueueHandle};
use sctk::shell::WaylandSurface;
use sctk::shell::xdg::dialog::{Dialog, DialogHandler};
use sctk::shell::xdg::window::{WindowConfigure, WindowDecorations};
use smithay_client_toolkit as sctk;

use crate::dialog::{DialogId, DialogSpec, DialogState};
use crate::geom::Damage;
use crate::surfaces::SurfaceId;
use crate::widget::Event;

use super::State;
use super::win::{Kind, Surf, Win, WinId};

const MAX_SCREEN_FRACTION: f32 = 0.85;
const FLOW_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) struct Closed {
    pub(super) root: WinId,
    pub(super) size: (u32, u32),
    pub(super) at: std::time::Instant,
}

pub(super) struct DialogInfo {
    pub(super) id: DialogId,
    pub(super) parent: WinId,
    pub(super) state: DialogState,
    pub(super) modal: bool,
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
        self.wins.iter().position(
            |w| matches!(&w.kind, Kind::Dialog(d) if d.id == did && self.root_of(d.parent) == root),
        )
    }

    pub(super) fn modal_open(&self) -> bool {
        self.wins
            .iter()
            .any(|w| matches!(&w.kind, Kind::Dialog(d) if d.modal))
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
        let id = self.alloc_id();
        let (title, modal) = (spec.title.clone(), spec.modal);
        let Some(from_win) = self.win(fi) else { return };
        let scale = from_win.scale();
        let (int_scale, frac_scale) = (from_win.int_scale, from_win.frac_scale);
        let mut ui = from_win.ui.new_like();
        let floor = spec.width_in(&ui.theme().metrics).ceil() as u32;
        let state = DialogState::build(spec, &mut ui);

        let narrowest = ui.min_content_width().ceil().max(1.0) as u32;
        let (screen_w, screen_h) = self.output_size(from_win.output.as_ref());
        let cap_w = ((screen_w.max(1) as f32 * MAX_SCREEN_FRACTION) as u32).max(1);
        let cap_h = ((screen_h.max(1) as f32 * MAX_SCREEN_FRACTION) as u32).max(1);
        let preferred = ui.preferred_size(None).0.ceil().max(1.0) as u32;
        let root = self.root_of(from);
        let kept = self
            .last_dialog
            .as_ref()
            .filter(|c| c.root == root && c.at.elapsed() < FLOW_WINDOW)
            .map_or((0, 0), |c| c.size);
        let w = floor.max(preferred).max(kept.0).min(cap_w).max(narrowest);
        let natural = ui.preferred_size(Some(w as f32)).1.ceil().max(1.0) as u32;
        let h = natural.max(kept.1).min(cap_h);
        let min = (w, h);
        ui.resize(w as f32, h as f32, scale);

        let wl = self.compositor.create_surface(qh);
        let (fractional, viewport) = self.scale_objects(&wl, id, qh);
        let Some(xdg) = self.xdg.as_ref() else { return };
        let parent = match self.win(fi).map(|w| &w.surf) {
            Some(Surf::Window(p)) => Some(p.clone()),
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
                    d.xdg_toplevel().set_min_size(min.0 as i32, min.1 as i32);
                    d.set_modal(modal);
                    d.wl_surface().commit();
                    Surf::Dialog(d)
                }

                Err(_) => {
                    let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
                    win.set_title(title);
                    win.set_app_id(self.app_id.clone());
                    win.set_parent(Some(p));
                    win.set_min_size(Some(min));
                    win.commit();
                    Surf::Window(win)
                }
            },
            None => {
                let win = xdg.create_window(wl.clone(), WindowDecorations::RequestServer, qh);
                win.set_title(title);
                win.set_app_id(self.app_id.clone());
                win.set_min_size(Some(min));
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
            output: None,
            configured: false,
            frame_pending: false,
            buffers: Vec::new(),
            pending: Damage::default(),
            pool: None,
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
