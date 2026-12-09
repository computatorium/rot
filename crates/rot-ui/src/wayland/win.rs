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
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use smithay_client_toolkit as sctk;

use rot_text::{Antialias, RenderConfig};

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

/// Smallest pool a window gets (a small tooltip still fits two buffers).
const MIN_POOL: usize = 64 * 64 * 4 * 2;

/// A new pool for a window whose buffers are `size` physical pixels: room
/// for two buffers (it grows by itself when a third is needed).
pub(super) fn pool_size_for(size: (u32, u32)) -> usize {
    (size.0 as usize * size.1 as usize * 4 * 2).max(MIN_POOL)
}

/// Recreate a window's pool smaller: it is more than four times what the
/// current buffer size needs and the compositor holds none of its buffers.
pub(super) fn pool_should_shrink(pool_len: usize, size: (u32, u32), in_flight: bool) -> bool {
    !in_flight && pool_len > 4 * pool_size_for(size)
}

pub(super) type WinId = u32;

/// How glyphs are rasterized on a surface: LCD RGB or BGR
/// only where it is correct, which is an unrotated panel with a known
/// horizontal stripe order at scale 1. Rotated, scaled or unknown outputs
/// get grayscale.
pub(super) fn render_config(
    subpixel: wl_output::Subpixel,
    transform: wl_output::Transform,
    scale: f32,
) -> RenderConfig {
    let upright = transform == wl_output::Transform::Normal && (scale - 1.0).abs() < 1e-3;
    let antialias = match subpixel {
        wl_output::Subpixel::HorizontalRgb if upright => Antialias::SubpixelRgb,
        wl_output::Subpixel::HorizontalBgr if upright => Antialias::SubpixelBgr,
        _ => Antialias::Grayscale,
    };
    RenderConfig {
        antialias,
        ..RenderConfig::default()
    }
}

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
    /// The output the compositor last said this surface is on; its
    /// subpixel layout and transform pick the glyph rendering
    /// ([`render_config`]). `None` until the first `enter`.
    pub(super) output: Option<wl_output::WlOutput>,
    pub(super) configured: bool,
    pub(super) frame_pending: bool,
    pub(super) buffers: Vec<Buf>,
    pub(super) pending: Damage,
    /// This window's shm memory, created at the first draw and sized for
    /// it (see [`pool_size_for`], [`pool_should_shrink`]).
    pub(super) pool: Option<SlotPool>,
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

    /// Draw window `i` if it has damage, and keep the frame clock going:
    /// a window whose widgets want another frame asks for a frame callback
    /// even when nothing was drawn.
    pub(super) fn draw_win(&mut self, i: usize, qh: &QueueHandle<State>) {
        self.commit_damage(i, qh);
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        // A surface that never showed a buffer gets no callback.
        if win.configured && !win.frame_pending && !win.buffers.is_empty() && win.ui.wants_frame() {
            let wl = win.surf.wl().clone();
            wl.frame(qh, FrameCallbackData(wl.clone()));
            win.frame_pending = true;
            wl.commit();
        }
    }

    fn commit_damage(&mut self, i: usize, qh: &QueueHandle<State>) {
        let Some(win) = self.wins.get_mut(i) else {
            return;
        };
        if !win.configured || win.frame_pending {
            return;
        }
        let wl = win.surf.wl().clone();
        let scale = win.scale();
        let config = win
            .output
            .as_ref()
            .and_then(|o| self.output_state.info(o))
            .map_or_else(RenderConfig::default, |i| {
                render_config(i.subpixel, i.transform, scale)
            });
        let started = rot_base::stats::snapshot();
        win.ui.take_damage().take_into(&mut win.pending);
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
        // Shrink a pool left large by a bigger size once nothing of it is
        // on screen (the new buffers are repainted in full).
        let in_flight = win
            .buffers
            .iter()
            .any(|b| b.buffer.slot().has_active_buffers());
        if let Some(p) = &win.pool
            && pool_should_shrink(p.len(), (w, h), in_flight)
        {
            win.buffers.clear();
            win.pool = None;
        }
        if win.pool.is_none() {
            match SlotPool::new(pool_size_for((w, h)), &self.shm) {
                Ok(p) => win.pool = Some(p),
                Err(e) => {
                    eprintln!("rot-ui: cannot create a shm pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = win.pool.as_mut() else {
            return;
        };
        let free = win
            .buffers
            .iter()
            .position(|b| b.buffer.canvas(pool).is_some());
        let idx = match free {
            Some(b) => b,
            None if win.buffers.len() < MAX_BUFFERS => {
                let Ok((buffer, _)) =
                    pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
                else {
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
        let mut frame = Damage::default();
        win.pending.take_into(&mut frame);
        for b in &mut win.buffers {
            b.stale.merge(&frame);
        }
        let mut region = Damage::default();
        let Some(buf) = win.buffers.get_mut(idx) else {
            return;
        };
        buf.stale.take_into(&mut region);
        let Some(canvas) = buf.buffer.canvas(pool) else {
            return;
        };
        let mut painter = Painter::new(canvas, w, h, rot_text::PixelOrder::Bgra);
        win.ui.set_render_config(config);
        win.ui.paint(&mut painter, region.rects());
        for r in &frame {
            wl.damage_buffer(r.x0, r.y0, r.w(), r.h());
        }
        wl.frame(qh, FrameCallbackData(wl.clone()));
        if let Err(e) = buf.buffer.attach_to(&wl) {
            eprintln!("rot-ui: attaching buffer: {e}");
            return;
        }
        win.frame_pending = true;
        wl.commit();
        let full = frame
            .rects()
            .iter()
            .any(|r| (r.w(), r.h()) == (w as i32, h as i32));
        crate::report::frame(&started, full);
        if let Some(t) = self.input_at.take() {
            crate::report::input_to_commit(t);
        }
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
        let Some(w) = self.win_mut(i) else { return };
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
            if let Some(w) = self.win_mut(i) {
                w.frame_pending = false;
                w.ui.frame(std::time::Instant::now());
            }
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
        if let Some(w) = self.win_at(surface).and_then(|i| self.win_mut(i)) {
            w.output = Some(output.clone());
            // Glyph rendering depends on the output: draw again.
            w.ui.damage_all();
        }
        // A layer surface sized for a guessed output is re-placed for the
        // one it actually landed on.
        if let Some(i) = self.win_at(surface)
            && let Some(w) = self.win(i)
            && matches!(w.surf, Surf::Layer(_))
            && matches!(w.kind, Kind::Surface(_))
        {
            let before = w.logical;
            let out = self.output_size(Some(output));
            self.place_layer(i, out);
            if let Some(w) = self.win_mut(i)
                && w.logical != before
            {
                w.apply_size();
            }
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some(w) = self.win_at(surface).and_then(|i| self.win_mut(i))
            && w.output.as_ref() == Some(output)
        {
            w.output = None;
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    #[test]
    fn pools_hold_two_buffers_and_have_a_floor() {
        assert_eq!(pool_size_for((800, 600)), 800 * 600 * 4 * 2);
        assert_eq!(pool_size_for((10, 10)), MIN_POOL);
    }

    #[test]
    fn pools_shrink_only_when_far_too_big_and_idle() {
        let big = pool_size_for((2000, 1500));
        // Same size, or a modest shrink: keep the pool.
        assert!(!pool_should_shrink(big, (2000, 1500), false));
        assert!(!pool_should_shrink(big, (1200, 1000), false));
        // Well below a quarter: recreate, unless a buffer is on screen.
        assert!(pool_should_shrink(big, (400, 300), false));
        assert!(!pool_should_shrink(big, (400, 300), true));
        // A tooltip pool never shrinks below the floor.
        assert!(!pool_should_shrink(MIN_POOL, (1, 1), false));
    }

    #[test]
    fn lcd_text_only_on_upright_scale_one_horizontal_stripes() {
        use wl_output::{Subpixel, Transform};
        let aa = |sp, t, scale| render_config(sp, t, scale).antialias;
        assert_eq!(
            aa(Subpixel::HorizontalRgb, Transform::Normal, 1.0),
            Antialias::SubpixelRgb
        );
        assert_eq!(
            aa(Subpixel::HorizontalBgr, Transform::Normal, 1.0),
            Antialias::SubpixelBgr
        );
        for (sp, t, scale) in [
            (Subpixel::HorizontalRgb, Transform::Normal, 1.5),
            (Subpixel::HorizontalRgb, Transform::Normal, 2.0),
            (Subpixel::HorizontalRgb, Transform::_90, 1.0),
            (Subpixel::VerticalRgb, Transform::Normal, 1.0),
            (Subpixel::None, Transform::Normal, 1.0),
            (Subpixel::Unknown, Transform::Normal, 1.0),
        ] {
            assert_eq!(
                aa(sp, t, scale),
                Antialias::Grayscale,
                "{sp:?} {t:?} {scale}"
            );
        }
    }
}
