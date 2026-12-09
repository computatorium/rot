//! One Wayland surface (`Win`): its Ui, scale, buffers and drawing.

use sctk::compositor::{CompositorHandler, FrameCallbackData};
use sctk::reexports::client::protocol::{wl_output, wl_shm, wl_surface};
use sctk::reexports::client::{Connection, QueueHandle};
use sctk::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use sctk::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use sctk::reexports::protocols::xdg::shell::client::xdg_surface;
use sctk::shell::WaylandSurface;
use sctk::shell::wlr_layer::LayerSurface;
use sctk::shell::xdg::XdgSurface as XdgSurfaceExt;
use sctk::shell::xdg::dialog::Dialog;
use sctk::shell::xdg::popup::Popup;
use sctk::shell::xdg::window::Window;
use sctk::shm::slot::Buffer;
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use crate::geom::{Damage, PxRect};
use crate::paint::Painter;
use crate::ui::Ui;

use super::State;
use super::dialogs::DialogInfo;
use super::popups::PopupInfo;
use super::spec::WindowSpec;

pub(super) struct Buf {
    pub(super) buffer: Buffer,
    pub(super) size: (u32, u32),
    /// Damage this buffer has not been repainted for yet.
    pub(super) stale: Damage,
}

/// Maximum buffers in flight (two normally; a third only if the
/// compositor holds both).
pub(super) const MAX_BUFFERS: usize = 3;

pub(super) type WinId = u32;

pub(super) enum Surf {
    Window(Window),
    Layer(LayerSurface),
    Popup(Popup),
    Dialog(Dialog),
}

impl Surf {
    pub(super) fn wl(&self) -> &wl_surface::WlSurface {
        match self {
            Surf::Window(w) => w.wl_surface(),
            Surf::Layer(l) => l.wl_surface(),
            Surf::Popup(p) => p.wl_surface(),
            Surf::Dialog(d) => d.wl_surface(),
        }
    }

    /// The `xdg_surface` popups attach to (layer surfaces use
    /// `get_popup` instead).
    pub(super) fn xdg_surface(&self) -> Option<xdg_surface::XdgSurface> {
        match self {
            Surf::Window(w) => Some(XdgSurfaceExt::xdg_surface(w).clone()),
            Surf::Popup(p) => Some(p.xdg_surface().clone()),
            Surf::Dialog(d) => Some(d.xdg_surface().clone()),
            Surf::Layer(_) => None,
        }
    }
}

/// What a surface is for.
pub(super) enum Kind {
    /// A top-level surface of the app (window or layer surface).
    Surface(Box<WindowSpec>),
    Popup(PopupInfo),
    Dialog(DialogInfo),
}

/// One Wayland surface with its Ui, scale and buffers: the main window, a
/// popup or a dialog.
pub(super) struct Win {
    pub(super) id: WinId,
    pub(super) kind: Kind,
    pub(super) surf: Surf,
    pub(super) ui: Ui,
    pub(super) viewport: Option<WpViewport>,
    pub(super) fractional: Option<WpFractionalScaleV1>,
    pub(super) int_scale: i32,
    pub(super) frac_scale: Option<f32>,
    pub(super) logical: (u32, u32),
    pub(super) configured: bool,
    pub(super) frame_pending: bool,
    pub(super) buffers: Vec<Buf>,
    pub(super) pending: Damage,
}

impl Win {
    pub(super) fn scale(&self) -> f32 {
        self.frac_scale.unwrap_or(self.int_scale as f32)
    }

    pub(super) fn apply_size(&mut self) {
        let (w, h) = self.logical;
        let s = self.scale();
        self.ui.resize(w as f32, h as f32, s);
        if let (Some(vp), true) = (&self.viewport, self.frac_scale.is_some()) {
            // A zero destination is a protocol error; (-1, -1) unsets it
            // until the surface has a real size.
            if w > 0 && h > 0 {
                vp.set_destination(w as i32, h as i32);
            } else {
                vp.set_destination(-1, -1);
            }
        }
    }
}

impl State {
    // ── drawing ─────────────────────────────────────────────────────────

    pub(super) fn draw_all(&mut self, qh: &QueueHandle<State>) {
        for i in 0..self.wins.len() {
            self.draw_win(i, qh);
        }
    }

    pub(super) fn draw_win(&mut self, i: usize, qh: &QueueHandle<State>) {
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        if !win.configured || win.frame_pending {
            return;
        }
        let wl = win.surf.wl().clone();
        let new = win.ui.take_damage();
        win.pending.extend(&new);
        if win.pending.is_empty() {
            return;
        }
        let (w, h) = win.ui.buffer_size();
        if w == 0 || h == 0 {
            // Nothing to show (e.g. an empty notification overlay): never
            // attach a zero-sized buffer.
            return;
        }
        win.buffers.retain(|b| b.size == (w, h));
        let free = (0..win.buffers.len())
            .find(|&b| win.buffers[b].buffer.canvas(&mut self.pool).is_some());
        let idx = match free {
            Some(b) => b,
            None if win.buffers.len() < MAX_BUFFERS => {
                let Ok((buffer, _)) = self.pool.create_buffer(
                    w as i32,
                    h as i32,
                    w as i32 * 4,
                    wl_shm::Format::Argb8888,
                ) else {
                    eprintln!("rot-ui: cannot allocate a {w}x{h} shm buffer");
                    return;
                };
                let mut stale = Damage::default();
                stale.add(PxRect::new(0, 0, w as i32, h as i32));
                win.buffers.push(Buf {
                    buffer,
                    size: (w, h),
                    stale,
                });
                win.buffers.len() - 1
            }
            // All buffers held: retry on the next frame callback.
            None => return,
        };
        let frame = win.pending.take();
        for b in &mut win.buffers {
            b.stale.extend(&frame);
        }
        let region = win.buffers[idx].stale.take();
        let Some(canvas) = win.buffers[idx].buffer.canvas(&mut self.pool) else {
            return;
        };
        let mut painter = Painter::new(canvas, w, h, rot_text::PixelOrder::Bgra);
        win.ui.paint(&mut painter, &region);
        for r in &frame {
            wl.damage_buffer(r.x0, r.y0, r.w(), r.h());
        }
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = win.buffers[idx].buffer.attach_to(&wl) {
            eprintln!("rot-ui: attaching buffer: {e}");
            return;
        }
        win.frame_pending = true;
        wl.commit();
    }
}

// ── SCTK handlers ───────────────────────────────────────────────────────

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(i) = self.win_at(surface) else {
            return;
        };
        let w = &mut self.wins[i];
        // With fractional scaling the viewport does the scaling.
        if w.fractional.is_some() || w.int_scale == factor {
            return;
        }
        w.int_scale = factor.max(1);
        surface.set_buffer_scale(w.int_scale);
        w.apply_size();
        self.scale_notify(i);
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(i) = self.win_at(surface) {
            self.wins[i].frame_pending = false;
            self.draw_win(i, qh);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        // A layer surface sized for a guessed output is re-placed for the
        // one it actually landed on.
        if let Some(i) = self.win_at(surface)
            && matches!(self.wins[i].surf, Surf::Layer(_))
            && matches!(self.wins[i].kind, Kind::Surface(_))
        {
            let out = self.output_size(Some(output));
            let before = self.wins[i].logical;
            self.place_layer(i, out);
            if self.wins[i].logical != before {
                self.wins[i].apply_size();
            }
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
