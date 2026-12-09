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
            let id = self.win(i).map(|w| w.id);
            if let Some(id) = id {
                self.remove_tree(id);
            }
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
        let width = spec.width_in(&ui.theme().metrics);
        let state = DialogState::build(spec, &mut ui);
        // Open at the spec width (wider if the content cannot be that
        // narrow) and the content's height there. That height is the
        // minimum; the minimum width is the narrowest one at which the
        // content still fits in it. The user may resize beyond; the body
        // reflows on every configure (`Ui::resize`).
        let narrowest = ui.min_content_width().ceil().max(1.0) as u32;
        let mut height = |w: u32| ui.preferred_size(Some(w as f32)).1.ceil().max(1.0) as u32;
        let w = (width.ceil() as u32).max(narrowest);
        let h = height(w);
        let min = (min_fitting_width(narrowest, w, h, &mut height), h);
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
                // No xdg-dialog-v1: a plain child toplevel; the input gate
                // below still blocks the parent.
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

/// The narrowest width in `lo..=hi` at which content `height(width)` high
/// still fits in `h` (content never gets taller as it gets wider); `hi`
/// when nothing narrower fits.
pub(super) fn min_fitting_width(
    lo: u32,
    hi: u32,
    h: u32,
    mut height: impl FnMut(u32) -> u32,
) -> u32 {
    let (mut lo, mut hi) = (lo.min(hi), hi);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if height(mid) <= h {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    hi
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

#[cfg(test)]
mod tests {
    use super::min_fitting_width;

    /// 1000 px² of wrapped text in lines of 20 px: height = 20 * ceil(1000 / w).
    fn text(w: u32) -> u32 {
        20 * 1000u32.div_ceil(w)
    }

    #[test]
    fn narrowest_width_that_keeps_the_opening_height() {
        // Opens at 400 wide: 3 lines, 60 px. 334 still gives 3 lines.
        let h = text(400);
        assert_eq!(h, 60);
        assert_eq!(min_fitting_width(50, 400, h, text), 334);
        assert_eq!(text(333), 80);
    }

    #[test]
    fn content_that_cannot_shrink_keeps_the_full_width() {
        assert_eq!(min_fitting_width(10, 300, 20, |_| 100), 300);
        // A minimum above the opening width is clamped to it.
        assert_eq!(min_fitting_width(500, 300, 60, text), 300);
        // Fixed-height content may go down to its narrowest width.
        assert_eq!(min_fitting_width(120, 420, 80, |_| 80), 120);
    }

    #[test]
    fn resized_dialog_rewraps_its_text() {
        use crate::dialog::{ButtonRole, DialogBody, DialogButton, DialogSpec, DialogState};
        use crate::theme;
        use crate::ui::Ui;

        let text = "The file could not be saved because the disk is full. \
                    Free some space or choose another place and try again."
            .repeat(2);
        let spec = DialogSpec::new("Save", DialogBody::Text(text)).button(DialogButton::new(
            1,
            "OK",
            ButtonRole::Primary,
        ));
        let mut ui = Ui::new(&theme::builtin_tokens());
        let _st = DialogState::build(spec, &mut ui);
        let root = ui.root();
        let body = ui.children(root)[0];
        let label = ui.children(body)[0];
        let label_h = |ui: &mut Ui, w: f32| {
            ui.resize(w, 600.0, 1.0);
            ui.layout();
            ui.bounds(label).expect("label").h()
        };
        let wide = label_h(&mut ui, 600.0);
        let narrow = label_h(&mut ui, 260.0);
        assert!(narrow > wide, "narrow {narrow} vs wide {wide}");
        assert_eq!(label_h(&mut ui, 600.0), wide);
    }
}
