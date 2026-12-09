//! Dialog surfaces (xdg-toplevel with a parent, xdg-dialog-v1).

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

pub(super) struct DialogInfo {
    pub(super) id: DialogId,
    pub(super) parent: WinId,
    pub(super) state: DialogState,
    pub(super) modal: bool,
}

impl State {
    /// Close dialog `did` opened from window `from` (or from a window of
    /// the same top-level surface). No event: the app asked for it.
    pub(super) fn close_dialog_of(&mut self, from: WinId, did: DialogId) {
        if let Some(i) = self.dialog_win(from, did) {
            let id = self.wins[i].id;
            self.remove_tree(id);
        }
    }

    /// Index of the window of dialog `did` that a window of the same
    /// top-level surface as `from` opened.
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

    // ── dialogs ─────────────────────────────────────────────────────────

    /// A dialog of window `from`.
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
            self.with_app(|app, h| app.event(h, to, Event::DialogClosed(did, None)));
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
